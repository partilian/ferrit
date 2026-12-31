//! Changes of single rows that somebody has typed into the table.

use anyhow::{Context, Result, anyhow, ensure};
use ferrit_driver::{Collect, Done, Row, Session};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
pub struct RowChange {
    /// An UPDATE or DELETE that finds its row by the primary key, or an INSERT of one row.
    pub sql: String,
    /// A SELECT of the same row afterwards: triggers and types may change a value. An
    /// INSERT may return the row by itself. `:row_id` stands for the ROWID that Oracle has
    /// given to a new row.
    pub read: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct SavedRows {
    /// One for each change, `None` if the row cannot be found any more.
    pub rows: Vec<Option<Row>>,
    pub in_transaction: bool,
}

fn run_full(session: &mut dyn Session, sql: &str) -> Result<(Done, Vec<Row>)> {
    let mut sink = Collect::default();
    let done = session.run(sql, &mut sink)?;
    Ok((done, sink.rows))
}

fn run(session: &mut dyn Session, sql: &str) -> Result<(Option<u64>, Vec<Row>)> {
    run_full(session, sql).map(|(done, rows)| (done.affected, rows))
}

fn change(session: &mut dyn Session, changes: &[RowChange]) -> Result<Vec<Option<Row>>> {
    let mut rows = Vec::new();
    // What reads each row, if it was not returned
    let mut reads: Vec<Option<String>> = Vec::new();
    for change in changes {
        let (Done { affected, row_id, .. }, returned) = run_full(session, &change.sql).map_err(|error| anyhow!("nothing was saved: {error:#}\n\n{}", change.sql))?;
        ensure!(
            affected == Some(1),
            "nothing was saved: a statement changed {} rows instead of one. Somebody else may have changed or deleted the row, \
             run the query again.\n\n{}",
            affected.unwrap_or(0),
            change.sql
        );
        // The number that MySQL has given to a new row is known only until the next one
        let new = change.sql.trim_start().get(..6).is_some_and(|word| word.eq_ignore_ascii_case("insert"));
        let read = match (change.read.as_deref().and_then(|read| read.strip_suffix(":row_id")), row_id) {
            (Some(start), Some(id)) => Some(format!("{start}'{id}'")),
            (Some(_), None) => None,
            (None, _) => change.read.clone(),
        };
        rows.push(match &read {
            Some(read) if new => run(session, read)?.1.into_iter().next(),
            _ => returned.into_iter().next(),
        });
        reads.push(read);
    }
    // Old rows only now, because a trigger of one change may touch the row of another
    for (read, row) in reads.iter().zip(&mut rows) {
        if let (None, Some(read)) = (&row, read) {
            *row = run(session, read)?.1.into_iter().next();
        }
    }
    Ok(rows)
}

/// Everything or nothing. A transaction that was open before goes on in either case.
pub fn save(session: &mut dyn Session, changes: &[RowChange], autocommit: bool) -> Result<SavedRows> {
    let was_open = session.in_transaction();
    if was_open { run(session, "SAVEPOINT ferrit_rows").map(|_| ()) } else { session.begin() }?;
    let mut result = change(session, changes);
    if result.is_ok() {
        let end = if was_open {
            session.release("ferrit_rows")
        } else if autocommit {
            // Constraints that are checked only now may still refuse
            session.commit().context("nothing was saved")
        } else {
            Ok(())
        };
        if let Err(error) = end {
            result = Err(error);
        }
    }
    if result.is_err() {
        let undone = if was_open {
            run(session, "ROLLBACK TO SAVEPOINT ferrit_rows").map(|_| ())
        } else {
            session.rollback()
        };
        undone.context("the changes could not be undone, roll back")?;
    }
    Ok(SavedRows { rows: result?, in_transaction: session.in_transaction() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrit_driver::{Driver, Target};

    fn change(id: i32, set: &str) -> RowChange {
        RowChange { sql: format!("update t set {set} where id = {id}"), read: Some(format!("select id, n from t where id = {id}")) }
    }

    #[test]
    fn everything_or_nothing() {
        let file = std::env::temp_dir().join(format!("ferrit-rows-{}.db", std::process::id()));
        std::fs::write(&file, "").unwrap();
        let target = Target { database: file.display().to_string(), ..Target::default() };
        let mut s = ferrit_sqlite::Sqlite.connect(&target, "").unwrap();
        let s = &mut *s;
        for sql in [
            "create table t (id integer primary key, n int not null, note text)",
            "insert into t values (1, 1, 'a'), (2, 2, 'b')",
            "create trigger twice after update of note on t begin update t set n = n * 2 where id = new.id; end",
        ] {
            run(s, sql).unwrap();
        }
        let values = |s: &mut dyn Session| run(s, "select n from t order by id").unwrap().1.into_iter().map(|r| r[0].clone().unwrap()).collect::<Vec<_>>();

        let saved = save(s, &[change(1, "n = '7'"), change(2, "note = 'x'")], true).unwrap();
        // The row has the value of the trigger
        assert_eq!(saved.rows[1].as_ref().unwrap()[1].as_deref(), Some("4"));
        assert!(!saved.in_transaction);
        assert_eq!(values(s), ["7", "4"]);
        for wrong in [change(9, "n = 1"), change(2, "n = null"), RowChange { sql: "update t set n = 0".into(), read: None }] {
            let error = save(s, &[change(1, "n = 100"), wrong], true).unwrap_err();
            assert!(format!("{error:#}").contains("nothing was saved"), "{error:#}");
            assert!(!s.in_transaction());
            assert_eq!(values(s), ["7", "4"]);
        }
        // Without a commit of its own, and inside a transaction that was open before
        assert!(save(s, &[change(1, "n = 8")], false).unwrap().in_transaction);
        assert!(save(s, &[change(2, "n = 5"), change(9, "n = 1")], false).is_err());
        assert!(s.in_transaction());
        assert_eq!(values(s), ["8", "4"]);
        assert!(save(s, &[change(2, "n = 5")], true).unwrap().in_transaction);
        s.rollback().unwrap();
        assert_eq!(values(s), ["7", "4"]);

        // New and deleted rows, in one go with a change
        let sql = |sql: &str| RowChange { sql: sql.into(), read: None };
        let saved = save(s, &[sql("delete from t where id = 1"), change(2, "n = 5"), sql("INSERT INTO t (n) VALUES (9) RETURNING id, n")], true).unwrap();
        assert_eq!(saved.rows[2].as_ref().unwrap()[1].as_deref(), Some("9"));
        assert_eq!(values(s), ["5", "9"]);
        for wrong in ["insert into t (n) values (null)", "delete from t where id = 99", "delete from t"] {
            assert!(save(s, &[sql("insert into t (n) values (1)"), sql("delete from t where id = 2"), sql(wrong)], true).is_err(), "{wrong}");
            assert_eq!(values(s), ["5", "9"], "{wrong}");
        }
    }
}
