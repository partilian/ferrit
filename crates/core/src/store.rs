//! Ferrit's own SQLite file with connections, history and settings. It never
//! contains passwords of connections.

use anyhow::{Context, Result, anyhow, ensure};
use ferrit_driver::Target;
use rusqlite::{Connection as Db, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, time::Duration};

const HISTORY_KEPT: i64 = 10_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    /// 0 for a new one.
    pub id: i64,
    pub name: String,
    pub folder: String,
    pub color: String,
    /// Shown as such in the window.
    pub production: bool,
    pub target: Target,
}

#[derive(Debug, Serialize)]
pub struct HistoryEntry {
    pub id: i64,
    /// Seconds since 1970.
    pub at: i64,
    pub connection: String,
    pub sql: String,
    pub ms: u64,
    pub error: Option<String>,
}

/// A piece of SQL that is typed by its name. `${...}` in it is a place to fill in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    /// 0 for a new one.
    pub id: i64,
    pub name: String,
    pub text: String,
}

const FIRST_SNIPPETS: [(&str, &str); 8] = [
    ("sel", "SELECT ${*} FROM ${table} WHERE ${condition};"),
    ("cnt", "SELECT count(*) FROM ${table};"),
    ("grp", "SELECT ${column}, count(*) FROM ${table} GROUP BY ${column} ORDER BY count(*) DESC;"),
    ("ins", "INSERT INTO ${table} (${columns}) VALUES (${values});"),
    ("upd", "UPDATE ${table} SET ${column} = ${value} WHERE ${condition};"),
    ("del", "DELETE FROM ${table} WHERE ${condition};"),
    ("cte", "WITH ${name} AS (\n  ${query}\n)\nSELECT * FROM ${name};"),
    ("dup", "SELECT ${column}, count(*) FROM ${table} GROUP BY ${column} HAVING count(*) > 1;"),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// "system", "light" or "dark".
    pub theme: String,
    /// Name of the font for SQL and values; empty for the one Ferrit chooses.
    pub font: String,
    pub font_size: u32,
    pub page_size: u32,
    /// Folder of Oracle Instant Client; empty to search in PATH.
    pub oracle_client: String,
    /// Asks GitHub for a newer version at the start and once a day.
    pub check_updates: bool,
    /// Keys that differ from the defaults, such as "run": "F9". The window knows the actions.
    pub keys: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            font: String::new(),
            font_size: 14,
            page_size: 500,
            oracle_client: String::new(),
            check_updates: true,
            keys: BTreeMap::new(),
        }
    }
}

pub struct Store {
    db: Db,
}

