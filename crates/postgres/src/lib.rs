mod ddl;
mod plan;

use anyhow::{Context, Error, Result, anyhow, bail};
use ferrit_driver::{
    Activity, Column, Done, Driver, EditTarget, Flow, Kind, Lock, Object, Peer, ObjectKind, Origin, Row, Session, Sink, Ssl, Table, TableColumn, Target, plan::Plan, quote,
    edit_target, script::words, single_table, tables,
};
use futures_util::{TryStreamExt, pin_mut};
use native_tls::TlsConnector;
use postgres_native_tls::MakeTlsConnector;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::runtime::Runtime;
use tokio_postgres::{
    Client, Config, SimpleQueryMessage, SimpleQueryRow,
    config::SslMode,
    error::{DbError, ErrorPosition},
    types::Type,
};

const TIMEOUT: Duration = Duration::from_secs(15);
const CURSOR: &str = "ferrit_cursor";

pub struct Postgres;

/// All connections share these threads; the sessions themselves only wait.
fn runtime() -> Result<&'static Runtime> {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    Ok(RUNTIME.get_or_init(|| runtime))
}

impl Driver for Postgres {
    fn connect(&self, target: &Target, password: &str) -> Result<Box<dyn Session>> {
        let mut config = Config::new();
        config
            .host(if target.host.is_empty() { "localhost" } else { &target.host })
            .port(if target.port == 0 { 5432 } else { target.port })
            .user(&target.user)
            .password(password)
            .application_name("Ferrit")
            .connect_timeout(TIMEOUT)
            .ssl_mode(match target.ssl {
                Ssl::Disable => SslMode::Disable,
                Ssl::Prefer => SslMode::Prefer,
                Ssl::Require | Ssl::VerifyFull => SslMode::Require,
            });
        if !target.database.is_empty() {
            config.dbname(&target.database);
        }
        let trusting = target.ssl != Ssl::VerifyFull;
        let connector = TlsConnector::builder()
            .danger_accept_invalid_certs(trusting)
            .danger_accept_invalid_hostnames(trusting)
            .build()?;
        let tls = MakeTlsConnector::new(connector);
        let runtime = runtime()?;
        let client = runtime.block_on(async {
            let connect = tokio::time::timeout(TIMEOUT * 2, config.connect(tls.clone()));
            let (client, connection) = connect.await.context("the server does not answer")?.map_err(explain)?;
            // Ends when the client is dropped. Errors also reach the running query.
            tokio::spawn(async move {
                let _ = connection.await;
            });
            anyhow::Ok(client)
        })?;
        let mut open = Open { client, tls, runtime, version: String::new(), autocommit: target.autocommit || target.read_only, read_only: target.read_only, open: false };
        open.version = open.value("SHOW server_version")?.unwrap_or_default();
        Ok(Box::new(open))
    }
}

struct Open {
    client: Client,
    tls: MakeTlsConnector,
    runtime: &'static Runtime,
    version: String,
    autocommit: bool,
    read_only: bool,
    /// Whether a transaction is open. The client library does not tell.
    open: bool,
}

fn explain(error: tokio_postgres::Error) -> Error {
    match error.as_db_error() {
        Some(db) => anyhow!(describe(db, None)),
        None => Error::new(error),
    }
}

fn describe(error: &DbError, sql: Option<&str>) -> String {
    match (sql, error.position()) {
        (Some(sql), Some(ErrorPosition::Original(position))) => describe_at(error, sql, *position as usize),
        _ => describe_at(error, "", 0),
    }
}

/// `position`: the character of the statement, or 0.
fn describe_at(error: &DbError, sql: &str, position: usize) -> String {
    let mut text = format!("{}: {} ({})", error.severity(), error.message(), error.code().code());
    if position > 0 {
        let before = sql.chars().take(position - 1);
        let line = 1 + before.filter(|&c| c == '\n').count();
        text.push_str(&format!("\nLine {line} of the statement, character {position}"));
    }
    for (name, value) in [("Detail", error.detail()), ("Hint", error.hint()), ("Where", error.where_())] {
        if let Some(value) = value {
            text.push_str(&format!("\n{name}: {value}"));
        }
    }
    text
}

fn values(row: &SimpleQueryRow) -> Row {
    (0..row.len()).map(|i| row.get(i).map(String::from)).collect()
}

fn is_numeric(kind: &Type) -> bool {
    [Type::INT2, Type::INT4, Type::INT8, Type::FLOAT4, Type::FLOAT8, Type::NUMERIC, Type::OID].contains(kind)
}

