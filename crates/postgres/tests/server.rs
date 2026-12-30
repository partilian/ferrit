//! Needs a server that may be written to:
//! `FERRIT_TEST_PG=host:port:user:password cargo test -p ferrit-postgres`

use ferrit_driver::{Collect, Column, Driver, Flow, ObjectKind, Row, Session, Sink, Ssl, Target};
use ferrit_postgres::Postgres;
use std::time::{Duration, Instant};

fn connect(autocommit: bool, schema: &str) -> Option<Box<dyn Session>> {
    let Ok(server) = std::env::var("FERRIT_TEST_PG") else {
        eprintln!("skipped: FERRIT_TEST_PG is not set");
        return None;
    };
    let parts: Vec<&str> = server.splitn(4, ':').collect();
    let target = Target {
        kind: ferrit_driver::Kind::Postgres,
        host: parts[0].into(),
        port: parts[1].parse().unwrap(),
        user: parts[2].into(),
        autocommit,
        ..Target::default()
    };
    let mut session = Postgres.connect(&target, parts[3]).unwrap();
    if !schema.is_empty() {
        run(&mut *session, &format!("drop schema if exists {schema} cascade")).unwrap();
        run(&mut *session, &format!("create schema {schema}")).unwrap();
        session.commit().unwrap();
        session.use_schema(schema).unwrap();
        session.commit().unwrap();
    }
    Some(session)
}

fn run(session: &mut dyn Session, sql: &str) -> anyhow::Result<(Option<u64>, Collect)> {
    let mut sink = Collect::default();
    let done = session.run(sql, &mut sink)?;
    Ok((done.affected, sink))
}

/// Takes `pages` pages of ten rows.
struct Pages {
    pages: usize,
    rows: usize,
}

impl Sink for Pages {
    fn columns(&mut self, _: Vec<Column>) {}
    fn page_size(&self) -> usize {
        10
    }
    fn page(&mut self, rows: Vec<Row>) -> Flow {
        self.rows += rows.len();
        self.pages -= 1;
        if self.pages == 0 { Flow::Stop } else { Flow::Continue }
    }
}

#[test]
fn values_of_many_types() {
    let Some(mut s) = connect(true, "") else { return };
    let sql = "select 1, 12.50::numeric, null::text, 'é'::text, array[1,2], '{\"a\": 1}'::jsonb, true, date '2026-12-30', 'x'::bytea";
    let (_, sink) = run(&mut *s, sql).unwrap();
    let row: Vec<_> = sink.rows[0].iter().map(|v| v.as_deref()).collect();
    let expected = [Some("1"), Some("12.50"), None, Some("é"), Some("{1,2}"), Some("{\"a\": 1}"), Some("t"), Some("2026-12-30"), Some("\\x78")];
    assert_eq!(row, expected);
    assert!(sink.columns[0].numeric && sink.columns[1].numeric && !sink.columns[3].numeric);
    assert_eq!(run(&mut *s, "show server_version").unwrap().1.rows.len(), 1);
    assert_eq!(run(&mut *s, "select 1 where false").unwrap().1.columns.len(), 1);
}

