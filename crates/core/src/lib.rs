//! Everything of Ferrit except the window: saved connections, open sessions,
//! history and settings.

mod export;
mod rows;
mod secret;
mod session;
mod store;

pub use ferrit_driver::script::{Statement, split};
pub use export::{Exported, Format};
pub use ferrit_driver::plan::Plan;
pub use ferrit_driver::{Activity, Column, EditTarget, Origin, Kind, Object, ObjectKind, Routine, Row, Ssl, Table, TableColumn, Target};
pub use rows::{RowChange, SavedRows};
pub use session::{Answer, Opened};
pub use store::{Connection, HistoryEntry, Settings, Snippet};

use anyhow::{Context, Result, ensure};
use ferrit_driver::{Driver, Session, script::{only_reads, words}};
use session::Worker;
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};
use store::Store;

/// A connection the user has opened. The tree reads over a session of its own, so it
/// works during a long query and does not get into the user's transactions.
struct Open {
    connection: Connection,
    /// Only in memory, for the sessions of further tabs.
    password: String,
    tree: Worker,
}

/// The session of one editor tab, with a transaction of its own.
struct Tab {
    open: u64,
    connection: Arc<Open>,
    work: Worker,
    cancelled: AtomicBool,
}

pub struct Workbench {
    store: Mutex<Store>,
    open: Mutex<HashMap<u64, Arc<Open>>>,
    tabs: Mutex<HashMap<u64, Arc<Tab>>>,
    next: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn connect(target: &Target, password: &str, settings: &Settings) -> Result<Box<dyn Session>> {
    match target.kind {
        Kind::Sqlite => ferrit_sqlite::Sqlite.connect(target, password),
        Kind::Postgres => ferrit_postgres::Postgres.connect(target, password),
        Kind::Mysql => ferrit_mysql::Mysql.connect(target, password),
        Kind::Oracle => {
            ferrit_oracle::Oracle { client_folder: settings.oracle_client.clone() }.connect(target, password)
        }
    }
}

impl Workbench {
    pub fn new(folder: &Path) -> Result<Self> {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
        Ok(Self {
            store: Mutex::new(Store::open(&folder.join("ferrit.db"))?),
            open: Mutex::default(),
            tabs: Mutex::default(),
            next: AtomicU64::new(1),
        })
    }

    pub fn connections(&self) -> Result<Vec<Connection>> {
        lock(&self.store).connections()
    }

    /// `password`: `None` keeps the saved one, an empty one forgets it.
    pub fn save_connection(&self, connection: &Connection, password: Option<&str>) -> Result<i64> {
        let (id, name) = {
            let store = lock(&self.store);
            let id = store.save_connection(connection)?;
            (id, store.secret(id)?)
        };
        match password {
            None => {}
            Some("") => secret::forget(&name)?,
            Some(password) => secret::save(&name, password)?,
        }
        Ok(id)
    }

    pub fn forget_passwords(&self) -> Result<()> {
        let store = lock(&self.store);
        for connection in store.connections()? {
            secret::forget(&store.secret(connection.id)?)?;
        }
        Ok(())
    }

    pub fn delete_connection(&self, id: i64) -> Result<()> {
        let store = lock(&self.store);
        secret::forget(&store.secret(id)?)?;
        store.delete_connection(id)
    }

    /// `None` if a password is needed but not saved.
    fn password(&self, connection: &Connection, given: Option<String>) -> Result<Option<String>> {
        match given {
            Some(password) => Ok(Some(password)),
            None if connection.target.kind == Kind::Sqlite => Ok(Some(String::new())),
            None if connection.id == 0 => Ok(None),
            None => {
                let name = lock(&self.store).secret(connection.id)?;
                secret::load(&name)
            }
        }
    }

    /// Connects and disconnects. Returns the name of the server.
    pub fn test_connection(&self, connection: &Connection, password: Option<String>) -> Result<String> {
        let password = self.password(connection, password)?.unwrap_or_default();
        let settings = lock(&self.store).settings()?;
        Ok(connect(&connection.target, &password, &settings)?.server())
    }

    pub fn open(&self, id: i64, password: Option<String>) -> Result<Opened> {
        let (connection, settings) = {
            let store = lock(&self.store);
            (store.connection(id)?, store.settings()?)
        };
        let Some(password) = self.password(&connection, password)? else {
            return Ok(Opened::NeedsPassword);
        };
        let target = Target { autocommit: true, ..connection.target.clone() };
        let tree = Worker::new(connect(&target, &password, &settings)?);
        let server = tree.call(|session| session.server())?;
        let session = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.open).insert(session, Arc::new(Open { connection, password, tree }));
        Ok(Opened::Session { session, server })
    }