impl Open {
    fn batch(&self, sql: &str) -> Result<()> {
        self.runtime.block_on(self.client.batch_execute(sql)).map_err(explain)
    }

    fn value(&self, sql: &str) -> Result<Option<String>> {
        let messages = self.runtime.block_on(self.client.simple_query(sql)).map_err(explain)?;
        Ok(messages.iter().find_map(|message| match message {
            SimpleQueryMessage::Row(row) => row.get(0).map(String::from),
            _ => None,
        }))
    }

    /// All rows as text.
    fn rows(&self, sql: &str) -> Result<Vec<Row>> {
        let messages = self.runtime.block_on(self.client.simple_query(sql)).map_err(explain)?;
        let rows = messages.iter().filter_map(|message| match message {
            SimpleQueryMessage::Row(row) => Some(values(row)),
            _ => None,
        });
        Ok(rows.collect())
    }

    /// Reads a query in pages through a cursor, in the transaction that is open.
    /// `None`: the statement has no columns and must run without a cursor.
    fn read(&self, sql: &str, sink: &mut dyn Sink) -> Result<Option<()>> {
        let explain = |error: tokio_postgres::Error| match error.as_db_error() {
            Some(db) => anyhow!(describe(db, Some(sql))),
            None => Error::new(error),
        };
        let prepared = self.runtime.block_on(self.client.prepare(sql)).map_err(explain)?;
        if prepared.columns().is_empty() {
            return Ok(None);
        }
        let columns = prepared.columns().iter().map(|column| Column {
            name: column.name().to_string(),
            type_name: column.type_().name().to_string(),
            numeric: is_numeric(column.type_()),
            origin: match (column.table_oid(), column.column_id()) {
                (Some(table), Some(column)) if table != 0 && column > 0 => {
                    Some(Origin { schema: String::new(), table: table.to_string(), column: column.to_string() })
                }
                _ => None,
            },
        });
        sink.columns(columns.collect());
        let declare = format!("DECLARE {CURSOR} NO SCROLL CURSOR FOR {sql}");
        self.runtime.block_on(self.client.batch_execute(&declare)).map_err(explain)?;
        let size = sink.page_size();
        let fetch = format!("FETCH FORWARD {size} FROM {CURSOR}");
        loop {
            let messages = self.runtime.block_on(self.client.simple_query(&fetch)).map_err(explain)?;
            let rows = messages.iter().filter_map(|message| match message {
                SimpleQueryMessage::Row(row) => Some(values(row)),
                _ => None,
            });
            let rows: Vec<Row> = rows.collect();
            let last = rows.len() < size;
            if sink.page(rows) == Flow::Stop || last {
                break;
            }
        }
        self.batch(&format!("CLOSE {CURSOR}"))?;
        Ok(Some(()))
    }

    /// Runs any other statement as it is.
    fn direct(&self, sql: &str, sink: &mut dyn Sink) -> Result<u64> {
        let explain = |error: tokio_postgres::Error| match error.as_db_error() {
            Some(db) => anyhow!(describe(db, Some(sql))),
            None => Error::new(error),
        };
        let stream = self.runtime.block_on(self.client.simple_query_raw(sql)).map_err(explain)?;
        pin_mut!(stream);
        let size = sink.page_size();
        let mut page = Vec::new();
        let mut returns_rows = false;
        let mut affected = 0;
        let mut flow = Flow::Continue;
        while let Some(message) = self.runtime.block_on(stream.try_next()).map_err(explain)? {
            match message {
                SimpleQueryMessage::RowDescription(columns) => {
                    returns_rows = true;
                    let columns = columns.iter().map(|column| Column {
                        name: column.name().to_string(),
                        type_name: String::new(),
                        ..Column::default()
                    });
                    sink.columns(columns.collect());
                }
                // After a stop the statement still has to run to its end
                SimpleQueryMessage::Row(row) if flow == Flow::Continue => {
                    page.push(values(&row));
                    if page.len() == size {
                        flow = sink.page(std::mem::take(&mut page));
                    }
                }
                SimpleQueryMessage::CommandComplete(count) => affected = count,
                _ => {}
            }
        }
        if returns_rows && flow == Flow::Continue {
            sink.page(page);
        }
        Ok(affected)
    }

    fn end(&mut self, sql: &str) -> Result<()> {
        if self.open {
            self.batch(sql)?;
            self.open = false;
        }
        Ok(())
    }

