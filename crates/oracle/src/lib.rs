mod plan;
mod source;

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use ferrit_driver::{
    Activity, Column, Done, Driver, EditTarget, Flow, Kind, Lock, Object, Peer, ObjectKind, Origin, Parameter, Routine, Row, Session, Sink, Table, TableColumn,
    Target, hex,
    plan::{Node, Plan, tree},
    script::words,
    select::Selection,
    single_table,
    tables,
};
use oracle::{Connection, InitParams, SqlValue, sql_type::ToSql, oci_attr::TransactionInProgress, sql_type::OracleType};
use std::{
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

pub struct Oracle {
    /// Folder of Oracle Instant Client; empty to search in PATH.
    pub client_folder: String,
}

/// EZConnect for a host, otherwise a name from tnsnames.ora.
fn address(target: &Target) -> String {
    if target.host.is_empty() {
        return target.database.clone();
    }
    let port = if target.port == 0 { 1521 } else { target.port };
    format!("//{}:{port}/{}", target.host, target.database)
}

/// Oracle's client looks for a server that is not there for minutes, so ask first.
fn reach(target: &Target) -> Result<()> {
    const TIMEOUT: Duration = Duration::from_secs(10);
    if target.host.is_empty() {
        return Ok(());
    }
    let port = if target.port == 0 { 1521 } else { target.port };
    let host = target.host.trim_start_matches('[').trim_end_matches(']');
    let addresses = (host, port).to_socket_addrs().with_context(|| format!("there is no address for the host {host}"))?;
    let mut last = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, TIMEOUT) {
            Ok(_) => return Ok(()),
            Err(error) => last = Some(error),
        }
    }
    let error = last.map(anyhow::Error::from).unwrap_or_else(|| anyhow!("no address"));
    Err(error.context(format!("no answer from {host}, port {port}")))
}

impl Driver for Oracle {
    fn connect(&self, target: &Target, password: &str) -> Result<Box<dyn Session>> {
        // The client can be loaded only once per process
        if !InitParams::is_initialized() {
            let mut params = InitParams::new();
            if !self.client_folder.is_empty() {
                params.oracle_client_lib_dir(&self.client_folder)?;
            }
            params.init().context(
                "Oracle Instant Client was not found. Download the 64-bit client from oracle.com, \
                 unpack it and choose its folder in the settings",
            )?;
        }
        reach(target)?;
        let db = Connection::connect(&target.user, password, address(target))?;
        // Without a limit; the texts are read after every block
        db.execute("BEGIN dbms_output.enable(NULL); END;", &[])?;
        let (version, _) = db.server_version()?;
        Ok(Box::new(Open {
            db: Arc::new(db),
            version: version.to_string(),
            read_only: target.read_only,
            // A commit after each statement would also end the read-only transaction
            autocommit: target.autocommit && !target.read_only,
            manual: false,
            schema: None,
        }))
    }
}

/// How the library begins its error about a type that it does not know.
const UNREADABLE: &str = "unsupported Oracle type";

struct Open {
    db: Arc<Connection>,
    version: String,
    read_only: bool,
    autocommit: bool,
    /// Several statements belong together, so none is committed by itself.
    manual: bool,
    /// The current schema, as long as nothing may have changed it.
    schema: Option<String>,
}

fn text(value: &SqlValue) -> Result<Option<String>> {
    if value.is_null()? {
        return Ok(None);
    }
    Ok(Some(match value.oracle_type()? {
        OracleType::BLOB | OracleType::Raw(_) | OracleType::LongRaw => hex(&value.get::<Vec<u8>>()?),
        OracleType::BFILE => "(BFILE)".into(),
        OracleType::RefCursor => "(cursor)".into(),
        OracleType::Object(_) => value.to_string(),
        _ => value.get::<String>()?,
    }))
}

fn is_numeric(kind: &OracleType) -> bool {
    matches!(
        kind,
        OracleType::Number(..) | OracleType::Float(_) | OracleType::BinaryFloat | OracleType::BinaryDouble | OracleType::Int64
    )
}

impl Open {
    fn current_schema(&mut self) -> Result<String> {
        if let Some(schema) = &self.schema {
            return Ok(schema.clone());
        }
        let schema: String = self.db.query_row_as("SELECT sys_context('USERENV', 'CURRENT_SCHEMA') FROM dual", &[])?;
        self.schema = Some(schema.clone());
        Ok(schema)
    }