    /// Closes all tabs too. Without a commit their changes are rolled back.
    pub fn close(&self, session: u64) {
        lock(&self.open).remove(&session);
        let tabs: Vec<_> = lock(&self.tabs).extract_if(|_, tab| tab.open == session).collect();
        for (_, tab) in tabs {
            let _ = tab.work.cancel();
        }
    }

    fn session(&self, session: u64) -> Result<Arc<Open>> {
        lock(&self.open).get(&session).cloned().context("the connection is closed")
    }

    /// Starts the session of a tab, in the given schema or in the default one.
    pub fn open_tab(&self, session: u64, schema: Option<String>) -> Result<u64> {
        let connection = self.session(session)?;
        let settings = self.settings()?;
        let mut work = connect(&connection.connection.target, &connection.password, &settings)?;
        if let Some(schema) = schema {
            work.use_schema(&schema)?;
            work.commit()?;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let tab = Tab { open: session, connection, work: Worker::new(work), cancelled: AtomicBool::new(false) };
        // The connection may have been closed while the server answered
        self.session(session)?;
        lock(&self.tabs).insert(id, Arc::new(tab));
        Ok(id)
    }

    pub fn close_tab(&self, tab: u64) {
        let tab = lock(&self.tabs).remove(&tab);
        if let Some(tab) = tab {
            let _ = tab.work.cancel();
        }
    }

    fn tab(&self, tab: u64) -> Result<Arc<Tab>> {
        lock(&self.tabs).get(&tab).cloned().context("the connection is closed")
    }

    pub fn run(&self, tab: u64, sql: &str, page: usize) -> Result<Answer> {
        let tab = self.tab(tab)?;
        let Connection { name, target, .. } = &tab.connection.connection;
        ensure!(
            !target.read_only || only_reads(sql, target.kind),
            "{name} is read-only. Ferrit runs only queries here; the setting is in the connection"
        );
        let started = Instant::now();
        let answer = tab.work.run(sql, page);
        let ms = started.elapsed().as_millis() as u64;
        let error = answer.as_ref().err().map(|e| format!("{e:#}"));
        // A full disk must not hide the result of the query
        let _ = lock(&self.store).remember(name, sql, ms, error.as_deref());
        answer.map(|answer| Answer { ms, ..answer })
    }

    /// The table behind a result, or why its rows cannot be changed.
    pub fn edit_target(&self, tab: u64, origins: Vec<Option<Origin>>) -> Result<EditTarget> {
        let tab = self.tab(tab)?;
        ensure!(!tab.connection.connection.target.read_only, "the connection is read-only");
        tab.connection.tree.call(move |s| s.edit_target(&origins))?
    }

    /// Runs changes of single rows, all or none of them, in the transaction of the tab.
    /// Returns the new values, as far as the rows can be read again.
    pub fn save_rows(&self, tab: u64, changes: Vec<RowChange>) -> Result<SavedRows> {
        let tab = self.tab(tab)?;
        let Connection { name, target, .. } = &tab.connection.connection;
        ensure!(!target.read_only, "{name} is read-only");
        for change in &changes {
            let first = |sql: &str| words(sql, target.kind).into_iter().next().unwrap_or_default();
            let one = |sql: &str| split(sql, target.kind).len() == 1;
            let reads = change.read.as_ref().is_none_or(|read| one(read) && first(read) == "select");
            let changes = matches!(first(&change.sql).as_str(), "update" | "insert" | "delete");
            ensure!(one(&change.sql) && changes && reads, "this is no change of a row");
        }
        let text = changes.iter().map(|c| format!("{};", c.sql)).collect::<Vec<_>>().join("\n");
        let autocommit = target.autocommit;
        let started = Instant::now();
        let result = tab.work.call_long(move |s| rows::save(s, &changes, autocommit)).and_then(|result| result);
        let error = result.as_ref().err().map(|e| format!("{e:#}"));
        let _ = lock(&self.store).remember(name, &text, started.elapsed().as_millis() as u64, error.as_deref());
        result
    }

    /// How the database is going to run a statement, or with `measure` how it did.
    pub fn plan(&self, tab: u64, sql: &str, measure: bool) -> Result<Plan> {
        let tab = self.tab(tab)?;
        let Connection { name, target, .. } = &tab.connection.connection;
        let [statement] = <[Statement; 1]>::try_from(split(sql, target.kind)).ok().context("a plan is made for one statement at a time")?;
        let first = words(&statement.sql, target.kind).into_iter().next().unwrap_or_default();
        ensure!(!matches!(first.as_str(), "explain" | "analyze" | "desc" | "describe"), "leave out {}, Ferrit adds it", first.to_uppercase());
        ensure!(!measure || !target.read_only || only_reads(&statement.sql, target.kind), "{name} is read-only, and measuring runs the statement");
        let started = Instant::now();
        let sql = statement.sql.clone();
        let plan = tab.work.call_long(move |s| s.plan(&sql, measure)).and_then(|plan| plan);
        if measure {
            let error = plan.as_ref().err().map(|e| format!("{e:#}"));
            let text = format!("EXPLAIN ANALYZE {}", statement.sql);
            let _ = lock(&self.store).remember(name, &text, started.elapsed().as_millis() as u64, error.as_deref());
        }
        plan
    }

    pub fn more(&self, tab: u64) -> Result<Answer> {
        self.tab(tab)?.work.more()
    }

    pub fn cancel(&self, tab: u64) -> Result<()> {
        let tab = self.tab(tab)?;
        tab.cancelled.store(true, Ordering::SeqCst);
        tab.work.cancel()
    }

    /// Writes the rows that were read already and, if the query is still open, all others.
    pub fn export(&self, tab: u64, path: &Path, format: Format, columns: &[Column], rows: &[Row], more: bool) -> Result<Exported> {
        let tab = self.tab(tab)?;
        tab.cancelled.store(false, Ordering::SeqCst);
        export::write(path, format, columns, |writer| {
            writer.rows(rows)?;
            let mut more = more;
            while more {
                ensure!(!tab.cancelled.load(Ordering::SeqCst), "the export was cancelled");
                let answer = tab.work.more()?;
                writer.rows(&answer.rows)?;
                more = answer.more;
            }
            Ok(())
        })
    }

    pub fn in_transaction(&self, tab: u64) -> Result<bool> {
        self.tab(tab)?.work.call(|s| s.in_transaction())
    }

    pub fn commit(&self, tab: u64) -> Result<bool> {
        self.tab(tab)?.work.call(|s| s.commit().map(|()| s.in_transaction()))?
    }

    pub fn rollback(&self, tab: u64) -> Result<bool> {
        self.tab(tab)?.work.call(|s| s.rollback().map(|()| s.in_transaction()))?
    }

    pub fn catalog(&self, session: u64, schema: String) -> Result<Vec<Table>> {
        self.session(session)?.tree.call(move |s| s.catalog(&schema))?
    }

    pub fn schemas(&self, session: u64) -> Result<(Vec<String>, Option<String>)> {
        self.session(session)?.tree.call(|s| s.schemas())?
    }

    pub fn use_schema(&self, tab: u64, schema: String) -> Result<()> {
        self.tab(tab)?.work.call(move |s| {
            // The server would undo the change together with the transaction
            ensure!(!s.in_transaction(), "commit or roll back first, then change the schema");
            s.use_schema(&schema)
        })?
    }

    pub fn objects(&self, session: u64, schema: String) -> Result<Vec<Object>> {
        self.session(session)?.tree.call(move |s| s.objects(&schema))?
    }

    pub fn table_columns(&self, session: u64, schema: String, table: String) -> Result<Vec<TableColumn>> {
        self.session(session)?.tree.call(move |s| s.table_columns(&schema, &table))?
    }

    pub fn ddl(&self, session: u64, schema: String, name: String, kind: ObjectKind) -> Result<String> {
        self.session(session)?.tree.call(move |s| s.ddl(&schema, &name, kind))?
    }

    pub fn routines(&self, session: u64, schema: String, name: String, kind: ObjectKind) -> Result<Vec<Routine>> {
        self.session(session)?.tree.call(move |s| s.routines(&schema, &name, kind))?
    }

    pub fn activity(&self, session: u64) -> Result<Activity> {
        self.session(session)?.tree.call(|s| s.activity())?
    }

    /// `id` is only for the history, `key` says which session is meant.
    pub fn stop_session(&self, session: u64, key: String, id: &str, disconnect: bool) -> Result<()> {
        let open = self.session(session)?;
        let Connection { name, target, .. } = &open.connection;
        ensure!(!target.read_only, "{name} is read-only, so Ferrit does not stop other sessions there");
        let started = Instant::now();
        let result = open.tree.call(move |s| s.stop_session(&key, disconnect)).and_then(|result| result);
        let text = format!("-- {} session {id}", if disconnect { "Ended" } else { "Stopped the statement of" });
        let error = result.as_ref().err().map(|e| format!("{e:#}"));
        let _ = lock(&self.store).remember(name, &text, started.elapsed().as_millis() as u64, error.as_deref());
        result
    }

    pub fn snippets(&self) -> Result<Vec<Snippet>> {
        lock(&self.store).snippets()
    }

    pub fn save_snippet(&self, snippet: &Snippet) -> Result<()> {
        lock(&self.store).save_snippet(snippet)
    }

    pub fn delete_snippet(&self, id: i64) -> Result<()> {
        lock(&self.store).delete_snippet(id)
    }

    pub fn history(&self, search: &str, connection: &str) -> Result<Vec<HistoryEntry>> {
        lock(&self.store).history(search, connection)
    }

    pub fn clear_history(&self) -> Result<()> {
        lock(&self.store).clear_history()
    }

    pub fn settings(&self) -> Result<Settings> {
        lock(&self.store).settings()
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        lock(&self.store).save_settings(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_connection_to_history() {
        let folder = std::env::temp_dir().join(format!("ferrit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("data.db");
        std::fs::write(&file, "").unwrap();
        let bench = Workbench::new(&folder).unwrap();
        let target = Target { database: file.display().to_string(), autocommit: false, ..Target::default() };
        let id = bench.save_connection(&Connection { name: "Test".into(), target, ..Default::default() }, None).unwrap();
        let Opened::Session { session, .. } = bench.open(id, None).unwrap() else { panic!("no session") };
        let tab = bench.open_tab(session, None).unwrap();

        let answer = bench.run(tab, "create table t (a int)", 10).unwrap();
        assert_eq!(answer.in_transaction, Some(true));
        assert!(bench.use_schema(tab, "x".into()).is_err());
        assert!(!bench.commit(tab).unwrap());
        assert_eq!(bench.objects(session, String::new()).unwrap().len(), 1);
        assert!(bench.run(tab, "select nonsense", 10).is_err());

        assert!(bench.ddl(session, String::new(), "t".into(), ObjectKind::Table).unwrap().starts_with("CREATE TABLE t"));
        assert_eq!(bench.plan(tab, "select * from t;", false).unwrap().nodes.len(), 1);
        for wrong in ["select 1; select 2", "explain select 1", ""] {
            assert!(bench.plan(tab, wrong, false).is_err(), "{wrong}");
        }

        // Each tab has a transaction of its own
        let other = bench.open_tab(session, None).unwrap();
        bench.run(tab, "insert into t values (1), (2), (3)", 10).unwrap();
        assert!(bench.in_transaction(tab).unwrap() && !bench.in_transaction(other).unwrap());
        assert!(bench.run(other, "select * from t", 10).unwrap().rows.is_empty());
        bench.commit(tab).unwrap();

        // Rows on the screen and the rest of the open query end up in one file
        let answer = bench.run(other, "select * from t order by a", 2).unwrap();
        assert!(answer.more);
        let csv = folder.join("t.csv");
        let done = bench.export(other, &csv, Format::Csv, &answer.columns, &answer.rows, true).unwrap();
        assert_eq!(done.rows, 3);
        assert_eq!(std::fs::read_to_string(&csv).unwrap(), "\u{feff}a\r\n1\r\n2\r\n3\r\n");
        // A query that is not open any more must not give a shorter file
        assert!(bench.export(other, &csv, Format::Csv, &answer.columns, &answer.rows, true).is_err());
        assert!(std::fs::read_to_string(&csv).unwrap().ends_with("3\r\n"));

        let history = bench.history("NONSENSE", "").unwrap();
        assert!(history.len() == 1 && history[0].error.is_some() && history[0].connection == "Test");
        bench.close_tab(other);
        assert!(bench.run(other, "select 1", 10).is_err());
        bench.close(session);
        assert!(bench.run(tab, "select 1", 10).is_err());

        let mut connection = bench.connections().unwrap().remove(0);
        connection.target.read_only = true;
        bench.save_connection(&connection, None).unwrap();
        let Opened::Session { session, .. } = bench.open(id, None).unwrap() else { panic!("no session") };
        let tab = bench.open_tab(session, None).unwrap();
        assert_eq!(bench.run(tab, "select * from t", 10).unwrap().rows.len(), 3);
        assert!(bench.run(tab, "delete from t", 10).unwrap_err().to_string().contains("read-only"));
        drop(bench);
        // The threads of the sessions close the file a moment later
        for _ in 0..50 {
            if std::fs::remove_dir_all(&folder).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
