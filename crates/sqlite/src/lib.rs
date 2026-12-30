use anyhow::{Context, Result, anyhow, bail, ensure};
use ferrit_driver::{
    Activity, Column, Done, Driver, Flow, Object, ObjectKind, Origin, Row, Session, Sink, Table, TableColumn, Target, hex,
    plan::{Node, Plan, tree},
    quote,
};
use rusqlite::{Connection, Error, OpenFlags, types::ValueRef};
use std::{sync::Arc, time::Duration};

pub struct Sqlite;

impl Driver for Sqlite {
    fn connect(&self, target: &Target, _password: &str) -> Result<Box<dyn Session>> {
        // Without CREATE, so that a typing error does not leave an empty file behind
        let access =
            if target.read_only { OpenFlags::SQLITE_OPEN_READ_ONLY } else { OpenFlags::SQLITE_OPEN_READ_WRITE };
        let flags = access | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(&target.database, flags)
            .with_context(|| format!("cannot open the file {}", target.database))?;
        db.busy_timeout(Duration::from_secs(5))?;
        // SQLite opens any file and complains only when it reads
        db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok(Box::new(Open { db, autocommit: target.autocommit }))
    }
}

struct Open {
    db: Connection,
    autocommit: bool,
}

/// Text of a value and whether it is a number.
fn text(value: ValueRef) -> (Option<String>, bool) {
    match value {
        ValueRef::Null => (None, false),
        ValueRef::Integer(number) => (Some(number.to_string()), true),
        ValueRef::Real(number) => (Some(format!("{number:?}")), true),
        ValueRef::Text(bytes) => (Some(String::from_utf8_lossy(bytes).into_owned()), false),
        ValueRef::Blob(bytes) => (Some(hex(bytes)), false),
    }
}

impl Open {
    fn execute(&self, sql: &str, sink: &mut dyn Sink) -> rusqlite::Result<Done> {
        let mut statement = self.db.prepare(sql)?;
        let count = statement.column_count();
        let first = sql.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let own_transaction = matches!(
            first.as_str(),
            "begin" | "commit" | "end" | "rollback" | "savepoint" | "release" | "pragma" | "vacuum" | "attach" | "detach"
        );
        if !self.autocommit && self.db.is_autocommit() && !statement.readonly() && !own_transaction {
            self.db.execute_batch("BEGIN")?;
        }
        if count == 0 {
            statement.raw_execute()?;
        } else {
            // SQLite has no fixed column types, so the first page decides what is a number
            let names: Vec<(String, Option<Origin>)> = statement
                .columns_with_metadata()
                .iter()
                .map(|column| {
                    let origin = match (column.database_name(), column.table_name(), column.origin_name()) {
                        // Names of attached files would need more than the tree knows
                        (Some("main"), Some(table), Some(column)) => {
                            Some(Origin { schema: String::new(), table: table.into(), column: column.into() })
                        }
                        _ => None,
                    };
                    (column.name().to_string(), origin)
                })
                .collect();
            let size = sink.page_size().max(1);
            let mut rows = statement.raw_query();
            let mut page: Vec<Row> = Vec::new();
            let mut numbers = vec![(false, false); count];
            let mut described = false;
            let describe = |numbers: &[(bool, bool)], sink: &mut dyn Sink| {
                let columns = names.iter().zip(numbers).map(|((name, origin), &(number, other))| Column {
                    name: name.clone(),
                    type_name: String::new(),
                    numeric: number && !other,
                    origin: origin.clone(),
                });
                sink.columns(columns.collect());
            };
            loop {
                let row = rows.next()?;
                if row.is_none() || page.len() == size {
                    if !described {
                        describe(&numbers, sink);
                        described = true;
                    }
                    let flow = sink.page(std::mem::take(&mut page));
                    if row.is_none() || flow == Flow::Stop {
                        break;
                    }
                }
                let Some(row) = row else { break };
                let mut values = Vec::with_capacity(count);
                for (i, seen) in numbers.iter_mut().enumerate() {
                    let (value, number) = text(row.get_ref(i)?);
                    if value.is_some() {
                        if number { seen.0 = true } else { seen.1 = true }
                    }
                    values.push(value);
                }
                page.push(values);
            }
        }
        let changes = matches!(first.as_str(), "insert" | "update" | "delete" | "replace" | "with");
        let affected = (changes && !statement.readonly()).then(|| self.db.changes());
        Ok(Done { affected, output: Vec::new() })
    }
}