    /// Oracle does not tell where the values of a query come from, its text does if it is simple.
    fn origins(&mut self, sql: &str, columns: &mut [Column]) -> Result<()> {
        let Some(selection) = Selection::read(sql) else { return Ok(()) };
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        let found = selection.columns(&names);
        let schema = match &selection.schema {
            Some(schema) => schema.clone(),
            None => self.current_schema()?,
        };
        for (column, name) in columns.iter_mut().zip(found) {
            column.origin = name.map(|column| Origin { schema: schema.clone(), table: selection.table.clone(), column });
        }
        Ok(())
    }

    /// Asks for JSON and vectors as texts, because the library cannot read these types.
    /// Returns the query that does so, and the real types of its columns.
    fn as_texts(&self, sql: &str) -> Result<(String, Vec<Option<&'static str>>)> {
        let block = "DECLARE
                c INTEGER := dbms_sql.open_cursor;
                n INTEGER;
                d dbms_sql.desc_tab3;
                found CLOB;
            BEGIN
                dbms_sql.parse(c, :1, dbms_sql.native);
                dbms_sql.describe_columns3(c, n, d);
                FOR i IN 1..n LOOP found := found || d(i).col_type || ' ' || d(i).col_name || chr(10); END LOOP;
                dbms_sql.close_cursor(c);
                :2 := found;
            END;";
        let mut statement = self.db.statement(block).build()?;
        statement.execute(&[&sql, &OracleType::CLOB])?;
        let found: String = statement.bind_value(2)?;
        let mut columns = Vec::new();
        let mut types = Vec::new();
        for line in found.lines() {
            let (number, name) = line.split_once(' ').context("the columns of the query are not known")?;
            let name = ferrit_driver::quote(name);
            let (column, kind) = match number {
                "119" => (format!("JSON_SERIALIZE({name} RETURNING CLOB) AS {name}"), Some("JSON")),
                "127" => (format!("VECTOR_SERIALIZE({name} RETURNING CLOB) AS {name}"), Some("VECTOR")),
                _ => (name, None),
            };
            columns.push(column);
            types.push(kind);
        }
        // The line break ends a comment at the end of the query
        Ok((format!("SELECT {} FROM ({sql}\n)", columns.join(", ")), types))
    }

    fn query(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        let size = sink.page_size();
        let array = size.clamp(1, 1000) as u32;
        let db = self.db.clone();
        let mut types = Vec::new();
        let mut statement = db.statement(sql).fetch_array_size(array).prefetch_rows(array).build()?;
        let rows = match statement.query(&[]) {
            Err(error) if error.to_string().contains(UNREADABLE) => {
                let hint = "Ferrit cannot read this type here. Try JSON_SERIALIZE(column) or VECTOR_SERIALIZE(column) in the query";
                let text;
                (text, types) = self.as_texts(sql).with_context(|| format!("{error}. {hint}"))?;
                statement = db.statement(&text).fetch_array_size(array).prefetch_rows(array).build()?;
                statement.query(&[]).with_context(|| format!("{error}. {hint}"))?
            }
            result => result?,
        };
        let columns = rows.column_info().iter().enumerate().map(|(i, column)| Column {
            name: column.name().to_string(),
            type_name: types.get(i).copied().flatten().map_or_else(|| column.oracle_type().to_string(), String::from),
            numeric: is_numeric(column.oracle_type()),
            origin: None,
        });
        let mut columns: Vec<Column> = columns.collect();
        self.origins(sql, &mut columns)?;
        sink.columns(columns);
        let mut page: Vec<Row> = Vec::new();
        for row in rows {
            page.push(row?.sql_values().iter().map(text).collect::<Result<_>>()?);
            if page.len() == size && sink.page(std::mem::take(&mut page)) == Flow::Stop {
                return Ok(Done::default());
            }
        }
        sink.page(page);
        Ok(Done::default())
    }

    fn execute(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        let db = self.db.clone();
        let mut statement = db.statement(sql).build()?;
        if statement.is_query() {
            return self.query(sql, sink);
        }
        statement.execute(&[])?;
        if !statement.is_dml() {
            self.schema = None;
        }
        if let Some(warning) = self.db.last_warning() {
            bail!("the object was created, but it does not compile: {}", self.reasons(sql).unwrap_or_else(|| warning.to_string()));
        }
        // CALL runs PL/SQL as well
        let block = statement.is_plsql() || words(sql, Kind::Oracle).first().is_some_and(|w| w == "call");
        let affected = if statement.is_dml() { Some(statement.row_count()?) } else { None };
        let row_id = if statement.statement_type() == oracle::StatementType::Insert && affected == Some(1) { statement.last_row_id()? } else { None };
        if self.autocommit && !self.manual {
            db.commit()?;
        }
        let output = if block { self.output()? } else { Vec::new() };
        Ok(Done { affected, output, row_id })
    }
}

