//! What every database driver has to offer. A new database is a new crate that
//! implements [`Driver`] and [`Session`]; nothing else has to change.

pub mod plan;
pub mod script;
pub mod select;

use anyhow::{Context, Result, ensure};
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    /// Shown right-aligned.
    pub numeric: bool,
    /// Where the values come from, if the database says so and they are not computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

/// The column of a table behind the column of a result. The words are those of the
/// driver: PostgreSQL has numbers here, which `edit_target` turns into names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub schema: String,
    pub table: String,
    pub column: String,
}

/// The one table whose rows a result shows, for changing them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EditTarget {
    pub schema: String,
    pub table: String,
    /// For each column of the result the one of the table, or none for a computed one.
    pub columns: Vec<Option<TableColumn>>,
}

/// Finds the only table of a result.
pub fn single_table(origins: &[Option<Origin>]) -> Result<(&str, &str)> {
    let mut found: Option<(&str, &str)> = None;
    for origin in origins.iter().flatten() {
        let table = (origin.schema.as_str(), origin.table.as_str());
        ensure!(found.is_none_or(|other| other == table), "the rows come from more than one table");
        found = Some(table);
    }
    found.context("the values are computed, not read from a table")
}

/// Matches the columns of a result with those of its table, and makes sure that every row
/// can be found again. `names` are the columns of the table behind those of the result.
pub fn edit_target(schema: &str, table: &str, columns: &[TableColumn], names: &[Option<String>]) -> Result<EditTarget> {
    let keys: Vec<&TableColumn> = columns.iter().filter(|c| c.primary_key).collect();
    ensure!(!keys.is_empty(), "{table} has no primary key, so a row cannot be found for certain. Views have none either");
    for key in keys {
        let times = names.iter().flatten().filter(|name| **name == key.name).count();
        ensure!(times > 0, "the primary key {} is not in the result", key.name);
        ensure!(times == 1, "the primary key {} is in the result more than once", key.name);
    }
    let find = |name: &Option<String>| name.as_ref().and_then(|name| columns.iter().find(|c| c.name == *name)).cloned();
    Ok(EditTarget { schema: schema.into(), table: table.into(), columns: names.iter().map(find).collect() })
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
    /// Where Oracle has put a new row.
    #[serde(skip)]
    pub row_id: Option<String>,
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
    /// The database computes it, so nobody can set it.
    pub computed: bool,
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

    /// Opens a transaction for several statements, also if every single one is committed otherwise.
    fn begin(&mut self) -> Result<()> {
        self.run("BEGIN", &mut Collect::default()).map(|_| ())
    }

    /// Forgets a savepoint and keeps what was done since.
    fn release(&mut self, savepoint: &str) -> Result<()> {
        self.run(&format!("RELEASE SAVEPOINT {savepoint}"), &mut Collect::default()).map(|_| ())
    }

    /// The table behind a result, or why its rows cannot be changed.
    fn edit_target(&mut self, origins: &[Option<Origin>]) -> Result<EditTarget> {
        let (schema, table) = single_table(origins)?;
        let columns = self.table_columns(schema, table)?;
        let names: Vec<_> = origins.iter().map(|o| o.as_ref().map(|o| o.column.clone())).collect();
        edit_target(schema, table, &columns, &names)
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_that_can_be_found_again() {
        let origin = |table: &str, column: &str| Some(Origin { schema: "s".into(), table: table.into(), column: column.into() });
        assert_eq!(single_table(&[None, origin("t", "a"), origin("t", "b")]).unwrap(), ("s", "t"));
        assert!(single_table(&[origin("t", "a"), origin("u", "a")]).is_err());
        assert!(single_table(&[None]).is_err());

        let column = |name: &str, primary_key| TableColumn { name: name.into(), type_name: "int".into(), nullable: true, primary_key, computed: false };
        let columns = [column("a", true), column("b", true), column("c", false)];
        let names = |list: &[&str]| list.iter().map(|n| (!n.is_empty()).then(|| n.to_string())).collect::<Vec<_>>();
        let target = edit_target("s", "t", &columns, &names(&["c", "", "b", "a", "c"])).unwrap();
        assert_eq!(target.columns.iter().map(|c| c.as_ref().map(|c| c.name.as_str())).collect::<Vec<_>>(), [Some("c"), None, Some("b"), Some("a"), Some("c")]);
        for wrong in [names(&["a", "c"]), names(&["a", "b", "a"])] {
            assert!(edit_target("s", "t", &columns, &wrong).is_err());
        }
        assert!(edit_target("s", "t", &columns[2..], &names(&["c"])).unwrap_err().to_string().contains("no primary key"));
    }
}