    /// After an error the server answers COMMIT with a rollback and no error, so ask first.
    fn check_can_commit(&self) -> Result<()> {
        if self.open {
            self.batch("SELECT 1").context("nothing was committed: a statement of this transaction failed, roll back")?;
        }
        Ok(())
    }
}

impl Session for Open {
    fn server(&self) -> String {
        format!("PostgreSQL {}", self.version)
    }

    fn run(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done> {
        let words = words(sql, Kind::Postgres);
        let has = |names: &[&str]| words.iter().any(|word| names.contains(&word.as_str()));
        let first = words.first().map(String::as_str).unwrap_or("");
        if first == "copy" && has(&["stdin", "stdout"]) {
            bail!("COPY with STDIN or STDOUT is not supported");
        }
        let changes = ["insert", "update", "delete", "merge"];
        let reads = matches!(first, "select" | "values" | "table") || first == "with" && !has(&changes);
        let ends = matches!(first, "commit" | "end" | "abort") || first == "rollback" && !has(&["to"]);
        if matches!(first, "commit" | "end") && !has(&["prepared"]) {
            self.check_can_commit()?;
        }
        let was_open = self.open;
        let controls = ends || matches!(first, "begin" | "start" | "savepoint" | "release" | "rollback");
        if !was_open && !controls && (reads || !self.autocommit || self.read_only) {
            self.batch(if self.read_only { "BEGIN READ ONLY" } else { "BEGIN" })?;
            self.open = true;
        }

        let result = if reads {
            match self.read(sql, sink) {
                Ok(Some(())) => Ok(0),
                Ok(None) => self.direct(sql, sink),
                Err(error) => Err(error),
            }
        } else {
            self.direct(sql, sink)
        };

        let affected = match result {
            Ok(affected) => affected,
            Err(error) => {
                // Nothing before this statement is lost
                if !was_open && self.open {
                    let _ = self.end("ROLLBACK");
                }
                return Err(error);
            }
        };
        if controls {
            self.open = !ends || has(&["chain"]) && !has(&["no"]);
        } else if !was_open && self.open {
            // A transaction that only read is closed again, so it does not hold up the
            // server's cleanup while the user looks at the rows
            let wrote = || self.value("SELECT pg_current_xact_id_if_assigned()").or_else(|_| self.value("SELECT txid_current_if_assigned()"));
            if self.autocommit || reads && wrote()?.is_none() {
                self.end("COMMIT")?;
            }
        }
        let counts = has(&changes) && !reads && matches!(first, "insert" | "update" | "delete" | "merge" | "with");
        Ok(Done { affected: counts.then_some(affected), output: Vec::new() })
    }

    fn canceller(&self) -> Arc<dyn Fn() -> Result<()> + Send + Sync> {
        let token = self.client.cancel_token();
        let tls = self.tls.clone();
        let runtime = self.runtime;
        Arc::new(move || {
            let cancel = async { tokio::time::timeout(TIMEOUT, token.cancel_query(tls.clone())).await };
            runtime.block_on(cancel).context("the server does not answer")?.map_err(explain)
        })
    }

    fn in_transaction(&mut self) -> bool {
        self.open &= !self.client.is_closed();
        self.open
    }

    fn commit(&mut self) -> Result<()> {
        self.check_can_commit()?;
        self.end("COMMIT")
    }

    fn rollback(&mut self) -> Result<()> {
        self.end("ROLLBACK")
    }

    fn schemas(&mut self) -> Result<(Vec<String>, Option<String>)> {
        let sql = "SELECT nspname::text FROM pg_namespace WHERE nspname !~ '^pg_(toast|temp)'
                   ORDER BY nspname IN ('pg_catalog', 'information_schema'), nspname";
        let rows = self.runtime.block_on(self.client.query(sql, &[])).map_err(explain)?;
        let names = rows.iter().map(|row| row.try_get(0)).collect::<Result<_, _>>()?;
        Ok((names, self.value("SELECT current_schema()")?))
    }

    fn use_schema(&mut self, schema: &str) -> Result<()> {
        let public = if schema == "public" { "" } else { ", public" };
        self.batch(&format!("SET search_path TO {}{public}", quote(schema)))
    }

    fn objects(&mut self, schema: &str) -> Result<Vec<Object>> {
        let sql = "SELECT c.relname::text, c.relkind::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm', 'i', 'I', 'S')
                   UNION ALL
                   SELECT p.proname || '(' || pg_get_function_identity_arguments(p.oid) || ')',
                          CASE WHEN p.prokind = 'p' THEN 'procedure' ELSE 'function' END
                   FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
                   WHERE n.nspname = $1 AND p.prokind <> 'a'
                   ORDER BY 1";
        let name = schema.to_string();
        let rows = self.runtime.block_on(self.client.query(sql, &[&name])).map_err(explain)?;
        let object = |row: &tokio_postgres::Row| {
            let kind = match row.try_get::<_, &str>(1)? {
                "v" | "m" => ObjectKind::View,
                "i" | "I" => ObjectKind::Index,
                "S" => ObjectKind::Sequence,
                "procedure" => ObjectKind::Procedure,
                "function" => ObjectKind::Function,
                _ => ObjectKind::Table,
            };
            Ok(Object { name: row.try_get(0)?, kind })
        };
        rows.iter().map(object).collect()
    }

    fn table_columns(&mut self, schema: &str, table: &str) -> Result<Vec<TableColumn>> {
        let sql = "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull,
                          EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary
                                  AND a.attnum = ANY (i.indkey)), a.attgenerated <> '' OR a.attidentity = 'a'
                   FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
                   ORDER BY a.attnum";
        let (schema, table) = (schema.to_string(), table.to_string());
        let rows = self.runtime.block_on(self.client.query(sql, &[&schema, &table])).map_err(explain)?;
        let column = |row: &tokio_postgres::Row| {
            Ok(TableColumn {
                name: row.try_get(0)?,
                type_name: row.try_get(1)?,
                nullable: row.try_get(2)?,
                primary_key: row.try_get(3)?,
                computed: row.try_get(4)?,
            })
        };
        rows.iter().map(column).collect()
    }
    fn catalog(&mut self, schema: &str) -> Result<Vec<Table>> {
        let sql = "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod)
                   FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid
                   WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm') AND a.attnum > 0 AND NOT a.attisdropped
                   ORDER BY c.relname, a.attnum";
        let name = schema.to_string();
        let rows = self.runtime.block_on(self.client.query(sql, &[&name])).map_err(explain)?;
        let row = |row: &tokio_postgres::Row| Ok((row.try_get(0)?, row.try_get(1)?, row.try_get(2)?));
        Ok(tables(rows.iter().map(row).collect::<Result<Vec<_>, tokio_postgres::Error>>()?))
    }