type Text = Option<String>;

/// The kinds of objects as DBMS_METADATA calls them.
fn metadata_kind(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "TABLE",
        ObjectKind::View => "VIEW",
        ObjectKind::Index => "INDEX",
        ObjectKind::Sequence => "SEQUENCE",
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Function => "FUNCTION",
        ObjectKind::Package => "PACKAGE",
    }
}

impl Open {
    /// What the statement has written with DBMS_OUTPUT.
    fn output(&self) -> Result<Vec<String>> {
        const MOST: usize = 10_000;
        let mut lines = Vec::new();
        let mut statement = self.db.statement("BEGIN dbms_output.get_line(:1, :2); END;").build()?;
        loop {
            statement.execute(&[&OracleType::Varchar2(32767), &OracleType::Int64])?;
            if statement.bind_value::<_, i64>(2)? != 0 {
                return Ok(lines);
            }
            if lines.len() == MOST {
                lines.push(format!("Only the first {MOST} lines are shown."));
                self.db.execute("BEGIN dbms_output.disable; dbms_output.enable(NULL); END;", &[])?;
                return Ok(lines);
            }
            lines.push(statement.bind_value::<_, Text>(1)?.unwrap_or_default());
        }
    }

    /// Why an object that was just created does not compile.
    fn reasons(&self, sql: &str) -> Option<String> {
        let header = source::header(sql)?;
        let query = "SELECT line, position, text FROM all_errors
                     WHERE owner = NVL(:1, sys_context('USERENV', 'CURRENT_SCHEMA')) AND name = :2 AND type = :3 AND attribute = 'ERROR'
                     ORDER BY sequence";
        let rows = self.db.query_as::<(i64, i64, String)>(query, &[&header.owner, &header.name, &header.kind]).ok()?;
        let mut text = String::new();
        for (line, position, reason) in rows.flatten() {
            text.push_str(&format!("\nLine {line}, character {position}: {}", reason.trim_end()));
        }
        (!text.is_empty()).then_some(text)
    }

    fn metadata(&self, kind: &str, name: &str, schema: &str) -> oracle::Result<String> {
        let sql = "SELECT dbms_metadata.get_ddl(:1, :2, :3) FROM dual";
        let text = self.db.query_row_as::<String>(sql, &[&kind, &name, &schema])?;
        Ok(format!("{}\n", text.trim()))
    }

    /// The text as it was written. Oracle shows it to everybody who may run the object.
    fn source(&self, schema: &str, name: &str, kind: &str) -> Result<Option<String>> {
        let sql = "SELECT text FROM all_source WHERE owner = :1 AND name = :2 AND type = :3 ORDER BY line";
        let lines = self.db.query_as::<Text>(sql, &[&schema, &name, &kind])?;
        let text: String = lines.collect::<oracle::Result<Vec<_>>>()?.into_iter().flatten().collect();
        Ok((!text.is_empty()).then(|| source::statement(&text, schema)))
    }

    fn names(&self, sql: &str, values: &[&dyn ToSql]) -> Result<Vec<String>> {
        Ok(self.db.query_as::<String>(sql, values)?.collect::<oracle::Result<_>>()?)
    }

    fn explain(&self, sql: &str, id: &str) -> Result<Plan> {
        self.db.execute(&format!("EXPLAIN PLAN SET STATEMENT_ID = '{id}' FOR {sql}"), &[])?;
        let steps = "SELECT id, parent_id, operation, options, object_owner, object_name, object_alias, cost, cardinality, bytes,
                            time, partition_start, partition_stop, access_predicates, filter_predicates, other_xml
                     FROM plan_table WHERE statement_id = :1 ORDER BY id";
        let nodes = self.steps(steps, &[&id], false)?;
        let text = self.lines("SELECT plan_table_output FROM TABLE(dbms_xplan.display('PLAN_TABLE', :1, 'ALL'))", &[&id])?;
        Ok(Plan { nodes, text, ..Plan::default() })
    }

