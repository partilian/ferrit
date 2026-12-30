//! MySQL and MariaDB.

mod plan;

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use ferrit_driver::{
    Activity, Column, Done, Driver, Flow, Kind, Lock, Object, Peer, ObjectKind, Origin, Parameter, Routine, Row, Session, Sink, Ssl, Table,
    TableColumn, Target, hex,
    plan::Plan,
    script::words,
    tables,
};
use mysql::{Conn, DriverError, OptsBuilder, SslOpts, Value, consts::ColumnType, prelude::Queryable};
use std::{collections::HashMap, sync::Arc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(15);
const PROBE: &str = "ferrit_probe";
/// The character set that means bytes instead of text.
const BINARY: u16 = 63;

pub struct Mysql;

impl Driver for Mysql {
    fn connect(&self, target: &Target, password: &str) -> Result<Box<dyn Session>> {
        let trusting = target.ssl != Ssl::VerifyFull;
        let ssl = SslOpts::default()
            .with_danger_accept_invalid_certs(trusting)
            .with_danger_skip_domain_validation(trusting);
        let mut options = OptsBuilder::new()
            .ip_or_hostname(Some(if target.host.is_empty() { "localhost" } else { &target.host }))
            .tcp_port(if target.port == 0 { 3306 } else { target.port })
            .user(Some(&target.user))
            .pass(Some(password))
            .db_name(Some(&target.database).filter(|name| !name.is_empty()))
            .prefer_socket(false)
            .tcp_connect_timeout(Some(TIMEOUT))
            .tcp_keepalive_time_ms(Some(60_000))
            .connect_attrs(Some(HashMap::from([("program_name", "Ferrit")])))
            .ssl_opts((target.ssl != Ssl::Disable).then_some(ssl));
        let mut db = Conn::new(options.clone());
        if target.ssl == Ssl::Prefer && matches!(&db, Err(mysql::Error::DriverError(DriverError::TlsNotSupported))) {
            options = options.ssl_opts(None);
            db = Conn::new(options.clone());
        }
        let mut open = Open {
            db: db.map_err(explain)?,
            options,
            id: 0,
            version: String::new(),
            autocommit: target.autocommit || target.read_only,
            read_only: target.read_only,
            open: false,
        };
        open.version = open.value("SELECT VERSION()")?.unwrap_or_default();
        open.id = open.value("SELECT CONNECTION_ID()")?.context("the connection has no number")?.parse()?;
        // The server gives up on a client that does not read on. Ferrit waits until
        // somebody scrolls. Some proxies refuse the setting, which is no reason to stop.
        let _ = open.batch("SET SESSION net_write_timeout = 86400");
        if target.read_only {
            open.batch("SET SESSION TRANSACTION READ ONLY")?;
        }
        Ok(Box::new(open))
    }
}

struct Open {
    db: Conn,
    options: OptsBuilder,
    /// The number of the connection on the server.
    id: u64,
    version: String,
    autocommit: bool,
    read_only: bool,
    /// Whether a transaction is open.
    open: bool,
}

fn explain(error: mysql::Error) -> Error {
    match error {
        mysql::Error::MySqlError(e) => anyhow!("{} (error {}, {})", e.message, e.code, e.state),
        // Without the name of the type that the library puts around it
        mysql::Error::DriverError(e) => Error::new(e),
        mysql::Error::IoError(e) => Error::new(e),
        other => Error::new(other),
    }
}

/// A name in the quotes of MySQL.
fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn plain(value: Value) -> Option<String> {
    match value {
        Value::NULL => None,
        Value::Bytes(bytes) => Some(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
        other => Some(other.as_sql(true).trim_matches('\'').to_string()),
    }
}

fn is_bytes(column: &mysql::Column) -> bool {
    use ColumnType::*;
    match column.column_type() {
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY => true,
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING | MYSQL_TYPE_STRING | MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB
        | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB => column.character_set() == BINARY,
        _ => false,
    }
}

fn describe(column: &mysql::Column) -> Column {
    use ColumnType::*;
    let bytes = is_bytes(column);
    let (type_name, numeric) = match column.column_type() {
        MYSQL_TYPE_TINY => ("tinyint", true),
        MYSQL_TYPE_SHORT => ("smallint", true),
        MYSQL_TYPE_INT24 => ("mediumint", true),
        MYSQL_TYPE_LONG => ("int", true),
        MYSQL_TYPE_LONGLONG => ("bigint", true),
        MYSQL_TYPE_FLOAT => ("float", true),
        MYSQL_TYPE_DOUBLE => ("double", true),
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => ("decimal", true),
        MYSQL_TYPE_YEAR => ("year", true),
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => ("date", false),
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => ("time", false),
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => ("datetime", false),
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => ("timestamp", false),
        MYSQL_TYPE_JSON => ("json", false),
        MYSQL_TYPE_BIT => ("bit", false),
        MYSQL_TYPE_GEOMETRY => ("geometry", false),
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING if bytes => ("varbinary", false),
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => ("varchar", false),
        MYSQL_TYPE_STRING if bytes => ("binary", false),
        MYSQL_TYPE_STRING => ("char", false),
        MYSQL_TYPE_NULL => ("", false),
        _ if bytes => ("blob", false),
        _ => ("text", false),
    };
    let origin = Origin {
        schema: column.schema_str().into_owned(),
        table: column.org_table_str().into_owned(),
        column: column.org_name_str().into_owned(),
    };
    let origin = (!origin.table.is_empty() && !origin.column.is_empty()).then_some(origin);
    Column { name: column.name_str().into_owned(), type_name: type_name.into(), numeric, origin }
}

/// What a statement is, as far as transactions are concerned.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Read,
    /// About the session or the transaction; never needs a new transaction.
    Control,
    Change,
}

fn sort(sql: &str) -> Sort {
    let words = words(sql, Kind::Mysql);
    // SELECT ... FOR UPDATE, FOR SHARE and LOCK IN SHARE MODE hold locks to the end of the transaction
    let changes = ["insert", "update", "delete", "share", "lock"];
    match words.first().map(String::as_str).unwrap_or("") {
        "show" | "desc" | "describe" | "explain" | "help" => Sort::Read,
        "select" | "with" | "values" | "table" if !words.iter().any(|w| changes.contains(&w.as_str())) => Sort::Read,
        "begin" | "start" | "commit" | "rollback" | "savepoint" | "release" | "set" | "use" | "lock" | "unlock" | "flush"
        | "kill" | "xa" => Sort::Control,
        _ => Sort::Change,
    }
}

impl Open {
    fn batch(&mut self, sql: &str) -> Result<()> {
        self.db.query_drop(sql).map_err(explain)
    }

    /// All rows as text, for metadata. `?` stands for the values in turn.
    fn rows(&mut self, sql: &str, values: &[&str]) -> Result<Vec<Row>> {
        let mut values = values.iter();
        let plain_backslash = self.db.no_backslash_escape();
        let mut text = String::new();
        for (i, part) in sql.split('?').enumerate() {
            if i > 0 {
                let value = values.next().context("a value is missing")?;
                text.push_str(&Value::from(*value).as_sql(plain_backslash));
            }
            text.push_str(part);
        }
        let rows: Vec<mysql::Row> = self.db.query(text).map_err(explain)?;
        Ok(rows.into_iter().map(|row| row.unwrap_raw().into_iter().map(|v| v.and_then(plain)).collect()).collect())
    }

    fn value(&mut self, sql: &str) -> Result<Option<String>> {
        Ok(self.rows(sql, &[])?.into_iter().next().and_then(|row| row.into_iter().next().flatten()))
    }

    /// The given schema, or the current one.
    fn schema(&mut self, name: &str) -> Result<String> {
        if name.is_empty() { Ok(self.value("SELECT DATABASE()")?.unwrap_or_default()) } else { Ok(name.into()) }
    }

    /// The server knows it, but the library does not tell. Without a transaction a
    /// savepoint is gone at once, so it cannot be released.
    fn probe(&mut self) -> bool {
        self.batch(&format!("SAVEPOINT {PROBE}")).is_ok() && self.batch(&format!("RELEASE SAVEPOINT {PROBE}")).is_ok()
    }

    fn execute(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        let cancel = self.canceller();
        let mut result = self.db.query_iter(sql).map_err(explain)?;
        let mut done = Done::default();
        let mut shown = false;
        let mut hidden = 0;
        let size = sink.page_size().max(1);
        // A procedure may return several results
        while let Some(rows) = result.iter() {
            let columns = rows.columns().as_ref().to_vec();
            if columns.is_empty() {
                done.affected = Some(rows.affected_rows());
                continue;
            }
            if shown {
                hidden += 1;
                for row in rows {
                    row.map_err(explain)?;
                }
                continue;
            }
            shown = true;
            sink.columns(columns.iter().map(describe).collect());
            let bytes: Vec<bool> = columns.iter().map(is_bytes).collect();
            let mut page: Vec<Row> = Vec::new();
            let mut flow = Flow::Continue;
            for row in rows {
                let row = match row {
                    Ok(row) => row,
                    // The server ends the query that nobody wants to read on
                    Err(_) if flow == Flow::Stop => break,
                    Err(error) => return Err(explain(error)),
                };
                if flow == Flow::Stop {
                    continue;
                }
                let values = row.unwrap_raw().into_iter().zip(&bytes).map(|(value, &bytes)| match value {
                    Some(Value::Bytes(value)) if bytes => Some(hex(&value)),
                    value => value.and_then(plain),
                });
                page.push(values.collect());
                if page.len() == size {
                    flow = sink.page(std::mem::take(&mut page));
                    if flow == Flow::Stop {
                        // All remaining rows have to be read before the next statement,
                        // so make them few. Should this fail, it only takes longer.
                        let _ = cancel();
                    }
                }
            }
            if flow == Flow::Stop {
                return Ok(Done::default());
            }
            sink.page(page);
        }
        if hidden > 0 {
            done.output.push(format!("The statement returned {hidden} more result(s), which are not shown."));
        }
        if shown {
            done.affected = None;
        }
        Ok(done)
    }

    /// The text of SHOW CREATE, with the schema in front of the name.
    fn create(&mut self, what: &str, schema: &str, name: &str) -> Result<String> {
        let sql = format!("SHOW CREATE {what} {}.{}", quote(schema), quote(name));
        let rows: Vec<mysql::Row> = self.db.query(sql).map_err(explain)?;
        let row = rows.into_iter().next().context("the object does not exist any more")?;
        // Procedures and functions have their SQL mode before the text
        let at = if matches!(what, "PROCEDURE" | "FUNCTION") { 2 } else { 1 };
        let text = row.unwrap_raw().into_iter().nth(at).flatten().and_then(plain);
        let text = text.context("the user has no right to see how the object was created")?;
        Ok(qualify(&text, what, schema, name))
    }

    /// The only value of an EXPLAIN. The statement may contain question marks.
    fn single(&mut self, sql: String) -> Result<String> {
        let row: Option<mysql::Row> = self.db.query_first(sql).map_err(explain)?;
        let value = row.and_then(|row| row.unwrap_raw().into_iter().next().flatten()).and_then(plain);
        value.context("the server returned no plan")
    }

    fn explain(&mut self, sql: &str, measure: bool, maria: bool, tree: bool) -> Result<Plan> {
        if tree {
            let text = self.single(format!("EXPLAIN {} {sql}", if measure { "ANALYZE" } else { "FORMAT=TREE" }))?;
            // Older versions describe changes only as JSON
            if !text.starts_with('<') {
                return Ok(Plan { nodes: plan::from_tree(&text), text, measured: measure, notes: Vec::new() });
            }
        }
        let start = if measure && maria { "ANALYZE" } else { "EXPLAIN" };
        let text = self.single(format!("{start} FORMAT=JSON {sql}"))?;
        let (nodes, notes) = plan::from_json(&text)?;
        Ok(Plan { nodes, text, measured: measure, notes })
    }
}

fn qualify(text: &str, what: &str, schema: &str, name: &str) -> String {
    text.replacen(&format!("{what} {}", quote(name)), &format!("{what} {}.{}", quote(schema), quote(name)), 1)
}

impl Session for Open {
    fn server(&self) -> String {
        // Such as 11.8.10-MariaDB-ubu2404
        match self.version.split_once("-MariaDB") {
            Some((number, _)) => format!("MariaDB {number}"),
            None => format!("MySQL {}", self.version),
        }
    }

    fn run(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        let sort = sort(sql);
        let was_open = self.open;
        if !self.autocommit && !self.open && sort == Sort::Change {
            self.batch("START TRANSACTION")?;
            self.open = true;
        }
        let done = self.execute(sql, sink);
        // A deadlock ends the transaction, and so does DDL
        if sort != Sort::Read || self.open {
            self.open = self.probe();
        }
        if done.is_err() && !was_open && self.open && sort == Sort::Change {
            // Nothing before this statement is lost
            self.batch("ROLLBACK")?;
            self.open = false;
        }
        let mut done = done?;
        let first = words(sql, Kind::Mysql).into_iter().next().unwrap_or_default();
        if !matches!(first.as_str(), "insert" | "update" | "delete" | "replace" | "with" | "load" | "call") {
            done.affected = None;
        }
        Ok(done)
    }

    fn canceller(&self) -> Arc<dyn Fn() -> Result<()> + Send + Sync> {
        let (options, id) = (self.options.clone(), self.id);
        Arc::new(move || {
            let mut other = Conn::new(options.clone()).map_err(explain).context("cannot connect to cancel the statement")?;
            other.query_drop(format!("KILL QUERY {id}")).map_err(explain)
        })
    }

    fn in_transaction(&mut self) -> bool {
        self.open
    }

    fn commit(&mut self) -> Result<()> {
        if self.open {
            self.batch("COMMIT")?;
            self.open = false;
        }
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        if self.open {
            self.batch("ROLLBACK")?;
            self.open = false;
        }
        Ok(())
    }

    fn schemas(&mut self) -> Result<(Vec<String>, Option<String>)> {
        let sql = "SELECT schema_name FROM information_schema.schemata
                   ORDER BY schema_name IN ('information_schema', 'mysql', 'performance_schema', 'sys'), schema_name";
        let names = self.rows(sql, &[])?.into_iter().filter_map(|row| row.into_iter().next().flatten()).collect();
        Ok((names, self.value("SELECT DATABASE()")?))
    }

    fn use_schema(&mut self, schema: &str) -> Result<()> {
        self.batch(&format!("USE {}", quote(schema)))
    }

    fn objects(&mut self, schema: &str) -> Result<Vec<Object>> {
        let schema = self.schema(schema)?;
        // An index belongs to its table, only both names together tell which one it is
        let sql = "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = ?
                   UNION ALL
                   SELECT DISTINCT CONCAT(table_name, '.', index_name), 'INDEX' FROM information_schema.statistics WHERE table_schema = ?
                   UNION ALL
                   SELECT routine_name, routine_type FROM information_schema.routines
                   WHERE routine_schema = ? AND routine_type IN ('PROCEDURE', 'FUNCTION')
                   ORDER BY 1";
        let object = |row: Row| {
            let [Some(name), Some(kind)] = <[_; 2]>::try_from(row).ok()? else { return None };
            let kind = match kind.as_str() {
                "INDEX" => ObjectKind::Index,
                "SEQUENCE" => ObjectKind::Sequence,
                "PROCEDURE" => ObjectKind::Procedure,
                "FUNCTION" => ObjectKind::Function,
                kind if kind.ends_with("VIEW") => ObjectKind::View,
                _ => ObjectKind::Table,
            };
            Some(Object { name, kind })
        };
        Ok(self.rows(sql, &[&schema, &schema, &schema])?.into_iter().filter_map(object).collect())
    }

    fn table_columns(&mut self, schema: &str, table: &str) -> Result<Vec<TableColumn>> {
        let schema = self.schema(schema)?;
        let sql = "SELECT column_name, column_type, is_nullable, column_key, extra FROM information_schema.columns
                   WHERE table_schema = ? AND table_name = ? ORDER BY ordinal_position";
        let column = |row: Row| {
            let mut values = row.into_iter().map(Option::unwrap_or_default);
            let mut next = || values.next().unwrap_or_default();
            TableColumn { name: next(), type_name: next(), nullable: next() == "YES", primary_key: next() == "PRI", computed: matches!(next().as_str(), "VIRTUAL GENERATED" | "STORED GENERATED" | "PERSISTENT GENERATED") }
        };
        Ok(self.rows(sql, &[&schema, table])?.into_iter().map(column).collect())
    }

    fn catalog(&mut self, schema: &str) -> Result<Vec<Table>> {
        let schema = self.schema(schema)?;
        let sql = "SELECT table_name, column_name, column_type FROM information_schema.columns
                   WHERE table_schema = ? ORDER BY table_name, ordinal_position";
        let three = |row: Row| {
            let mut values = row.into_iter().map(Option::unwrap_or_default);
            let mut next = || values.next().unwrap_or_default();
            (next(), next(), next())
        };
        Ok(tables(self.rows(sql, &[&schema])?.into_iter().map(three)))
    }

    fn ddl(&mut self, schema: &str, name: &str, kind: ObjectKind) -> Result<String> {
        let schema = self.schema(schema)?;
        let what = match kind {
            ObjectKind::Table => "TABLE",
            ObjectKind::View => "VIEW",
            ObjectKind::Sequence => "SEQUENCE",
            ObjectKind::Procedure => "PROCEDURE",
            ObjectKind::Function => "FUNCTION",
            ObjectKind::Index => {
                let sql = "SELECT table_name FROM information_schema.statistics
                           WHERE table_schema = ? AND CONCAT(table_name, '.', index_name) = ? LIMIT 1";
                let found = self.rows(sql, &[&schema, name])?.into_iter().next().and_then(|row| row.into_iter().next().flatten());
                let table = found.context("the index does not exist any more")?;
                let text = self.create("TABLE", &schema, &table)?;
                return Ok(format!("-- MySQL creates an index together with its table.\n{text};\n"));
            }
            ObjectKind::Package => bail!("MySQL has no packages"),
        };
        // The server leaves out the schema in the text of a view while it is the current one
        let current = if kind == ObjectKind::View { self.value("SELECT DATABASE()")?.filter(|current| *current == schema) } else { None };
        if current.is_some() {
            self.batch("USE information_schema")?;
        }
        let created = self.create(what, &schema, name);
        if let Some(current) = current {
            self.batch(&format!("USE {}", quote(&current)))?;
        }
        let mut text = format!("{};\n", created?);
        if kind == ObjectKind::Table {
            // SHOW CREATE TRIGGER has the text as somebody has typed it, without the schema
            let sql = "SELECT trigger_name, action_timing, event_manipulation, action_statement, definer FROM information_schema.triggers
                       WHERE event_object_schema = ? AND event_object_table = ? ORDER BY event_manipulation, action_timing, action_order";
            for row in self.rows(sql, &[&schema, name])? {
                let mut values = row.into_iter().map(Option::unwrap_or_default);
                let mut next = || values.next().unwrap_or_default();
                let (trigger, timing, event, body, definer) = (next(), next(), next(), next(), next());
                let definer = definer.rsplit_once('@').map(|(user, host)| format!("DEFINER={}@{} ", quote(user), quote(host)));
                text.push_str(&format!(
                    "\nCREATE {}TRIGGER {}.{} {timing} {event} ON {}.{} FOR EACH ROW {body};\n",
                    definer.unwrap_or_default(), quote(&schema), quote(&trigger), quote(&schema), quote(name)
                ));
            }
        }
        Ok(text)
    }

    fn routines(&mut self, schema: &str, name: &str, kind: ObjectKind) -> Result<Vec<Routine>> {
        let schema = self.schema(schema)?;
        let what = if kind == ObjectKind::Function { "FUNCTION" } else { "PROCEDURE" };
        let sql = "SELECT ordinal_position, parameter_name, dtd_identifier, parameter_mode FROM information_schema.parameters
                   WHERE specific_schema = ? AND specific_name = ? AND routine_type = ? ORDER BY ordinal_position";
        let mut routine = Routine { name: name.into(), kind, parameters: Vec::new(), returns: None };
        for row in self.rows(sql, &[&schema, name, what])? {
            let mut values = row.into_iter().map(Option::unwrap_or_default);
            let mut next = || values.next().unwrap_or_default();
            let (position, name, type_name, mode) = (next(), next(), next(), next());
            if position == "0" {
                routine.returns = Some(type_name);
                continue;
            }
            let direction = if mode == "INOUT" { "in out".into() } else { mode.to_ascii_lowercase() };
            routine.parameters.push(Parameter { name, type_name, direction, optional: false });
        }
        Ok(vec![routine])
    }

    fn activity(&mut self) -> Result<Activity> {
        // Before the sessions: then whoever waits has its statement in the list already.
        // Both need rights that not every user has, and not every version has both
        let started = "SELECT trx_mysql_thread_id, TIMESTAMPDIFF(SECOND, trx_started, NOW()) FROM information_schema.innodb_trx";
        let waits = "SELECT waiting_pid, blocking_pid, locked_table, waiting_lock_mode, blocking_lock_mode FROM sys.innodb_lock_waits";
        let (started, waits) = (self.rows(started, &[]), self.rows(waits, &[]));
        let sql = "SELECT id, user, host, db, command, time, state, info FROM information_schema.processlist
                   WHERE id <> CONNECTION_ID() ORDER BY id";
        let mut sessions = Vec::new();
        for row in self.rows(sql, &[])? {
            let mut values = row.into_iter();
            let mut next = || values.next().flatten();
            let id = next().unwrap_or_default();
            let (user, client, database) = (next().unwrap_or_default(), next().unwrap_or_default(), next().unwrap_or_default());
            let state = next().unwrap_or_default();
            sessions.push(Peer {
                key: id.clone(), id, user, client, database,
                active: !matches!(state.as_str(), "Sleep" | "Daemon"),
                state,
                seconds: next().and_then(|n| n.parse().ok()),
                waits: next().filter(|text| !text.is_empty()),
                sql: next(),
                ..Peer::default()
            });
        }
        let note = match (&started, &waits) {
            (Err(error), _) | (_, Err(error)) => Some(format!("Who waits for whom is not known: {error}")),
            _ => None,
        };
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        for row in started.unwrap_or_default().iter().filter(|row| row.len() == 2) {
            if let Some(peer) = sessions.iter_mut().find(|peer| Some(&peer.id) == row[0].as_ref()) {
                peer.transaction_seconds = row[1].as_ref().and_then(|n| n.parse().ok());
            }
        }
        for row in waits.unwrap_or_default().iter().filter(|row| row.len() == 5) {
            for (id, mode, granted) in [(&row[0], &row[3], false), (&row[1], &row[4], true)] {
                let Some(peer) = sessions.iter_mut().find(|peer| Some(&peer.id) == id.as_ref()) else { continue };
                let lock = Lock { object: text(&row[2]), mode: text(mode), granted };
                if !peer.locks.contains(&lock) {
                    peer.locks.push(lock);
                }
                // It may have got the lock in the meantime
                if !granted && peer.active && !peer.blocked_by.contains(&text(&row[1])) {
                    peer.blocked_by.push(text(&row[1]));
                }
            }
        }
        Ok(Activity { sessions, note })
    }

    fn stop_session(&mut self, key: &str, disconnect: bool) -> Result<()> {
        let id: u64 = key.parse()?;
        self.batch(&format!("KILL {} {id}", if disconnect { "CONNECTION" } else { "QUERY" }))
    }

    fn plan(&mut self, sql: &str, measure: bool) -> Result<Plan> {
        let maria = self.version.contains("MariaDB");
        let tree = !maria && self.db.server_version() >= (8, 0, 18);
        if measure {
            ensure!(sort(sql) == Sort::Read, "MySQL and MariaDB measure only queries here, because some changes cannot be rolled back");
            ensure!(maria || tree, "this server cannot measure a plan, that needs MySQL 8.0.18 or MariaDB");
        }
        // A function in the query may write
        let own = measure && !self.open;
        if own {
            self.batch(if self.read_only { "START TRANSACTION READ ONLY" } else { "START TRANSACTION" })?;
        }
        let plan = self.explain(sql, measure, maria, tree);
        if own {
            self.batch("ROLLBACK")?;
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts() {
        for sql in ["select 1", "with a as (select 1) select * from a", "show tables", "(select 1)"] {
            assert!(sort(sql) == Sort::Read, "{sql}");
        }
        for sql in ["select * from t for update", "select * from t lock in share mode", "call p()", "with a as (select 1) delete from t"] {
            assert!(sort(sql) == Sort::Change, "{sql}");
        }
        assert!(sort("set @a = 1") == Sort::Control);
    }

    #[test]
    fn names() {
        assert_eq!(quote("a`b"), "`a``b`");
        assert_eq!(qualify("CREATE TABLE `t` (`t` int)", "TABLE", "s", "t"), "CREATE TABLE `s`.`t` (`t` int)");
        let text = "CREATE DEFINER=`u`@`%` PROCEDURE `p`() select 1";
        assert_eq!(qualify(text, "PROCEDURE", "s", "p"), "CREATE DEFINER=`u`@`%` PROCEDURE `s`.`p`() select 1");
    }
}