#[test]
fn pages_of_a_large_result() {
    let Some(mut s) = connect(true, "") else { return };
    let started = Instant::now();
    let mut sink = Pages { pages: 3, rows: 0 };
    s.run("select generate_series(1, 1000000000)", &mut sink).unwrap();
    assert_eq!(sink.rows, 30);
    let mut sink = Pages { pages: 3, rows: 0 };
    s.run("select relname from pg_class", &mut sink).unwrap();
    assert_eq!(sink.rows, 30);
    assert!(!s.in_transaction());
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn autocommit() {
    let Some(mut s) = connect(true, "ferrit_auto") else { return };
    run(&mut *s, "create table t (id int primary key, name varchar(20) not null)").unwrap();
    assert_eq!(run(&mut *s, "insert into t values (1, 'a'), (2, 'b')").unwrap().0, Some(2));
    let (affected, sink) = run(&mut *s, "update t set name = 'c' returning id").unwrap();
    assert_eq!((affected, sink.rows.len()), (Some(2), 2));
    assert!(!s.in_transaction());
    // A transaction the user opens is left to the user
    run(&mut *s, "begin").unwrap();
    run(&mut *s, "delete from t").unwrap();
    run(&mut *s, "select * from t").unwrap();
    assert!(s.in_transaction());
    s.rollback().unwrap();
    assert_eq!(run(&mut *s, "select * from t").unwrap().1.rows.len(), 2);
    run(&mut *s, "with d as (delete from t returning id) select * from d").unwrap();
    assert!(run(&mut *s, "select * from t").unwrap().1.rows.is_empty());
    run(&mut *s, "select 1 as a into copy_of").unwrap();
    assert_eq!(run(&mut *s, "table copy_of").unwrap().1.rows.len(), 1);
    run(&mut *s, "vacuum t").unwrap();
}

#[test]
fn manual_commit() {
    let Some(mut s) = connect(false, "ferrit_manual") else { return };
    run(&mut *s, "create table t (id int)").unwrap();
    assert!(s.in_transaction());
    s.commit().unwrap();
    // Reading alone leaves nothing open, a function that writes does
    run(&mut *s, "select * from t").unwrap();
    assert!(!s.in_transaction());
    run(&mut *s, "create function f() returns int language sql as $$ insert into t values (7) returning id $$").unwrap();
    s.commit().unwrap();
    run(&mut *s, "select f()").unwrap();
    assert!(s.in_transaction());
    s.commit().unwrap();
    assert_eq!(run(&mut *s, "select * from t").unwrap().1.rows.len(), 1);

    // After an error a commit must not look like a success
    run(&mut *s, "insert into t values (8)").unwrap();
    assert!(run(&mut *s, "select nonsense").is_err());
    assert!(s.in_transaction());
    assert!(s.commit().is_err());
    assert!(run(&mut *s, "commit").is_err());
    s.rollback().unwrap();
    assert_eq!(run(&mut *s, "select * from t").unwrap().1.rows.len(), 1);
    // An error in the first statement leaves nothing open
    assert!(run(&mut *s, "select nonsense").is_err());
    assert!(!s.in_transaction());
}

#[test]
fn metadata() {
    let Some(mut s) = connect(true, "ferrit_meta") else { return };
    run(&mut *s, "create table \"Odd name\" (id serial primary key, amount numeric(10,2) not null, note text)").unwrap();
    run(&mut *s, "create view v as select 1 as x").unwrap();
    run(&mut *s, "create procedure p(a int) language sql as 'select 1'").unwrap();
    let (schemas, current) = s.schemas().unwrap();
    assert!(schemas.contains(&"ferrit_meta".into()) && current.as_deref() == Some("ferrit_meta"));
    let objects = s.objects("ferrit_meta").unwrap();
    let kind = |name: &str| objects.iter().find(|o| o.name == name).map(|o| o.kind);
    assert_eq!(kind("Odd name"), Some(ObjectKind::Table));
    assert_eq!(kind("v"), Some(ObjectKind::View));
    assert_eq!(kind("Odd name_id_seq"), Some(ObjectKind::Sequence));
    assert_eq!(kind("Odd name_pkey"), Some(ObjectKind::Index));
    assert_eq!(kind("p(IN a integer)"), Some(ObjectKind::Procedure));
    let columns = s.table_columns("ferrit_meta", "Odd name").unwrap();
    assert!(columns[0].primary_key && !columns[1].nullable && columns[2].nullable);
    assert_eq!(columns[1].type_name, "numeric(10,2)");
}

#[test]
fn cancel_and_errors() {
    let Some(mut s) = connect(true, "") else { return };
    let cancel = s.canceller();
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            cancel().unwrap();
        });
        let error = run(&mut *s, "select pg_sleep(30)").err().unwrap().to_string();
        assert!(error.contains("57014"), "{error}");
    });
    assert!(started.elapsed() < Duration::from_secs(10));
    let error = run(&mut *s, "select 1,\n  nonsense").err().unwrap().to_string();
    assert!(error.contains("42703") && error.contains("Line 2"), "{error}");
    assert_eq!(run(&mut *s, "select 1").unwrap().1.rows.len(), 1);
    assert!(run(&mut *s, "copy pg_class to stdout").is_err());
}