    fn lines(&self, sql: &str, values: &[&dyn ToSql]) -> Result<String> {
        let lines = self.db.query_as::<Text>(sql, values)?.collect::<oracle::Result<Vec<_>>>()?;
        Ok(lines.into_iter().map(Option::unwrap_or_default).collect::<Vec<_>>().join("\n"))
    }

    /// Reads the steps of a plan. Measured ones have six more columns.
    fn steps(&self, sql: &str, values: &[&dyn ToSql], measured: bool) -> Result<Vec<Node>> {
        let mut rows = Vec::new();
        let mut active = Vec::new();
        for row in self.db.query(sql, values)? {
            let row = row?;
            let text = |i: usize| row.get::<_, Text>(i);
            let number = |i: usize| row.get::<_, Option<f64>>(i);
            let mut title = text(2)?.unwrap_or_default();
            if let Some(options) = text(3)? {
                title.push_str(&format!(" {options}"));
            }
            if let Some(name) = text(5)? {
                title.push_str(&format!(" on {name}"));
            }
            let mut notes = Vec::new();
            let names = ["Owner", "", "Alias", "", "", "Bytes", "Expected seconds", "First partition", "Last partition", "Access", "Filter"];
            for (i, name) in names.into_iter().enumerate().filter(|(_, name)| !name.is_empty()) {
                if let Some(value) = text(4 + i)? {
                    notes.push((name.to_string(), value));
                }
            }
            if let Some(more) = text(15)? {
                active.extend(plan::active(&more));
            }
            let mut node = Node { title, cost: number(7)?, rows: number(8)?, ..Node::default() };
            if measured {
                let runs = number(16)?.unwrap_or_default();
                // Oracle expects rows per run, but counts those of all runs
                if runs > 1.0 {
                    node.rows = node.rows.map(|rows| rows * runs);
                    notes.push(("Runs".into(), runs.to_string()));
                }
                node.actual_rows = Some(number(17)?.unwrap_or_default());
                node.ms = Some(number(18)?.unwrap_or_default() / 1000.0);
                for (i, name) in [(19, "Blocks read from memory"), (20, "Blocks read from disk"), (21, "Blocks written to disk")] {
                    if let Some(value) = number(i)?.filter(|value| *value > 0.0) {
                        notes.push((name.into(), value.to_string()));
                    }
                }
            }
            node.notes = notes;
            rows.push((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?, node));
        }
        Ok(tree(plan::only_active(rows, &active)))
    }

    /// Runs the statement and reads what each step did. The caller undoes its changes.
    fn measure(&self, sql: &str) -> Result<Plan> {
        // Asks first whether the user may see the result, so that nothing runs in vain
        let level = "SELECT value FROM v$parameter WHERE name = 'statistics_level' AND NOT EXISTS
                         (SELECT 1 FROM v$session s, v$sql q, v$sql_plan_statistics_all p
                          WHERE s.sid = -1 AND q.sql_id = s.prev_sql_id AND p.sql_id = q.sql_id)";
        let level = self.db.query_row_as::<String>(level, &[]).context(
            "measuring needs a right to read V$SESSION, V$SQL, V$SQL_PLAN_STATISTICS_ALL and V$PARAMETER, such as the role SELECT_CATALOG_ROLE",
        )?;
        // A text that never ran before has counters of this run only, those of parallel workers too
        let number = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let mark = format!("/* ferrit {number} */");
        // The line break ends a comment at the end of the statement
        let marked = format!("{sql}\n{mark}");
        self.db.execute("ALTER SESSION SET STATISTICS_LEVEL = ALL", &[])?;
        let found = self.run_through(&marked).and_then(|()| {
            let last = "SELECT q.sql_id, q.child_number FROM v$session s JOIN v$sql q ON q.sql_id = s.prev_sql_id AND q.child_number = s.prev_child_number
                        WHERE s.sid = sys_context('USERENV', 'SID') AND INSTR(q.sql_fulltext, :1) > 0";
            let found = self.db.query_as::<(String, i64)>(last, &[&mark])?.next();
            found.context("Oracle has not kept the counters of the statement. Try again")?.map_err(Error::from)
        });
        let restored = self.db.execute(&format!("ALTER SESSION SET STATISTICS_LEVEL = {level}"), &[]);
        let (id, child) = found?;
        restored?;
        let steps = "SELECT id, parent_id, operation, options, object_owner, object_name, object_alias, cost, cardinality, bytes,
                            time, partition_start, partition_stop, access_predicates, filter_predicates, other_xml,
                            starts, output_rows, elapsed_time, cr_buffer_gets + cu_buffer_gets, disk_reads, disk_writes
                     FROM v$sql_plan_statistics_all WHERE sql_id = :1 AND child_number = :2 ORDER BY id";
        let nodes = self.steps(steps, &[&id, &child], true)?;
        ensure!(!nodes.is_empty(), "Oracle has not kept the counters of the statement. Try again");
        let text = self.lines("SELECT plan_table_output FROM TABLE(dbms_xplan.display_cursor(:1, :2, 'ALLSTATS ALL'))", &[&id, &child])?;
        Ok(Plan { nodes, text, measured: true, notes: Vec::new() })
    }

