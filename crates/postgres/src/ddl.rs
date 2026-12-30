//! PostgreSQL gives the text of views, indexes and functions. Tables and sequences
//! are put together here.

use crate::{Open, explain};
use anyhow::{Context, Result, bail};
use ferrit_driver::{ObjectKind, quote};
use tokio_postgres::{Row, types::ToSql};

const NOTE: &str = "-- Put together from the catalog, without owner and privileges.\n";

fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// A setting such as `fillfactor=70`; the value may need quotes.
const OPTIONS: &str = "(SELECT string_agg(quote_ident(split_part(o, '=', 1)) || '=' || quote_literal(substr(o, strpos(o, '=') + 1)), ', ')
                        FROM unnest(c.reloptions) o)";

impl Open {
    fn query(&self, sql: &str, values: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>> {
        self.runtime.block_on(self.client.query(sql, values)).map_err(explain)
    }

    pub(crate) fn definition(&self, schema: &str, name: &str, kind: ObjectKind) -> Result<String> {
        if matches!(kind, ObjectKind::Procedure | ObjectKind::Function) {
            let sql = "SELECT pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
                       WHERE n.nspname = $1 AND p.prokind <> 'a'
                         AND p.proname || '(' || pg_get_function_identity_arguments(p.oid) || ')' = $2";
            let rows = self.query(sql, &[&schema, &name])?;
            let source: String = rows.first().context("the function does not exist any more")?.try_get(0)?;
            return Ok(format!("{};\n", source.trim_end()));
        }
        let sql = format!(
            "SELECT c.oid, c.relkind::text, pg_get_expr(c.relpartbound, c.oid), pg_get_partkeydef(c.oid), c.relpersistence = 'u',
                    {OPTIONS}, obj_description(c.oid, 'pg_class'), s.spcname::text
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_tablespace s ON s.oid = c.reltablespace
             WHERE n.nspname = $1 AND c.relname = $2"
        );
        let rows = self.query(&sql, &[&schema, &name])?;
        let class = rows.first().context("the object does not exist any more")?;
        let oid: u32 = class.try_get(0)?;
        let relation: String = class.try_get(1)?;
        let full = format!("{}.{}", quote(schema), quote(name));
        let options: Option<String> = class.try_get(5)?;
        let comment: Option<String> = class.try_get(6)?;
        let what = match relation.as_str() {
            "v" => "VIEW",
            "m" => "MATERIALIZED VIEW",
            "i" | "I" => "INDEX",
            "S" => "SEQUENCE",
            "f" => "FOREIGN TABLE",
            "r" | "p" => "TABLE",
            other => bail!("there is no definition for an object of kind {other}"),
        };
        let mut ddl = match relation.as_str() {
            "v" | "m" => {
                let rows = self.query("SELECT pg_get_viewdef($1::oid)", &[&oid])?;
                let source: String = rows[0].try_get(0)?;
                let create = if relation == "v" { "CREATE OR REPLACE VIEW" } else { "CREATE MATERIALIZED VIEW" };
                let with = options.map(|o| format!(" WITH ({o})")).unwrap_or_default();
                format!("{create} {full}{with} AS\n{};\n", source.trim_end().trim_end_matches(';'))
            }
            "i" | "I" => {
                let rows = self.query("SELECT pg_get_indexdef($1::oid)", &[&oid])?;
                format!("{};\n", rows[0].try_get::<_, String>(0)?)
            }
            "S" => self.sequence(oid, &full)?,
            _ => self.table(oid, &full, &relation, class, options)?,
        };
        if let Some(comment) = comment {
            ddl.push_str(&format!("\nCOMMENT ON {what} {full} IS {};\n", text(&comment)));
        }
        if matches!(relation.as_str(), "v" | "m" | "f" | "r" | "p") {
            let sql = "SELECT a.attname::text, col_description(a.attrelid, a.attnum) FROM pg_attribute a
                       WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped
                         AND col_description(a.attrelid, a.attnum) IS NOT NULL ORDER BY a.attnum";
            for row in self.query(sql, &[&oid])? {
                let (column, comment): (String, String) = (row.try_get(0)?, row.try_get(1)?);
                ddl.push_str(&format!("COMMENT ON COLUMN {full}.{} IS {};\n", quote(&column), text(&comment)));
            }
            // Indexes of constraints come with their constraint
            let sql = "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i JOIN pg_class x ON x.oid = i.indexrelid
                       WHERE i.indrelid = $1 AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x'))
                         AND NOT EXISTS (SELECT 1 FROM pg_inherits h WHERE h.inhrelid = i.indexrelid)
                       ORDER BY x.relname";
            self.append(&mut ddl, sql, oid)?;
            let sql = "SELECT pg_get_triggerdef(t.oid) FROM pg_trigger t WHERE t.tgrelid = $1 AND NOT t.tgisinternal
                         AND t.tgparentid = 0 ORDER BY t.tgname";
            self.append(&mut ddl, sql, oid)?;
        }
        Ok(if matches!(relation.as_str(), "r" | "p" | "f" | "S") { format!("{NOTE}{ddl}") } else { ddl })
    }

    fn append(&self, ddl: &mut String, sql: &str, oid: u32) -> Result<()> {
        for (i, row) in self.query(sql, &[&oid])?.iter().enumerate() {
            let line: String = row.try_get(0)?;
            ddl.push_str(&format!("{}{line};\n", if i == 0 { "\n" } else { "" }));
        }
        Ok(())
    }

    fn sequence(&self, oid: u32, full: &str) -> Result<String> {
        let sql = "SELECT format('AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s%s',
                                 format_type(seqtypid, NULL), seqincrement, seqmin, seqmax, seqstart, seqcache,
                                 CASE WHEN seqcycle THEN ' CYCLE' ELSE '' END),
                          (SELECT format('%I.%I.%I', n.nspname, c.relname, a.attname) FROM pg_depend d
                           JOIN pg_class c ON c.oid = d.refobjid JOIN pg_namespace n ON n.oid = c.relnamespace
                           JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = d.refobjsubid
                           WHERE d.classid = 'pg_class'::regclass AND d.objid = $1 AND d.deptype IN ('a', 'i') LIMIT 1)
                   FROM pg_sequence WHERE seqrelid = $1";
        let rows = self.query(sql, &[&oid])?;
        let row = rows.first().context("the sequence does not exist any more")?;
        let mut ddl = format!("CREATE SEQUENCE {full} {};\n", row.try_get::<_, String>(0)?);
        if let Some(owner) = row.try_get::<_, Option<String>>(1)? {
            ddl.push_str(&format!("ALTER SEQUENCE {full} OWNED BY {owner};\n"));
        }
        Ok(ddl)
    }