#[test]
fn a_server_without_encryption() {
    let Some(_) = connect(true, "") else { return };
    let server = std::env::var("FERRIT_TEST_PG").unwrap();
    let parts: Vec<&str> = server.splitn(4, ':').collect();
    let target = Target {
        kind: ferrit_driver::Kind::Postgres,
        host: parts[0].into(),
        port: parts[1].parse().unwrap(),
        user: parts[2].into(),
        ssl: Ssl::Require,
        ..Target::default()
    };
    assert!(Postgres.connect(&target, parts[3]).is_err());
    let wrong = Target { ssl: Ssl::Prefer, ..target };
    let error = Postgres.connect(&wrong, "wrong").err().unwrap().to_string();
    assert!(error.contains("28P01"), "{error}");
}

#[test]
fn read_only_and_catalog() {
    let Some(mut s) = connect(true, "ferrit_read") else { return };
    run(&mut *s, "create table t (id int, name varchar(20))").unwrap();
    run(&mut *s, "create function f() returns int language sql as $$ insert into t values (7) returning id $$").unwrap();
    let tables = s.catalog("ferrit_read").unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].columns[1], ("name".to_string(), "character varying(20)".to_string()));

    let server = std::env::var("FERRIT_TEST_PG").unwrap();
    let parts: Vec<&str> = server.splitn(4, ':').collect();
    let target = Target {
        kind: ferrit_driver::Kind::Postgres,
        host: parts[0].into(),
        port: parts[1].parse().unwrap(),
        user: parts[2].into(),
        autocommit: false,
        read_only: true,
        ..Target::default()
    };
    let mut reader = Postgres.connect(&target, parts[3]).unwrap();
    reader.use_schema("ferrit_read").unwrap();
    assert!(run(&mut *reader, "select * from t").is_ok());
    assert!(run(&mut *reader, "show search_path").is_ok());
    // Neither a function nor a trick with a setting can write
    for sql in ["select f()", "with x as (insert into t values (1) returning id) select * from x", "explain analyze delete from t"] {
        let error = run(&mut *reader, sql).err().expect(sql).to_string();
        assert!(error.contains("25006"), "{sql}: {error}");
    }
    let _ = run(&mut *reader, "select set_config('default_transaction_read_only', 'off', false), set_config('transaction_read_only', 'off', false)");
    assert!(run(&mut *reader, "select f()").is_err());
    assert!(!reader.in_transaction());
    assert!(run(&mut *s, "select * from t").unwrap().1.rows.is_empty());
}

/// Runs the statements of a script, as the editor does.
fn script(s: &mut dyn Session, text: &str) {
    for statement in ferrit_driver::script::split(text, ferrit_driver::Kind::Postgres) {
        run(s, &statement.sql).unwrap_or_else(|e| panic!("{e}\n{}", statement.sql));
    }
}