    /// Runs a statement up to its last row, without keeping any.
    fn run_through(&self, sql: &str) -> Result<()> {
        const ARRAY: u32 = 1000;
        let mut statement = self.db.statement(sql).fetch_array_size(ARRAY).prefetch_rows(ARRAY).build()?;
        if !statement.is_query() {
            return Ok(statement.execute(&[])?);
        }
        let rows = match statement.query(&[]) {
            Err(error) if error.to_string().contains(UNREADABLE) => {
                let (text, _) = self.as_texts(sql)?;
                statement = self.db.statement(&text).fetch_array_size(ARRAY).prefetch_rows(ARRAY).build()?;
                statement.query(&[])?
            }
            result => result?,
        };
        for row in rows {
            row?;
        }
        Ok(())
    }
}

impl Session for Open {
    fn server(&self) -> String {
        format!("Oracle Database {}", self.version)
    }

    fn run(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        if !self.read_only {
            return self.execute(sql, sink);
        }
        // Oracle has this only per transaction, as its first statement
        self.db.rollback()?;
        self.db.execute("SET TRANSACTION READ ONLY", &[])?;
        let done = self.execute(sql, sink);
        self.db.rollback()?;
        done
    }

    fn canceller(&self) -> Arc<dyn Fn() -> Result<()> + Send + Sync> {
        let db = self.db.clone();
        Arc::new(move || Ok(db.break_execution()?))
    }

    fn in_transaction(&mut self) -> bool {
        self.db.oci_attr::<TransactionInProgress>().unwrap_or(false)
    }

    /// Every change opens one by itself.
    fn begin(&mut self) -> Result<()> {
        self.manual = true;
        Ok(())
    }

    /// Oracle keeps savepoints until the end of the transaction.
    fn release(&mut self, _savepoint: &str) -> Result<()> {
        Ok(())
    }

    fn commit(&mut self) -> Result<()> {
        self.manual = false;
        Ok(self.db.commit()?)
    }

    fn rollback(&mut self) -> Result<()> {
        self.manual = false;
        Ok(self.db.rollback()?)
    }

    fn schemas(&mut self) -> Result<(Vec<String>, Option<String>)> {
        let names = self.db.query_as::<String>("SELECT username FROM all_users ORDER BY username", &[])?;
        self.schema = None;
        let current = self.current_schema()?;
        Ok((names.collect::<oracle::Result<_>>()?, Some(current)))
    }

    fn use_schema(&mut self, schema: &str) -> Result<()> {
        self.schema = None;
        self.db.execute(&format!("ALTER SESSION SET CURRENT_SCHEMA = {}", ferrit_driver::quote(schema)), &[])?;
        Ok(())
    }

