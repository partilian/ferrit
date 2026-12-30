//! What every database driver has to offer. A new database is a new crate that
//! implements [`Driver`] and [`Session`]; nothing else has to change.

pub mod plan;
pub mod script;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// MySQL and MariaDB.
    Mysql,
    Oracle,
    Postgres,
    Sqlite,
}

/// How connections to PostgreSQL and MySQL are encrypted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ssl {
    Disable,
    #[default]
    Prefer,
    /// Encrypts, but does not check who the server is.
    Require,
    /// Encrypts and checks the certificate and the host name.
    VerifyFull,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Target {
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    /// PostgreSQL and MySQL: the database. Oracle: the service, or a TNS alias when `host`
    /// is empty. SQLite: the file.
    pub database: String,
    pub user: String,
    pub ssl: Ssl,
    /// Commit after every statement.
    pub autocommit: bool,
    /// Nothing may be changed, neither by a statement nor by a function it calls.
    pub read_only: bool,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            kind: Kind::Sqlite,
            host: String::new(),
            port: 0,
            database: String::new(),
            user: String::new(),
            ssl: Ssl::default(),
            autocommit: true,
            read_only: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    /// Shown right-aligned.
    pub numeric: bool,
}

/// Values as text; `None` is NULL.
pub type Row = Vec<Option<String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Stop,
}

/// Receives the rows of a query. `page` may block until somebody wants more rows,
/// so a driver reads from the server only as much as is looked at.
pub trait Sink {
    fn columns(&mut self, columns: Vec<Column>);
    fn page_size(&self) -> usize;
    fn page(&mut self, rows: Vec<Row>) -> Flow;
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Done {
    /// Rows changed by the statement, if the database reported a number.
    pub affected: Option<u64>,
    /// What the statement printed, for example with DBMS_OUTPUT.
    pub output: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Object {
    pub name: String,
    pub kind: ObjectKind,
}

/// A procedure or function, alone or in a package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Routine {
    pub name: String,
    pub kind: ObjectKind,
    pub parameters: Vec<Parameter>,
    /// The type a function returns.
    pub returns: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Parameter {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    /// In lower case: in, out or in out.
    pub direction: String,
    /// It may be left out in a call.
    pub optional: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    Table,
    View,
    Index,
    Sequence,
    Procedure,
    Function,
    Package,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TableColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
}

/// A table or view with its columns, for completion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Table {
    pub name: String,
    /// Name and type.
    pub columns: Vec<(String, String)>,
}

/// Puts rows of table, column and type together. Rows of a table must follow each other.
pub fn tables(rows: impl IntoIterator<Item = (String, String, String)>) -> Vec<Table> {
    let mut tables: Vec<Table> = Vec::new();
    for (table, column, type_name) in rows {
        if tables.last().is_none_or(|last| last.name != table) {
            tables.push(Table { name: table, columns: Vec::new() });
        }
        if let Some(last) = tables.last_mut() {
            last.columns.push((column, type_name));
        }
    }
    tables
}

/// What the sessions of a server do right now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Activity {
    pub sessions: Vec<Peer>,
    /// What the user may not see, and why.
    pub note: Option<String>,
}

/// A session of the server, whoever it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Peer {
    /// Names exactly this session, also if the server uses its number again.
    pub key: String,
    /// The number people know it by.
    pub id: String,
    pub user: String,
    pub database: String,
    pub program: String,
    pub client: String,
    pub state: String,
    /// It runs a statement.
    pub active: bool,
    /// How long it has been in this state.
    pub seconds: Option<f64>,
    /// How long its transaction has been open.
    pub transaction_seconds: Option<f64>,
    /// The running statement, or the last one.
    pub sql: Option<String>,
    pub waits: Option<String>,
    /// The numbers of the sessions it waits for.
    pub blocked_by: Vec<String>,
    pub locks: Vec<Lock>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Lock {
    pub object: String,
    pub mode: String,
    /// `false`: the session still waits for it.
    pub granted: bool,
}

pub trait Driver {
    fn connect(&self, target: &Target, password: &str) -> Result<Box<dyn Session>>;
}

/// One connection. It is used from one thread and may block it.
pub trait Session: Send {
    /// Name and version of the server.
    fn server(&self) -> String;
    fn run(&mut self, sql: &str, sink: &mut dyn Sink) -> Result<Done>;
    /// Stops a running statement from another thread.
    fn canceller(&self) -> Arc<dyn Fn() -> Result<()> + Send + Sync>;
    fn in_transaction(&mut self) -> bool;
    fn commit(&mut self) -> Result<()>;
    fn rollback(&mut self) -> Result<()>;

    /// All schemas and the current one. Empty if the database has no schemas.
    fn schemas(&mut self) -> Result<(Vec<String>, Option<String>)>;
    fn use_schema(&mut self, schema: &str) -> Result<()>;
    fn objects(&mut self, schema: &str) -> Result<Vec<Object>>;
    fn table_columns(&mut self, schema: &str, table: &str) -> Result<Vec<TableColumn>>;
    /// All tables and views of a schema with their columns.
    fn catalog(&mut self, schema: &str) -> Result<Vec<Table>>;

    /// The statements that create an object.
    fn ddl(&mut self, schema: &str, name: &str, kind: ObjectKind) -> Result<String>;
    /// The procedures of a package, or the one procedure or function with this name.
    fn routines(&mut self, _schema: &str, _name: &str, _kind: ObjectKind) -> Result<Vec<Routine>> {
        Ok(Vec::new())
    }
    /// How the database is going to run a statement. With `measure` the statement runs,
    /// and what it changes is rolled back.
    fn plan(&mut self, sql: &str, measure: bool) -> Result<plan::Plan>;

    /// All other sessions of the server.
    fn activity(&mut self) -> Result<Activity>;
    /// Stops the statement of another session, or with `disconnect` the whole session.
    fn stop_session(&mut self, key: &str, disconnect: bool) -> Result<()>;
}

/// Puts a name in double quotes, as all databases but MySQL want it.
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn hex(bytes: &[u8]) -> String {
    const SHOWN: usize = 64;
    let mut text = String::from("0x");
    for byte in bytes.iter().take(SHOWN) {
        text.push_str(&format!("{byte:02X}"));
    }
    if bytes.len() > SHOWN {
        text.push_str(&format!("… ({} bytes)", bytes.len()));
    }
    text
}

/// A sink that keeps everything, for metadata and tests.
#[derive(Default)]
pub struct Collect {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
}

impl Sink for Collect {
    fn columns(&mut self, columns: Vec<Column>) {
        self.columns = columns;
    }

    fn page_size(&self) -> usize {
        1000
    }

    fn page(&mut self, rows: Vec<Row>) -> Flow {
        self.rows.extend(rows);
        Flow::Continue
    }
}