/// The definitions must create the same objects again.
#[test]
fn definitions() {
    let Some(mut s) = connect(true, "ferrit_ddl") else { return };
    let setup = r#"
        create table "Main table" (
            id bigint generated by default as identity primary key,
            code varchar(10) collate "C" not null default 'it''s',
            amount numeric(10,2) check (amount > 0),
            twice numeric generated always as (amount * 2) stored,
            tags text[] default '{}',
            constraint "odd name" unique (code, amount)
        ) with (fillfactor=70);
        create index on "Main table" (lower(code)) where amount > 5;
        create table child (id serial, main_id bigint references "Main table" (id) on delete cascade, note text);
        create unlogged table quick (a int);
        create table parts (day date not null, n int, primary key (day, n)) partition by range (day);
        create table parts_2026 partition of parts for values from ('2026-01-01') to ('2027-01-01');
        create index parts_n on parts (n);
        create table heir (extra int) inherits (child);
        comment on table child is 'It''s a child';
        comment on column child.note is 'Note; with a semicolon';
        create view v as select id, note from child where note <> ';';
        create materialized view mv as select count(*) as n from child;
        create function f(a int, b text default 'x') returns int language plpgsql as $$ begin return a; end; $$;
        create procedure p() language sql begin atomic select 1; select 2; end;
        create function touch() returns trigger language plpgsql as $$ begin return new; end; $$;
        create trigger child_touch before update on child for each row execute function touch();
        create sequence seq as int increment by 5 minvalue 5 maxvalue 500 start with 10 cache 3 cycle;
    "#;
    script(&mut *s, setup);
    let all = |s: &mut dyn Session| {
        let objects = s.objects("ferrit_ddl").unwrap();
        objects.into_iter().map(|o| (s.ddl("ferrit_ddl", &o.name, o.kind).unwrap_or_else(|e| panic!("{}: {e}", o.name)), o)).collect::<Vec<_>>()
    };
    let before = all(&mut *s);
    let of = |name: &str| before.iter().find(|(_, o)| o.name == name).unwrap_or_else(|| panic!("{name}")).0.clone();
    run(&mut *s, "drop schema ferrit_ddl cascade").unwrap();
    run(&mut *s, "create schema ferrit_ddl").unwrap();
    for name in ["Main table", "seq", "touch()", "child_id_seq", "child", "parts", "parts_2026", "heir", "quick", "v", "mv", "f(a integer, b text)", "p()"] {
        // The sequence belongs to a table that does not exist yet
        let text = of(name).replace("ALTER SEQUENCE", if name == "child_id_seq" { "-- ALTER SEQUENCE" } else { "ALTER SEQUENCE" });
        script(&mut *s, &text);
    }
    run(&mut *s, "alter sequence child_id_seq owned by child.id").unwrap();
    let after = all(&mut *s);
    assert_eq!(before.len(), after.len());
    for ((old, object), (new, _)) in before.iter().zip(&after) {
        assert_eq!(old, new, "{}", object.name);
    }
    assert!(s.ddl("ferrit_ddl", "gone", ObjectKind::Table).is_err());
}

#[test]
fn plans() {
    let Some(mut s) = connect(true, "ferrit_plan") else { return };
    script(&mut *s, "create table t (id int primary key, n int); insert into t select i, i % 10 from generate_series(1, 5000) i; analyze t");
    let query = "select n, count(*) from t join (values (1), (2)) v(x) on v.x = t.id group by n";
    let plan = s.plan(query, false).unwrap();
    fn find<'a>(nodes: &'a [ferrit_driver::plan::Node], text: &str) -> Option<&'a ferrit_driver::plan::Node> {
        nodes.iter().find_map(|n| if n.title.contains(text) { Some(n) } else { find(&n.children, text) })
    }
    let index = find(&plan.nodes, "on t").expect(&plan.text);
    assert!(!plan.measured && index.rows.is_some() && index.cost.is_some() && index.ms.is_none(), "{index:?}");
    let plan = s.plan(query, true).unwrap();
    let index = find(&plan.nodes, "on t").expect(&plan.text);
    assert!(plan.measured && index.ms.is_some() && index.actual_rows == Some(2.0), "{index:?}");
    assert!(plan.notes.iter().any(|(name, _)| name == "Execution Time"));

    // Measured changes are undone, also in the user's transaction
    let count = |s: &mut dyn Session| run(s, "select count(*) from t").unwrap().1.rows[0][0].clone().unwrap();
    s.plan("delete from t", true).unwrap();
    assert!(!s.in_transaction());
    assert_eq!(count(&mut *s), "5000");
    run(&mut *s, "begin").unwrap();
    run(&mut *s, "delete from t where id = 1").unwrap();
    s.plan("delete from t", true).unwrap();
    // and a mistake does not break it
    let error = s.plan("select 1,\n nonsense", false).unwrap_err().to_string();
    assert!(error.contains("42703") && error.contains("Line 2 of the statement, character 12"), "{error}");
    assert!(s.in_transaction());
    s.commit().unwrap();
    assert_eq!(count(&mut *s), "4999");
    assert!(s.plan("select 1; delete from t", false).is_err());
    assert_eq!(count(&mut *s), "4999");
}