fn write_text(nodes: &[Node], level: usize, text: &mut String) {
    for node in nodes {
        text.push_str(&format!("{}{}\n", "  ".repeat(level), node.title));
        write_text(&node.children, level + 1, text);
    }
}

impl Session for Open {
    fn server(&self) -> String {
        format!("SQLite {}", rusqlite::version())
    }

    fn run(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        self.execute(sql, sink).map_err(|error| match error {
            // Without the statement and the number that the library adds
            Error::SqlInputError { msg, .. } | Error::SqliteFailure(_, Some(msg)) => anyhow!(msg),
            other => other.into(),
        })
    }
    fn canceller(&self) -> Arc<dyn Fn() -> Result<()> + Send + Sync> {
        let handle = self.db.get_interrupt_handle();
        Arc::new(move || {
            handle.interrupt();
            Ok(())
        })
    }

    fn in_transaction(&mut self) -> bool {
        !self.db.is_autocommit()
    }

    fn commit(&mut self) -> Result<()> {
        if self.in_transaction() {
            self.db.execute_batch("COMMIT")?;
        }
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        if self.in_transaction() {
            self.db.execute_batch("ROLLBACK")?;
        }
        Ok(())
    }

    fn schemas(&mut self) -> Result<(Vec<String>, Option<String>)> {
        Ok((Vec::new(), None))
    }

    fn use_schema(&mut self, _schema: &str) -> Result<()> {
        bail!("SQLite has no schemas")
    }

    fn objects(&mut self, _schema: &str) -> Result<Vec<Object>> {
        let sql = "SELECT name, type FROM sqlite_schema
                   WHERE type IN ('table', 'view', 'index') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name";
        let mut statement = self.db.prepare(sql)?;
        let objects = statement.query_map([], |row| {
            let kind = match row.get_ref(1)?.as_str()? {
                "view" => ObjectKind::View,
                "index" => ObjectKind::Index,
                _ => ObjectKind::Table,
            };
            Ok(Object { name: row.get(0)?, kind })
        })?;
        Ok(objects.collect::<rusqlite::Result<_>>()?)
    }

    fn table_columns(&mut self, _schema: &str, table: &str) -> Result<Vec<TableColumn>> {
        let mut statement = self.db.prepare(&format!("PRAGMA table_xinfo({})", quote(table)))?;
        let columns = statement.query_map([], |row| {
            Ok(TableColumn {
                name: row.get("name")?,
                type_name: row.get("type")?,
                nullable: !row.get::<_, bool>("notnull")?,
                primary_key: row.get::<_, i64>("pk")? > 0,
                // 2 and 3 are virtual and stored columns
                computed: row.get::<_, i64>("hidden")? > 1,
            })
        })?;
        Ok(columns.collect::<rusqlite::Result<_>>()?)
    }
    fn catalog(&mut self, schema: &str) -> Result<Vec<Table>> {
        let mut tables = Vec::new();
        for object in self.objects(schema)?.into_iter().filter(|o| matches!(o.kind, ObjectKind::Table | ObjectKind::View)) {
            // A view of a table that is gone has no columns any more
            let columns = self.table_columns(schema, &object.name).unwrap_or_default();
            tables.push(Table { name: object.name, columns: columns.into_iter().map(|c| (c.name, c.type_name)).collect() });
        }
        Ok(tables)
    }