    fn ddl(&mut self, schema: &str, name: &str, kind: ObjectKind) -> Result<String> {
        self.definition(schema, name, kind)
    }

    fn edit_target(&mut self, origins: &[Option<Origin>]) -> Result<EditTarget> {
        let oid: u32 = single_table(origins)?.1.parse()?;
        let sql = "SELECT n.nspname::text, c.relname::text, a.attnum, a.attname::text FROM pg_class c
                   JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid
                   WHERE c.oid = $1 AND a.attnum > 0 AND NOT a.attisdropped";
        let rows = self.runtime.block_on(self.client.query(sql, &[&oid])).map_err(explain)?;
        let first = rows.first().context("the table does not exist any more")?;
        let (schema, table): (String, String) = (first.try_get(0)?, first.try_get(1)?);
        let mut names = Vec::new();
        for origin in origins {
            let Some(origin) = origin else {
                names.push(None);
                continue;
            };
            let number: i16 = origin.column.parse()?;
            let row = rows.iter().find(|row| row.try_get::<_, i16>(2).is_ok_and(|n| n == number));
            names.push(Some(row.context("a column does not exist any more")?.try_get(3)?));
        }
        let columns = self.table_columns(&schema, &table)?;
        edit_target(&schema, &table, &columns, &names)
    }