#[test]
fn sessions_that_wait_for_each_other() {
    let Some(mut s) = connect(true, "ferrit_locks") else { return };
    run(&mut *s, "create table t (id int primary key, n int)").unwrap();
    run(&mut *s, "insert into t values (1, 1)").unwrap();
    let id = |s: &mut dyn Session| run(s, "select pg_backend_pid()").unwrap().1.rows[0][0].clone().unwrap();
    let mut holder = connect(false, "").unwrap();
    let first = id(&mut *holder);
    run(&mut *holder, "update ferrit_locks.t set n = 2").unwrap();
    let mut waiter = connect(true, "").unwrap();
    let second = id(&mut *waiter);
    let blocked = std::thread::spawn(move || {
        let stopped = run(&mut *waiter, "update ferrit_locks.t set n = 3 where id = 1").err().unwrap().to_string();
        // Only the statement has ended
        run(&mut *waiter, "select 1").unwrap();
        (waiter, stopped)
    });
    let peer = |s: &mut dyn Session, id: &str| s.activity().unwrap().sessions.into_iter().find(|p| p.id == id);
    let started = Instant::now();
    let waiting = loop {
        if let Some(waiting) = peer(&mut *s, &second).filter(|p| !p.blocked_by.is_empty()) {
            break waiting;
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(waiting.blocked_by, [first.clone()]);
    assert!(waiting.active && waiting.program == "Ferrit" && waiting.waits.as_deref().is_some_and(|w| w.starts_with("Lock")), "{waiting:?}");
    assert!(waiting.sql.as_deref().is_some_and(|sql| sql.contains("set n = 3")) && waiting.locks.iter().any(|l| !l.granted), "{waiting:?}");
    let holding = peer(&mut *s, &first).unwrap();
    assert!(!holding.active && holding.transaction_seconds.is_some(), "{holding:?}");
    assert!(holding.locks.iter().any(|l| l.granted && l.object == "ferrit_locks.t"), "{holding:?}");

    s.stop_session(&waiting.key, false).unwrap();
    let (_waiter, stopped) = blocked.join().unwrap();
    assert!(stopped.contains("57014"), "{stopped}");
    // The same number with another start is another session
    assert!(s.stop_session(&format!("{first}/1"), true).is_err());
    assert!(run(&mut *holder, "select 1").is_ok());
    s.stop_session(&holding.key, true).unwrap();
    let started = Instant::now();
    while peer(&mut *s, &first).is_some() {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(run(&mut *holder, "select 1").is_err());
    assert_eq!(run(&mut *s, "select n from t").unwrap().1.rows[0][0].as_deref(), Some("1"));
}

/// The server says which table a column comes from, whatever the query calls it.
#[test]
fn tables_behind_a_result() {
    let Some(mut s) = connect(true, "ferrit_edit") else { return };
    script(&mut *s, r#"create table "Odd one" (a int, b int, note text, twice int generated always as (a * 2) stored, primary key (a, b));
        create table plain (x int); create table other (id int primary key); create view v as select * from "Odd one";"#);
    let mut target = |sql: &str| {
        let columns = run(&mut *s, sql).unwrap().1.columns;
        s.edit_target(&columns.into_iter().map(|c| c.origin).collect::<Vec<_>>())
    };
    let found = target(r#"select t.note as text, t.a + 1 as next, b, a, twice from "Odd one" t where a > 0"#).unwrap();
    assert_eq!((found.schema.as_str(), found.table.as_str()), ("ferrit_edit", "Odd one"));
    let names: Vec<_> = found.columns.iter().map(|c| c.as_ref().map(|c| c.name.as_str())).collect();
    assert_eq!(names, [Some("note"), None, Some("b"), Some("a"), Some("twice")]);
    let column = |i: usize| found.columns[i].as_ref().unwrap();
    assert!(column(2).primary_key && column(3).primary_key && !column(0).primary_key && column(4).computed && !column(3).computed);
    for (sql, reason) in [
        (r#"select a, note from "Odd one""#, "primary key b is not"),
        ("select * from plain", "no primary key"),
        ("select * from v", "no primary key"),
        (r#"select * from "Odd one", other"#, "more than one table"),
        ("select 1 as a, 2 as b", "computed"),
    ] {
        let error = target(sql).unwrap_err().to_string();
        assert!(error.contains(reason), "{sql}: {error}");
    }
}