    fn ddl(&mut self, _schema: &str, name: &str, kind: ObjectKind) -> Result<String> {
        // Indexes and triggers of a table have its name in tbl_name
        let sql = "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL
                   AND (name = ?1 AND type = ?2 OR tbl_name = ?1 AND ?2 <> 'index' AND type IN ('index', 'trigger'))
                   ORDER BY type NOT IN ('table', 'view'), type, name";
        let kind = match kind {
            ObjectKind::Table => "table",
            ObjectKind::View => "view",
            ObjectKind::Index => "index",
            _ => bail!("SQLite has no such objects"),
        };
        let mut statement = self.db.prepare(sql)?;
        let texts = statement.query_map([name, kind], |row| Ok(format!("{};\n", row.get::<_, String>(0)?)))?;
        let texts = texts.collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(!texts.is_empty(), "{name} does not exist any more, or SQLite has created it by itself");
        Ok(texts.join("\n"))
    }

    fn activity(&mut self) -> Result<Activity> {
        bail!("SQLite has no server and no sessions")
    }

    fn stop_session(&mut self, _key: &str, _disconnect: bool) -> Result<()> {
        bail!("SQLite has no server and no sessions")
    }

    fn plan(&mut self, sql: &str, measure: bool) -> Result<Plan> {
        ensure!(!measure, "SQLite cannot measure a plan");
        let explain = |error| match error {
            Error::SqlInputError { msg, .. } | Error::SqliteFailure(_, Some(msg)) => anyhow!(msg),
            other => other.into(),
        };
        let mut statement = self.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).map_err(explain)?;
        let rows = statement.query_map([], |row| {
            let node = Node { title: row.get(3)?, ..Node::default() };
            Ok((row.get::<_, i64>(0)?, Some(row.get::<_, i64>(1)?), node))
        })?;
        let nodes = tree(rows.collect::<rusqlite::Result<_>>()?);
        let mut text = String::new();
        write_text(&nodes, 0, &mut text);
        Ok(Plan { nodes, text, ..Plan::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrit_driver::Collect;

    fn open(autocommit: bool) -> Open {
        let mut open = Open { db: Connection::open_in_memory().unwrap(), autocommit: true };
        open.run("create table t (id integer primary key, name text not null, x)", &mut Collect::default()).unwrap();
        open.autocommit = autocommit;
        open
    }

    #[test]
    fn values_and_columns() {
        let mut open = open(true);
        let done = open.run("insert into t values (1, 'a', null), (2, 'b', x'00ff')", &mut Collect::default()).unwrap();
        assert_eq!(done.affected, Some(2));
        let mut sink = Collect::default();
        let done = open.run("select id, name, x, 1.0 as r from t", &mut sink).unwrap();
        assert_eq!(done.affected, None);
        assert_eq!(sink.columns.iter().map(|c| c.numeric).collect::<Vec<_>>(), [true, false, false, true]);
        let row = |values: [Option<&str>; 4]| values.map(|v| v.map(String::from)).to_vec();
        assert_eq!(sink.rows[0], row([Some("1"), Some("a"), None, Some("1.0")]));
        assert_eq!(sink.rows[1][2].as_deref(), Some("0x00FF"));
    }

    #[test]
    fn an_empty_result_has_columns() {
        let mut sink = Collect::default();
        open(true).run("select * from t", &mut sink).unwrap();
        assert_eq!((sink.columns.len(), sink.rows.len()), (3, 0));
    }

    #[test]
    fn manual_transactions() {
        let mut open = open(false);
        open.run("select * from t", &mut Collect::default()).unwrap();
        assert!(!open.in_transaction());
        open.run("insert into t values (1, 'a', 1)", &mut Collect::default()).unwrap();
        assert!(open.in_transaction());
        open.rollback().unwrap();
        let mut sink = Collect::default();
        open.run("select * from t", &mut sink).unwrap();
        assert!(sink.rows.is_empty() && !open.in_transaction());
    }

    #[test]
    fn metadata() {
        let mut open = open(true);
        open.run("create index t_name on t (name)", &mut Collect::default()).unwrap();
        let names: Vec<_> = open.objects("").unwrap().into_iter().map(|o| (o.name, o.kind)).collect();
        assert_eq!(names, [("t".into(), ObjectKind::Table), ("t_name".into(), ObjectKind::Index)]);
        let columns = open.table_columns("", "t").unwrap();
        assert!(columns[0].primary_key && !columns[1].nullable && columns[2].nullable);
    }

    #[test]
    fn catalog() {
        let mut open = open(true);
        open.run("create view broken as select * from gone", &mut Collect::default()).unwrap();
        let tables = open.catalog("").unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[1].columns[1], ("name".to_string(), "TEXT".to_string()));
    }

    #[test]
    fn definitions_and_plans() {
        let mut open = open(true);
        for sql in ["create index t_name on t (name)", "create trigger g after insert on t begin delete from t where id = 0; end",
            "create view v as select 1 as a", "create table u (a text unique)", "insert into t values (1, 'a', 1)"] {
            open.run(sql, &mut Collect::default()).unwrap();
        }
        let ddl = open.ddl("", "t", ObjectKind::Table).unwrap();
        assert!(ddl.starts_with("CREATE TABLE t (id") && ddl.contains("CREATE INDEX t_name") && ddl.contains("CREATE TRIGGER g"), "{ddl}");
        assert_eq!(open.ddl("", "t_name", ObjectKind::Index).unwrap(), "CREATE INDEX t_name on t (name);\n");
        assert_eq!(open.ddl("", "v", ObjectKind::View).unwrap(), "CREATE VIEW v as select 1 as a;\n");
        assert!(open.ddl("", "sqlite_autoindex_u_1", ObjectKind::Index).is_err());

        let plan = open.plan("select * from t where name = 'a' union select * from t order by 1", false).unwrap();
        assert!(!plan.nodes.is_empty() && plan.text.contains("USING INDEX t_name"), "{}", plan.text);
        assert!(plan.nodes.iter().any(|n| !n.children.is_empty()));
        // Nothing has run
        open.plan("delete from t", false).unwrap();
        let mut sink = Collect::default();
        open.run("select * from t", &mut sink).unwrap();
        assert_eq!(sink.rows.len(), 1);
        assert_eq!(open.plan("select nonsense", false).unwrap_err().to_string(), "no such column: nonsense");
        assert!(open.plan("select 1", true).is_err());
    }

    #[test]
    fn tables_behind_a_result() {
        let mut open = open(true);
        open.run("create table u (id integer primary key, twice int generated always as (id * 2))", &mut Collect::default()).unwrap();
        let mut target = |sql: &str| {
            let mut sink = Collect::default();
            open.run(sql, &mut sink).unwrap();
            open.edit_target(&sink.columns.into_iter().map(|c| c.origin).collect::<Vec<_>>())
        };
        let found = target("select x, upper(name), id as number from t").unwrap();
        assert_eq!(found.table, "t");
        assert!(found.columns[1].is_none() && found.columns[2].as_ref().unwrap().primary_key);
        assert!(target("select id, twice from u").unwrap().columns[1].as_ref().unwrap().computed);
        assert!(target("select t.id, u.id from t join u on 1").is_err() && target("select name from t").is_err());
    }

    #[test]
    fn read_only() {
        let path = std::env::temp_dir().join(format!("ferrit-read-only-{}.db", std::process::id()));
        std::fs::write(&path, "").unwrap();
        let target = Target { database: path.display().to_string(), read_only: true, ..Target::default() };
        let mut session = Sqlite.connect(&target, "").unwrap();
        assert!(session.run("select 1", &mut Collect::default()).is_ok());
        assert!(session.run("create table t (a int)", &mut Collect::default()).is_err());
        drop(session);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_missing_file_is_not_created() {
        let path = std::env::temp_dir().join("ferrit-no-such-file.db");
        let target = Target { database: path.display().to_string(), ..Target::default() };
        assert!(Sqlite.connect(&target, "").is_err());
        assert!(!path.exists());
    }
}