    fn activity(&mut self) -> Result<Activity> {
        let sql = "SELECT pid || '/' || extract(epoch FROM backend_start), pid, usename, datname, application_name, client_addr, state,
                          CASE WHEN wait_event_type IS NOT NULL AND state = 'active' THEN wait_event_type || ': ' || wait_event END,
                          extract(epoch FROM clock_timestamp() - CASE WHEN state = 'active' THEN query_start ELSE state_change END),
                          extract(epoch FROM clock_timestamp() - xact_start), query, array_to_string(pg_blocking_pids(pid), ',')
                   FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid() ORDER BY pid";
        let locks = "SELECT DISTINCT pid, CASE WHEN relation IS NULL THEN locktype
                                               WHEN n.nspname IS NOT NULL THEN format('%I.%I', n.nspname, c.relname)
                                               ELSE 'a table of another database' END, mode, granted
                     FROM pg_locks l CROSS JOIN (SELECT oid FROM pg_database WHERE datname = current_database()) d
                     LEFT JOIN pg_class c ON c.oid = l.relation AND l.database IN (0, d.oid)
                     LEFT JOIN pg_namespace n ON n.oid = c.relnamespace
                     WHERE pid <> pg_backend_pid() AND locktype <> 'virtualxid' ORDER BY 1, 4, 2, 3 LIMIT 5000";
        let mut locks: Vec<(String, Lock)> = self
            .rows(locks)?
            .into_iter()
            .map(|row| {
                let mut values = row.into_iter().map(Option::unwrap_or_default);
                let mut next = || values.next().unwrap_or_default();
                (next(), Lock { object: next(), mode: next(), granted: next() == "t" })
            })
            .collect();
        let mut hidden = false;
        let mut sessions = Vec::new();
        for row in self.rows(sql)? {
            let mut values = row.into_iter();
            let mut next = || values.next().flatten();
            let mut peer = Peer { key: next().unwrap_or_default(), id: next().unwrap_or_default(), ..Peer::default() };
            peer.user = next().unwrap_or_default();
            peer.database = next().unwrap_or_default();
            peer.program = next().unwrap_or_default();
            peer.client = next().unwrap_or_else(|| "local".into());
            let state = next();
            // The server hides what other users do from those without the right
            hidden |= state.is_none();
            peer.active = state.as_deref() == Some("active");
            peer.state = state.unwrap_or_default();
            peer.waits = next();
            peer.seconds = next().and_then(|n| n.parse().ok());
            peer.transaction_seconds = next().and_then(|n| n.parse().ok());
            peer.sql = next().filter(|sql| !sql.is_empty());
            peer.blocked_by = next().unwrap_or_default().split(',').filter(|id| !id.is_empty()).map(String::from).collect();
            peer.locks = locks.extract_if(.., |(id, _)| *id == peer.id).map(|(_, lock)| lock).collect();
            sessions.push(peer);
        }
        let note = hidden.then(|| "The details of other users need the role pg_read_all_stats.".to_string());
        Ok(Activity { sessions, note })
    }

    fn stop_session(&mut self, key: &str, disconnect: bool) -> Result<()> {
        let function = if disconnect { "pg_terminate_backend" } else { "pg_cancel_backend" };
        let sql = format!(
            "SELECT {function}(pid) FROM pg_stat_activity WHERE pid || '/' || extract(epoch FROM backend_start) = $1"
        );
        let rows = self.runtime.block_on(self.client.query(&sql, &[&key])).map_err(explain)?;
        match rows.first().map(|row| row.try_get(0)).transpose()? {
            Some(true) => Ok(()),
            _ => bail!("this session has ended already"),
        }
    }

    fn plan(&mut self, sql: &str, measure: bool) -> Result<Plan> {
        let options = if measure { "ANALYZE, BUFFERS, " } else { "" };
        let explain_sql = format!("EXPLAIN ({options}FORMAT JSON) {sql}");
        let start = explain_sql.len() - sql.len();
        // Whatever the statement does or breaks is undone, and the user's transaction goes on
        let (begin, end) = match (self.open, self.read_only) {
            (true, _) => ("SAVEPOINT ferrit_plan", "ROLLBACK TO SAVEPOINT ferrit_plan; RELEASE SAVEPOINT ferrit_plan"),
            (false, true) => ("BEGIN READ ONLY", "ROLLBACK"),
            (false, false) => ("BEGIN", "ROLLBACK"),
        };
        self.batch(begin)?;
        let result = self.runtime.block_on(async {
            // Unlike a simple query, this refuses several statements at once
            self.client.prepare(&explain_sql).await?;
            self.client.simple_query(&explain_sql).await
        });
        self.batch(end)?;
        let messages = result.map_err(|error| match error.as_db_error() {
            // Without the word that Ferrit has put in front
            Some(db) => match db.position() {
                Some(ErrorPosition::Original(at)) if *at as usize > start => {
                    anyhow!(describe_at(db, sql, *at as usize - start))
                }
                _ => anyhow!(describe(db, None)),
            },
            None => Error::new(error),
        })?;
        let lines = messages.iter().filter_map(|message| match message {
            SimpleQueryMessage::Row(row) => row.get(0),
            _ => None,
        });
        plan::read(lines.collect::<Vec<_>>().join("\n"), measure)
    }
}