impl Store {
    pub fn open(file: &Path) -> Result<Self> {
        let db = Db::open(file).with_context(|| format!("cannot open {}", file.display()))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS connection (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, folder TEXT NOT NULL,
                 color TEXT NOT NULL, target TEXT NOT NULL, production INTEGER NOT NULL,
                 secret TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))));
             CREATE TABLE IF NOT EXISTS history (
                 id INTEGER PRIMARY KEY, at INTEGER NOT NULL DEFAULT (unixepoch()), connection TEXT NOT NULL,
                 sql TEXT NOT NULL, ms INTEGER NOT NULL, error TEXT);
             CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK (id = 1), value TEXT NOT NULL);",
        )?;
        // Only once, so that a deleted snippet does not come back
        if !db.table_exists(None, "snippet")? {
            db.execute_batch("BEGIN; CREATE TABLE snippet (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, text TEXT NOT NULL)")?;
            for (name, text) in FIRST_SNIPPETS {
                db.execute("INSERT INTO snippet (name, text) VALUES (?, ?)", [name, text])?;
            }
            db.execute_batch("COMMIT")?;
        }
        Ok(Self { db })
    }

    pub fn snippets(&self) -> Result<Vec<Snippet>> {
        let mut statement = self.db.prepare("SELECT id, name, text FROM snippet ORDER BY name COLLATE NOCASE")?;
        let snippets = statement.query_map([], |row| Ok(Snippet { id: row.get(0)?, name: row.get(1)?, text: row.get(2)? }))?;
        Ok(snippets.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_snippet(&self, Snippet { id, name, text }: &Snippet) -> Result<()> {
        // The completion looks for it like for a word
        ensure!(!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_'), "the name may have only letters, digits and _");
        ensure!(!text.trim().is_empty(), "the snippet is empty");
        let saved = if *id == 0 {
            self.db.execute("INSERT INTO snippet (name, text) VALUES (?, ?)", params![name, text])
        } else {
            self.db.execute("UPDATE snippet SET name = ?, text = ? WHERE id = ?", params![name, text, id])
        };
        saved.map_err(|error| match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::ConstraintViolation) => anyhow!("there is another snippet with the name {name}"),
            _ => error.into(),
        })?;
        Ok(())
    }

    pub fn delete_snippet(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM snippet WHERE id = ?", [id])?;
        Ok(())
    }

    fn read(row: &rusqlite::Row) -> rusqlite::Result<(Connection, String)> {
        let connection = Connection {
            id: row.get(0)?,
            name: row.get(1)?,
            folder: row.get(2)?,
            color: row.get(3)?,
            production: row.get(5)?,
            target: Target::default(),
        };
        Ok((connection, row.get(4)?))
    }

    fn with_target((connection, target): (Connection, String)) -> Result<Connection> {
        Ok(Connection { target: serde_json::from_str(&target)?, ..connection })
    }

    pub fn connections(&self) -> Result<Vec<Connection>> {
        let sql = "SELECT id, name, folder, color, target, production FROM connection ORDER BY folder, name COLLATE NOCASE";
        let mut statement = self.db.prepare(sql)?;
        statement.query_map([], Self::read)?.map(|row| Self::with_target(row?)).collect()
    }

    pub fn connection(&self, id: i64) -> Result<Connection> {
        let sql = "SELECT id, name, folder, color, target, production FROM connection WHERE id = ?";
        let row = self.db.query_row(sql, [id], Self::read).optional()?;
        Self::with_target(row.context("this connection was deleted")?)
    }

    pub fn save_connection(&self, c: &Connection) -> Result<i64> {
        let target = serde_json::to_string(&c.target)?;
        if c.id == 0 {
            let sql = "INSERT INTO connection (name, folder, color, target, production) VALUES (?, ?, ?, ?, ?)";
            self.db.execute(sql, params![c.name, c.folder, c.color, target, c.production])?;
            return Ok(self.db.last_insert_rowid());
        }
        let sql = "UPDATE connection SET name = ?, folder = ?, color = ?, target = ?, production = ? WHERE id = ?";
        self.db.execute(sql, params![c.name, c.folder, c.color, target, c.production, c.id])?;
        Ok(c.id)
    }

    /// The name of the connection in the password store. A number could belong to
    /// another data folder too.
    pub fn secret(&self, id: i64) -> Result<String> {
        let secret = self.db.query_row("SELECT secret FROM connection WHERE id = ?", [id], |row| row.get(0));
        secret.optional()?.context("this connection was deleted")
    }

    pub fn delete_connection(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM connection WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn remember(&self, connection: &str, sql: &str, ms: u64, error: Option<&str>) -> Result<()> {
        let insert = "INSERT INTO history (connection, sql, ms, error) VALUES (?, ?, ?, ?)";
        self.db.execute(insert, params![connection, sql, ms as i64, error])?;
        self.db.execute("DELETE FROM history WHERE id <= ?", [self.db.last_insert_rowid() - HISTORY_KEPT])?;
        Ok(())
    }

    /// The newest 500 entries. Empty arguments match everything.
    pub fn history(&self, search: &str, connection: &str) -> Result<Vec<HistoryEntry>> {
        let mut statement = self.db.prepare(
            "SELECT id, at, connection, sql, ms, error FROM history
             WHERE (?1 = '' OR instr(lower(sql), lower(?1)) > 0) AND (?2 = '' OR connection = ?2)
             ORDER BY id DESC LIMIT 500",
        )?;
        let entries = statement.query_map([search, connection], |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                at: row.get(1)?,
                connection: row.get(2)?,
                sql: row.get(3)?,
                ms: row.get::<_, i64>(4)? as u64,
                error: row.get(5)?,
            })
        })?;
        Ok(entries.collect::<rusqlite::Result<_>>()?)
    }

    pub fn clear_history(&self) -> Result<()> {
        Ok(self.db.execute_batch("DELETE FROM history; VACUUM; PRAGMA wal_checkpoint(TRUNCATE)")?)
    }

    pub fn settings(&self) -> Result<Settings> {
        let value: Option<String> = self.db.query_row("SELECT value FROM settings", [], |row| row.get(0)).optional()?;
        Ok(value.and_then(|value| serde_json::from_str(&value).ok()).unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        let sql = "INSERT INTO settings VALUES (1, ?) ON CONFLICT (id) DO UPDATE SET value = excluded.value";
        self.db.execute(sql, [serde_json::to_string(settings)?])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_older_versions() {
        let old = r#"{"theme":"dark","font_size":16,"page_size":200,"oracle_client":"","check_updates":false}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(settings, Settings { theme: "dark".into(), font_size: 16, page_size: 200, check_updates: false, ..Settings::default() });
        assert!(settings.font.is_empty() && settings.keys.is_empty());
    }

    #[test]
    fn snippets() {
        let folder = std::env::temp_dir().join(format!("ferrit-snippets-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let store = Store::open(&folder.join("a.db")).unwrap();
        let first = store.snippets().unwrap();
        assert_eq!(first.len(), FIRST_SNIPPETS.len());
        let new = |id, name: &str, text: &str| Snippet { id, name: name.into(), text: text.into() };
        store.save_snippet(&new(0, "mine", "select ${1}")).unwrap();
        assert!(store.save_snippet(&new(0, "MINE", "x")).unwrap_err().to_string().contains("another snippet"));
        assert!(store.save_snippet(&new(0, "two words", "x")).is_err() && store.save_snippet(&new(0, "a", " ")).is_err());
        store.save_snippet(&new(first[0].id, "changed", "y")).unwrap();
        for snippet in &first[1..] {
            store.delete_snippet(snippet.id).unwrap();
        }
        drop(store);
        let store = Store::open(&folder.join("a.db")).unwrap();
        assert_eq!(store.snippets().unwrap().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["changed", "mine"]);
        drop(store);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