    fn table(&self, oid: u32, full: &str, relation: &str, class: &Row, options: Option<String>) -> Result<String> {
        let bound: Option<String> = class.try_get(2)?;
        let key: Option<String> = class.try_get(3)?;
        let unlogged: bool = class.try_get(4)?;
        let space: Option<String> = class.try_get(7)?;
        // `attgenerated`: s is stored, v is virtual (since version 18)
        let sql = "SELECT format('%I %s', a.attname, format_type(a.atttypid, a.atttypmod))
                          || CASE WHEN a.attcollation <> t.typcollation
                                  THEN (SELECT format(' COLLATE %I.%I', n.nspname, l.collname) FROM pg_collation l
                                        JOIN pg_namespace n ON n.oid = l.collnamespace WHERE l.oid = a.attcollation) ELSE '' END
                          || CASE WHEN a.attidentity = 'a' THEN ' GENERATED ALWAYS AS IDENTITY'
                                  WHEN a.attidentity = 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY'
                                  WHEN a.attgenerated = 's' THEN format(' GENERATED ALWAYS AS (%s) STORED', pg_get_expr(d.adbin, d.adrelid))
                                  WHEN a.attgenerated <> '' THEN format(' GENERATED ALWAYS AS (%s)', pg_get_expr(d.adbin, d.adrelid))
                                  WHEN d.adbin IS NOT NULL THEN ' DEFAULT ' || pg_get_expr(d.adbin, d.adrelid) ELSE '' END
                          || CASE WHEN a.attnotnull AND a.attidentity = '' THEN ' NOT NULL' ELSE '' END,
                          a.attislocal
                   FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid
                   LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
                   WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum";
        let mut lines = Vec::new();
        for row in self.query(sql, &[&oid])? {
            if row.try_get(1)? {
                lines.push(row.try_get::<_, String>(0)?);
            }
        }
        // NOT NULL is written at its column. Constraints of the parent come with it.
        let sql = "SELECT format('CONSTRAINT %I %s', conname, pg_get_constraintdef(oid)) FROM pg_constraint
                   WHERE conrelid = $1 AND conislocal AND contype IN ('p', 'u', 'x', 'f', 'c') AND conparentid = 0
                   ORDER BY array_position(ARRAY['p', 'u', 'x', 'c', 'f'], contype::text), conname";
        for row in self.query(sql, &[&oid])? {
            lines.push(row.try_get(0)?);
        }
        let parents = self.query(
            "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhparent
             JOIN pg_namespace n ON n.oid = c.relnamespace WHERE i.inhrelid = $1 ORDER BY i.inhseqno",
            &[&oid],
        )?;
        let parents = parents.iter().map(|row| row.try_get(0)).collect::<Result<Vec<String>, _>>()?.join(", ");
        let create = match relation {
            "f" => "CREATE FOREIGN TABLE",
            _ if unlogged => "CREATE UNLOGGED TABLE",
            _ => "CREATE TABLE",
        };
        let body = lines.iter().map(|line| format!("    {line}")).collect::<Vec<_>>().join(",\n");
        let mut ddl = match &bound {
            // The columns are those of the parent
            Some(bound) => {
                let constraints: Vec<_> = lines.iter().filter(|line| line.starts_with("CONSTRAINT ")).map(|line| format!("    {line}")).collect();
                let own = if constraints.is_empty() { String::new() } else { format!(" (\n{}\n)", constraints.join(",\n")) };
                format!("{create} {full} PARTITION OF {parents}{own}\n{bound}")
            }
            None if parents.is_empty() => format!("{create} {full} (\n{body}\n)"),
            None => format!("{create} {full} (\n{body}\n) INHERITS ({parents})"),
        };
        if let Some(key) = key {
            ddl.push_str(&format!("\nPARTITION BY {key}"));
        }
        if relation == "f" {
            let sql = "SELECT format('SERVER %I', s.srvname) || COALESCE((SELECT format(' OPTIONS (%s)',
                              string_agg(format('%I %L', split_part(o, '=', 1), substr(o, strpos(o, '=') + 1)), ', ')) FROM unnest(f.ftoptions) o
                              HAVING count(*) > 0), '')
                       FROM pg_foreign_table f JOIN pg_foreign_server s ON s.oid = f.ftserver WHERE f.ftrelid = $1";
            if let Some(row) = self.query(sql, &[&oid])?.first() {
                ddl.push_str(&format!("\n{}", row.try_get::<_, String>(0)?));
            }
        }
        if let Some(options) = options {
            ddl.push_str(&format!("\nWITH ({options})"));
        }
        if let Some(space) = space {
            ddl.push_str(&format!("\nTABLESPACE {}", quote(&space)));
        }
        ddl.push_str(";\n");
        Ok(ddl)
    }
}