    fn objects(&mut self, schema: &str) -> Result<Vec<Object>> {
        let sql = "SELECT object_name, object_type FROM all_objects
                   WHERE owner = :1 AND object_type IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW', 'INDEX', 'SEQUENCE',
                                                        'PROCEDURE', 'FUNCTION', 'PACKAGE')
                     -- Neither the sequences behind identity columns nor the recycle bin
                     AND NOT (object_type = 'SEQUENCE' AND object_name LIKE 'ISEQ$$%') AND object_name NOT LIKE 'BIN$%'
                   ORDER BY object_name";
        let mut objects = Vec::new();
        for row in self.db.query_as::<(String, String)>(sql, &[&schema])? {
            let (name, kind) = row?;
            let kind = match kind.as_str() {
                "VIEW" => ObjectKind::View,
                "INDEX" => ObjectKind::Index,
                "SEQUENCE" => ObjectKind::Sequence,
                "PROCEDURE" => ObjectKind::Procedure,
                "FUNCTION" => ObjectKind::Function,
                "PACKAGE" => ObjectKind::Package,
                // A materialized view is also listed as a table
                "MATERIALIZED VIEW" => continue,
                "TABLE" => ObjectKind::Table,
                other => return Err(anyhow!("unknown kind of object: {other}")),
            };
            objects.push(Object { name, kind });
        }
        Ok(objects)
    }

    fn table_columns(&mut self, schema: &str, table: &str) -> Result<Vec<TableColumn>> {
        let sql = "SELECT c.column_name,
                          CASE WHEN c.data_type LIKE '%CHAR%'
                                    THEN c.data_type || '(' || c.char_length || ')'
                               WHEN c.data_type = 'NUMBER' AND c.data_precision IS NOT NULL
                                    THEN 'NUMBER(' || c.data_precision || ',' || c.data_scale || ')'
                               ELSE c.data_type END,
                          c.nullable,
                          (SELECT count(*) FROM all_constraints k JOIN all_cons_columns kc
                             ON kc.owner = k.owner AND kc.constraint_name = k.constraint_name
                           WHERE k.owner = c.owner AND k.table_name = c.table_name AND k.constraint_type = 'P'
                             AND k.status = 'ENABLED'
                             AND kc.column_name = c.column_name),
                          c.virtual_column
                   FROM all_tab_cols c WHERE c.owner = :1 AND c.table_name = :2 AND c.hidden_column = 'NO' ORDER BY c.column_id";
        let rows = self.db.query_as::<(String, String, String, i64, String)>(sql, &[&schema, &table])?;
        let mut columns = Vec::new();
        for row in rows {
            let (name, type_name, nullable, keys, computed) = row?;
            columns.push(TableColumn { name, type_name, nullable: nullable == "Y", primary_key: keys > 0, computed: computed == "YES" });
        }
        Ok(columns)
    }
    fn catalog(&mut self, schema: &str) -> Result<Vec<Table>> {
        let sql = "SELECT table_name, column_name, data_type FROM all_tab_columns
                   WHERE owner = :1 ORDER BY table_name, column_id";
        let rows = self.db.query_as::<(String, String, String)>(sql, &[&schema])?;
        Ok(tables(rows.collect::<oracle::Result<Vec<_>>>()?))
    }

    fn ddl(&mut self, schema: &str, name: &str, kind: ObjectKind) -> Result<String> {
        // So that the statements end as a script needs it
        self.db.execute("BEGIN dbms_metadata.set_transform_param(dbms_metadata.session_transform, 'SQLTERMINATOR', TRUE); END;", &[])?;
        let mut what = metadata_kind(kind);
        if kind == ObjectKind::Table {
            let sql = "SELECT mview_name FROM all_mviews WHERE owner = :1 AND mview_name = :2";
            if !self.names(sql, &[&schema, &name])?.is_empty() {
                what = "MATERIALIZED_VIEW";
            }
        }
        let code = matches!(kind, ObjectKind::Procedure | ObjectKind::Function | ObjectKind::Package);
        let mut ddl = match self.metadata(what, name, schema) {
            // Of the code of SYS there is only the first line
            Ok(ddl) if !(code && schema == "SYS") => ddl,
            result => {
                // Other schemas need the role SELECT_CATALOG_ROLE, but their code is in ALL_SOURCE
                let mut texts = Vec::new();
                if code {
                    texts.extend(self.source(schema, name, what)?);
                    if kind == ObjectKind::Package {
                        let body = self.source(schema, name, "PACKAGE BODY")?;
                        texts.push(body.unwrap_or_else(|| "-- There is no package body, or the user may not see it.\n".into()));
                    }
                }
                if texts.len() <= usize::from(kind == ObjectKind::Package) {
                    return Ok(result?);
                }
                return Ok(texts.join("\n"));
            }
        };
        if matches!(kind, ObjectKind::Table | ObjectKind::View) {
            // Indexes of constraints come with their constraint
            let indexes = "SELECT i.index_name FROM all_indexes i WHERE i.table_owner = :1 AND i.table_name = :2 AND i.owner = i.table_owner
                           AND i.index_type <> 'LOB' AND NOT EXISTS (SELECT 1 FROM all_constraints c
                               WHERE c.owner = i.table_owner AND c.table_name = i.table_name AND c.index_name = i.index_name)
                           ORDER BY i.index_name";
            let triggers = "SELECT trigger_name FROM all_triggers WHERE table_owner = :1 AND table_name = :2 AND owner = table_owner
                            ORDER BY trigger_name";
            for (what, sql) in [("INDEX", indexes), ("TRIGGER", triggers)] {
                for name in self.names(sql, &[&schema, &name])? {
                    ddl.push_str(&format!("\n{}", self.metadata(what, &name, schema)?));
                }
            }
            // An error means that there are no comments
            let comments = "SELECT dbms_metadata.get_dependent_ddl('COMMENT', :1, :2) FROM dual";
            if let Ok(comments) = self.db.query_row_as::<String>(comments, &[&name, &schema]) {
                ddl.push_str(&format!("\n{}\n", comments.trim()));
            }
        }
        Ok(ddl)
    }

    fn routines(&mut self, schema: &str, name: &str, kind: ObjectKind) -> Result<Vec<Routine>> {
        let package = kind == ObjectKind::Package;
        // Outside of packages the name is in OBJECT_NAME of ALL_ARGUMENTS too
        let names = if package {
            "SELECT procedure_name, NVL(overload, '0') FROM all_procedures
             WHERE owner = :1 AND object_name = :2 AND object_type = 'PACKAGE' AND procedure_name IS NOT NULL ORDER BY subprogram_id"
        } else {
            "SELECT object_name, '0' FROM all_procedures
             WHERE owner = :1 AND object_name = :2 AND object_type IN ('PROCEDURE', 'FUNCTION')"
        };
        let mut routines = Vec::new();
        for row in self.db.query_as::<(String, String)>(names, &[&schema, &name])? {
            let (name, overload) = row?;
            let kind = if package { ObjectKind::Procedure } else { kind };
            routines.push((overload, Routine { name, kind, parameters: Vec::new(), returns: None }));
        }
        let arguments = format!(
            "SELECT object_name, NVL(overload, '0'), argument_name, position, in_out, defaulted,
                    CASE WHEN type_name IS NULL THEN NVL(pls_type, data_type)
                         ELSE type_owner || '.' || type_name || NVL2(type_subname, '.' || type_subname, '') END
             FROM all_arguments WHERE owner = :1 AND {} = :2 AND {} data_level = 0 ORDER BY subprogram_id, sequence",
            if package { "package_name" } else { "object_name" },
            if package { "" } else { "package_name IS NULL AND" },
        );
        for row in self.db.query_as::<(String, String, Text, i64, String, String, Text)>(&arguments, &[&schema, &name])? {
            let (name, overload, argument, position, direction, defaulted, type_name) = row?;
            let Some((_, routine)) = routines.iter_mut().find(|(o, r)| *o == overload && r.name == name) else { continue };
            // A procedure without parameters has one row without a type
            let Some(type_name) = type_name else { continue };
            match argument {
                None if position == 0 => {
                    routine.kind = ObjectKind::Function;
                    routine.returns = Some(type_name);
                }
                None => {}
                Some(name) => routine.parameters.push(Parameter {
                    name,
                    type_name,
                    direction: if direction == "IN/OUT" { "in out".into() } else { direction.to_lowercase() },
                    optional: defaulted == "Y",
                }),
            }
        }
        Ok(routines.into_iter().map(|(_, routine)| routine).collect())
    }

    fn edit_target(&mut self, origins: &[Option<Origin>]) -> Result<EditTarget> {
        ensure!(
            origins.iter().any(Option::is_some),
            "in Oracle Ferrit can change only the rows of a plain query: SELECT columns FROM one table, with or without WHERE and ORDER BY"
        );
        let (schema, table) = single_table(origins)?;
        let (mut schema, mut table) = (schema.to_string(), table.to_string());
        let mut columns = self.table_columns(&schema, &table)?;
        if columns.is_empty() {
            let sql = "SELECT table_owner, table_name FROM all_synonyms WHERE synonym_name = :1 AND owner IN (:2, 'PUBLIC') AND db_link IS NULL
                       ORDER BY DECODE(owner, 'PUBLIC', 1, 0)";
            if let Some(found) = self.db.query_as::<(String, String)>(sql, &[&table, &schema])?.next() {
                (schema, table) = found?;
                columns = self.table_columns(&schema, &table)?;
            }
        }
        let names: Vec<_> = origins.iter().map(|o| o.as_ref().map(|o| o.column.clone())).collect();
        ferrit_driver::edit_target(&schema, &table, &columns, &names)
    }

    fn activity(&mut self) -> Result<Activity> {
        let sql = "SELECT s.sid || ',' || s.serial#, TO_CHAR(s.sid), s.username, s.schemaname, s.program, s.machine, s.status,
                          CASE WHEN s.wait_class <> 'Idle' AND s.state = 'WAITING' THEN s.event END, s.last_call_et,
                          (t.start_date - SYSDATE) * -86400, q.sql_text, TO_CHAR(s.blocking_session)
                   FROM v$session s LEFT JOIN v$transaction t ON t.addr = s.taddr
                   LEFT JOIN v$sql q ON q.sql_id = NVL(s.sql_id, s.prev_sql_id) AND q.child_number = NVL(s.sql_child_number, s.prev_child_number)
                   WHERE s.type = 'USER' AND s.sid <> sys_context('USERENV', 'SID') ORDER BY s.sid";
        let rows = self.db.query(sql, &[]).context("seeing the sessions needs a right to read V$SESSION, such as the role SELECT_CATALOG_ROLE")?;
        let mut sessions = Vec::new();
        for row in rows {
            let row = row?;
            let text = |i: usize| Ok::<_, oracle::Error>(row.get::<_, Text>(i)?.unwrap_or_default());
            let state = text(6)?;
            sessions.push(Peer {
                key: text(0)?, id: text(1)?, user: text(2)?, database: text(3)?, program: text(4)?, client: text(5)?,
                active: state == "ACTIVE",
                state: state.to_lowercase(),
                waits: row.get(7)?,
                seconds: row.get(8)?,
                transaction_seconds: row.get(9)?,
                sql: row.get(10)?,
                blocked_by: row.get::<_, Text>(11)?.into_iter().collect(),
                locks: Vec::new(),
            });
        }
        let locks = "SELECT TO_CHAR(l.session_id), o.owner || '.' || o.object_name,
                            DECODE(l.locked_mode, 1, 'null', 2, 'row share', 3, 'row exclusive', 4, 'share', 5, 'share row exclusive', 6, 'exclusive', 'none')
                     FROM v$locked_object l JOIN all_objects o ON o.object_id = l.object_id";
        let locks = self.db.query_as::<(String, String, String)>(locks, &[]).and_then(|rows| rows.collect::<oracle::Result<Vec<_>>>());
        let note = locks.as_ref().err().map(|error| format!("The locks are not known: {error}"));
        for (id, object, mode) in locks.unwrap_or_default() {
            if let Some(peer) = sessions.iter_mut().find(|peer| peer.id == id) {
                peer.locks.push(Lock { object, mode, granted: true });
            }
        }
        Ok(Activity { sessions, note })
    }

    fn stop_session(&mut self, key: &str, disconnect: bool) -> Result<()> {
        ensure!(key.chars().all(|c| c.is_ascii_digit() || c == ','), "this is no session");
        let sql = if disconnect { format!("ALTER SYSTEM KILL SESSION '{key}' IMMEDIATE") } else { format!("ALTER SYSTEM CANCEL SQL '{key}'") };
        self.db.execute(&sql, &[])?;
        Ok(())
    }

    fn plan(&mut self, sql: &str, measure: bool) -> Result<Plan> {
        ensure!(source::is_single(sql), "a plan is made for one statement at a time");
        if measure {
            let first = words(sql, Kind::Oracle).into_iter().next().unwrap_or_default();
            ensure!(
                matches!(first.as_str(), "select" | "with" | "insert" | "update" | "delete" | "merge"),
                "in Oracle Ferrit measures only queries, INSERT, UPDATE, DELETE and MERGE, because other statements cannot be rolled back"
            );
        }
        // The steps go into a table, which counts as a change of the transaction
        let was_open = self.in_transaction();
        if was_open {
            self.db.execute("SAVEPOINT ferrit_plan", &[])?;
        } else if measure && self.read_only {
            self.db.rollback()?;
            self.db.execute("SET TRANSACTION READ ONLY", &[])?;
        }
        let plan = if measure { self.measure(sql) } else { self.explain(sql, "ferrit") };
        if was_open {
            self.db.execute("ROLLBACK TO SAVEPOINT ferrit_plan", &[])?;
        } else {
            self.db.rollback()?;
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let mut target = Target { host: "db1".into(), database: "ORCL".into(), ..Target::default() };
        assert_eq!(address(&target), "//db1:1521/ORCL");
        target.port = 1522;
        assert_eq!(address(&target), "//db1:1522/ORCL");
        target.host.clear();
        assert_eq!(address(&target), "ORCL");
    }
}
