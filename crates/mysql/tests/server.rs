//! Needs a MySQL or MariaDB server that may be written to, and a user with all rights:
//! `FERRIT_TEST_MYSQL=host:port:user:password cargo test -p ferrit-mysql`

use ferrit_driver::{Collect, Column, Driver, Flow, Kind, ObjectKind, Row, Session, Sink, Ssl, Target, plan::Node};
use ferrit_mysql::Mysql;
use std::time::{Duration, Instant};

fn server() -> Option<(Target, String)> {
    let Ok(server) = std::env::var("FERRIT_TEST_MYSQL") else {
        eprintln!("skipped: FERRIT_TEST_MYSQL is not set");
        return None;
    };
    let parts: Vec<&str> = server.splitn(4, ':').collect();
    let target = Target {
        kind: Kind::Mysql,
        host: parts[0].into(),
        port: parts[1].parse().unwrap(),
        user: parts[2].into(),
        ..Target::default()
    };
    Some((target, parts[3].into()))
}

/// A session in a new schema of its own.
fn connect(schema: &str) -> Option<Box<dyn Session>> {
    let (target, password) = server()?;
    let mut s = Mysql.connect(&target, &password).unwrap();
    script(&mut *s, &format!("drop database if exists {schema}; create database {schema}; use {schema}"));
    Some(s)
}

fn another(schema: &str, autocommit: bool, read_only: bool) -> Box<dyn Session> {
    let (target, password) = server().unwrap();
    let target = Target { autocommit, read_only, database: schema.into(), ..target };
    Mysql.connect(&target, &password).unwrap()
}

fn run(s: &mut dyn Session, sql: &str) -> anyhow::Result<(Option<u64>, Collect)> {
    let mut sink = Collect::default();
    let done = s.run(sql, &mut sink)?;
    Ok((done.affected, sink))
}

fn script(s: &mut dyn Session, text: &str) {
    for statement in ferrit_driver::script::split(text, Kind::Mysql) {
        run(s, &statement.sql).unwrap_or_else(|e| panic!("{e:#}\n{}", statement.sql));
    }
}

fn one(s: &mut dyn Session, sql: &str) -> String {
    run(s, sql).unwrap_or_else(|e| panic!("{e:#}\n{sql}")).1.rows[0][0].clone().unwrap_or("NULL".into())
}

#[test]
fn encryption_and_passwords() {
    let Some((target, password)) = server() else { return };
    for ssl in [Ssl::Prefer, Ssl::Require, Ssl::Disable] {
        let mut s = Mysql.connect(&Target { ssl, ..target.clone() }, &password).unwrap_or_else(|e| panic!("{ssl:?}: {e:#}"));
        let cipher = run(&mut *s, "show session status like 'Ssl_cipher'").unwrap().1.rows[0][1].clone().unwrap_or_default();
        assert_eq!(cipher.is_empty(), ssl == Ssl::Disable, "{ssl:?}: {cipher}");
    }
    // The certificate of a test server is its own
    assert!(Mysql.connect(&Target { ssl: Ssl::VerifyFull, ..target.clone() }, &password).is_err());
    let error = Mysql.connect(&target, "wrong").err().unwrap().to_string();
    assert!(error.contains("1045"), "{error}");
}

#[test]
fn values_of_many_types() {
    let Some(mut s) = connect("ferrit_types") else { return };
    script(&mut *s, "create table t (a int unsigned, b bigint, c decimal(20,4), d double, e float, f varchar(20), g text, h blob, i binary(2),
        j date, k datetime(3), l time, m year, n json, o enum('x','y'), p set('u','v'), q bit(3), r bool, s char(4) character set latin1, u geometry);
        insert into t values (4294967295, -9223372036854775808, 1234567890123456.7890, 0.1, 0.1, 'é😀', 'a\\\\b', x'00ff', 'ab', '2026-12-30', '2026-12-30 10:11:12.345',
        '-12:30:00', 2026, '{\"a\": 1}', 'y', 'u,v', b'101', true, 'ü', point(1, 2)), (null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null)");
    let (_, sink) = run(&mut *s, "select * from t").unwrap();
    let row: Vec<_> = sink.rows[0].iter().map(|v| v.as_deref().unwrap_or("NULL")).collect();
    assert_eq!(row[..19], ["4294967295", "-9223372036854775808", "1234567890123456.7890", "0.1", "0.1", "é😀", "a\\b", "0x00FF", "0x6162", "2026-12-30",
        "2026-12-30 10:11:12.345", "-12:30:00", "2026", "{\"a\": 1}", "y", "u,v", "0x05", "1", "ü"]);
    assert!(sink.rows[1].iter().all(Option::is_none));
    let numeric: String = sink.columns.iter().map(|c| if c.numeric { 'n' } else { '-' }).collect();
    assert_eq!(numeric, "nnnnn-------n----n--");
    let types: Vec<_> = sink.columns.iter().map(|c| c.type_name.as_str()).collect();
    println!("{types:?}");
    assert_eq!((types[5], types[6], types[7], types[8]), ("varchar", "text", "blob", "binary"));
    let error = run(&mut *s, "select nonsense").err().unwrap().to_string();
    assert!(error.contains("1054"), "{error}");
}

struct Pages(usize, usize);

impl Sink for Pages {
    fn columns(&mut self, _: Vec<Column>) {}
    fn page_size(&self) -> usize {
        10
    }
    fn page(&mut self, rows: Vec<Row>) -> Flow {
        self.0 += 1;
        self.1 += rows.len();
        if self.0 == 3 { Flow::Stop } else { Flow::Continue }
    }
}

#[test]
fn a_large_result_ends_when_nobody_reads_on() {
    let Some(mut s) = connect("ferrit_large") else { return };
    script(&mut *s, "create table d (n int); insert into d values (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)");
    let started = Instant::now();
    let mut sink = Pages(0, 0);
    s.run("select a.n, repeat('x', 200) from d a, d b, d c, d d, d e, d f, d g, d h", &mut sink).unwrap();
    assert_eq!(sink.1, 30);
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    // The next statement is not the one that gets cancelled
    for _ in 0..5 {
        s.run("select a.n from d a, d b, d c, d d, d e, d f", &mut Pages(0, 0)).unwrap();
        assert_eq!(one(&mut *s, "select sum(n) from d"), "45");
    }
}

#[test]
fn cancel() {
    let Some(mut s) = connect("ferrit_cancel") else { return };
    let cancel = s.canceller();
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            cancel().unwrap();
        });
        // MySQL ends SLEEP early and without an error, so use something that works
        let sql = "with recursive n (i) as (select 1 union all select i + 1 from n where i < 900) select count(*) from n a, n b, n c, n d";
        let error = run(&mut *s, sql).err().unwrap().to_string();
        assert!(error.contains("1317"), "{error}");
    });
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(one(&mut *s, "select 1"), "1");
}

#[test]
fn transactions() {
    let Some(mut s) = connect("ferrit_trans") else { return };
    script(&mut *s, "create table t (a int primary key); insert into t values (1)");
    // One the user opens is left to the user
    run(&mut *s, "begin").unwrap();
    assert!(s.in_transaction());
    assert_eq!(run(&mut *s, "insert into t values (2)").unwrap().0, Some(1));
    run(&mut *s, "select * from t").unwrap();
    assert!(s.in_transaction());
    s.rollback().unwrap();
    assert!(!s.in_transaction());
    assert_eq!(one(&mut *s, "select count(*) from t"), "1");
    run(&mut *s, "insert into t values (3)").unwrap();
    assert!(!s.in_transaction());

    let mut manual = another("ferrit_trans", false, false);
    run(&mut *manual, "select * from t").unwrap();
    assert!(!manual.in_transaction());
    // An error in the first statement leaves nothing open, a later one keeps what was done
    assert!(run(&mut *manual, "insert into t values (1)").is_err());
    assert!(!manual.in_transaction());
    run(&mut *manual, "insert into t values (4)").unwrap();
    assert!(run(&mut *manual, "insert into t values (1)").is_err());
    assert!(manual.in_transaction());
    assert_eq!(one(&mut *s, "select count(*) from t"), "2");
    manual.commit().unwrap();
    assert_eq!(one(&mut *s, "select count(*) from t"), "3");
    // A new table commits
    run(&mut *manual, "insert into t values (5)").unwrap();
    run(&mut *manual, "create table u (a int)").unwrap();
    assert!(!manual.in_transaction());
    assert_eq!(one(&mut *s, "select count(*) from t"), "4");
    run(&mut *manual, "select * from t for update").unwrap();
    assert!(manual.in_transaction());
    run(&mut *manual, "commit").unwrap();
    assert!(!manual.in_transaction());
}

#[test]
fn read_only() {
    let Some(mut s) = connect("ferrit_read") else { return };
    script(&mut *s, "create table t (a int); create function f() returns int deterministic modifies sql data begin insert into t values (1); return 1; end");
    let mut reader = another("ferrit_read", false, true);
    run(&mut *reader, "select * from t").unwrap();
    for sql in ["insert into t values (1)", "select f()", "drop table t", "create table u (a int)"] {
        let error = run(&mut *reader, sql).err().expect(sql).to_string();
        assert!(error.contains("1792"), "{sql}: {error}");
    }
    assert!(!reader.in_transaction());
    assert_eq!(one(&mut *s, "select count(*) from t"), "0");
}

#[test]
fn definitions() {
    let Some(mut s) = connect("ferrit_ddl") else { return };
    let setup = "create table parent (id int auto_increment primary key, name varchar(20) not null default 'it''s', key by_name (name)) comment 'a `quoted` one';
        create table `Odd name` (a int, `b c` int, parent int, s int generated always as (a + 1) stored, primary key (a, `b c`), foreign key (parent) references parent (id));
        create view v as select id, name from parent where name <> ';';
        create procedure p(in a int, out b varchar(10), inout c decimal(5,2))
        begin
          declare i int default 0;
          while i < a do set i = i + 1; end while;
          if a > 1 then select 'x;y'; else set b = case a when 1 then 'one' else 'none' end; end if;
        end;
        create function f(a int) returns varchar(5) deterministic return 'x';
        create trigger g before insert on parent for each row begin set new.name = upper(new.name); end;";
    script(&mut *s, setup);
    let all = |s: &mut dyn Session| {
        let objects = s.objects("ferrit_ddl").unwrap();
        objects.into_iter().map(|o| (s.ddl("ferrit_ddl", &o.name, o.kind).unwrap_or_else(|e| panic!("{}: {e:#}", o.name)), o)).collect::<Vec<_>>()
    };
    let before = all(&mut *s);
    let names: Vec<_> = before.iter().map(|(_, o)| (o.name.as_str(), o.kind)).collect();
    for expected in [("Odd name", ObjectKind::Table), ("v", ObjectKind::View), ("p", ObjectKind::Procedure), ("f", ObjectKind::Function), ("parent.by_name", ObjectKind::Index)] {
        assert!(names.contains(&expected), "{expected:?} {names:?}");
    }
    script(&mut *s, "drop database ferrit_ddl; create database ferrit_ddl");
    // Not the current schema: the definitions name theirs
    for name in ["parent", "Odd name", "v", "p", "f"] {
        let text = &before.iter().find(|(_, o)| o.name == name).unwrap().0;
        assert!(text.contains("`ferrit_ddl`.`"), "{text}");
        script(&mut *s, text);
    }
    let after = all(&mut *s);
    assert_eq!(before, after);

    let columns = s.table_columns("ferrit_ddl", "Odd name").unwrap();
    let flags: Vec<_> = columns.iter().map(|c| (c.name.as_str(), c.primary_key, c.computed)).collect();
    assert_eq!(flags, [("a", true, false), ("b c", true, false), ("parent", false, false), ("s", false, true)]);
    let routine = s.routines("ferrit_ddl", "p", ObjectKind::Procedure).unwrap().remove(0);
    let parameters: Vec<_> = routine.parameters.iter().map(|p| (p.name.as_str(), p.direction.as_str(), p.type_name.as_str())).collect();
    assert_eq!(parameters, [("a", "in", parameters[0].2), ("b", "out", "varchar(10)"), ("c", "in out", "decimal(5,2)")]);
    let routine = s.routines("ferrit_ddl", "f", ObjectKind::Function).unwrap().remove(0);
    assert_eq!((routine.parameters.len(), routine.returns.as_deref()), (1, Some("varchar(5)")));
    let catalog = s.catalog("ferrit_ddl").unwrap();
    assert!(catalog.iter().any(|t| t.name == "Odd name" && t.columns.len() == 4));
    let (schemas, _) = s.schemas().unwrap();
    assert!(schemas.contains(&"ferrit_ddl".into()));
}

fn find<'a>(nodes: &'a [Node], text: &str) -> Option<&'a Node> {
    nodes.iter().find_map(|n| if n.title.contains(text) { Some(n) } else { find(&n.children, text) })
}

#[test]
fn plans() {
    let Some(mut s) = connect("ferrit_plan") else { return };
    script(&mut *s, "create table a (id int primary key, n int, key (n)); create table b (id int primary key, a int);
        insert into a with recursive x (i) as (select 1 union all select i + 1 from x where i < 900) select i, i % 10 from x;
        insert into b select id, id from a; analyze table a, b; create function f() returns int deterministic modifies sql data begin insert into b values (5000, 1); return 1; end");
    let query = "select b.id, count(*) from b join a on a.id = b.a where a.n = 3 group by b.id order by 2";
    for measure in [false, true] {
        let plan = s.plan(query, measure).unwrap();
        println!("{}\n{:#?}", plan.text, plan.nodes);
        let step = find(&plan.nodes, " on b").or_else(|| find(&plan.nodes, " on a")).unwrap_or_else(|| panic!("{}", plan.text));
        assert!(step.rows.is_some() && plan.measured == measure, "{step:?}");
        assert_eq!(step.actual_rows.is_some() && step.ms.is_some(), measure, "{step:?}");
    }
    for change in ["update a set n = 1 where id < 5", "delete from b where a = 3", "insert into b select id + 10000, 1 from a"] {
        assert!(!s.plan(change, false).unwrap().nodes.is_empty(), "{change}");
        assert!(s.plan(change, true).is_err());
    }
    assert_eq!(one(&mut *s, "select count(*) from b"), "900");
    // What a function writes while its query is measured is undone
    s.plan("select f() from a where id = 1", true).unwrap();
    assert!(!s.in_transaction());
    assert_eq!(one(&mut *s, "select count(*) from b"), "900");
    assert!(s.plan("select nonsense", false).unwrap_err().to_string().contains("1054"));
}

#[test]
fn sessions_that_wait_for_each_other() {
    let Some(mut s) = connect("ferrit_locks") else { return };
    script(&mut *s, "create table t (id int primary key, n int); insert into t values (1, 1)");
    let mut holder = another("ferrit_locks", false, false);
    let first = one(&mut *holder, "select connection_id()");
    run(&mut *holder, "update t set n = 2").unwrap();
    let mut waiter = another("ferrit_locks", true, false);
    let second = one(&mut *waiter, "select connection_id()");
    let blocked = std::thread::spawn(move || {
        let stopped = run(&mut *waiter, "update t set n = 3 where id = 1").err().unwrap().to_string();
        run(&mut *waiter, "select 1").unwrap();
        stopped
    });
    let started = Instant::now();
    let (waiting, holding) = loop {
        let activity = s.activity().unwrap();
        assert!(activity.note.is_none(), "{:?}", activity.note);
        let peer = |id: &str| activity.sessions.iter().find(|p| p.id == id).cloned();
        if let Some(waiting) = peer(&second).filter(|p| !p.blocked_by.is_empty()) {
            break (waiting, peer(&first).unwrap());
        }
        assert!(started.elapsed() < Duration::from_secs(15), "{activity:#?}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(waiting.blocked_by, [first.clone()]);
    assert!(waiting.active && waiting.sql.as_deref().is_some_and(|sql| sql.contains("set n = 3")), "{waiting:?}");
    assert!(waiting.locks.iter().any(|l| !l.granted && l.object.contains('t')), "{waiting:?}");
    assert!(!holding.active && holding.transaction_seconds.is_some() && holding.locks.iter().any(|l| l.granted), "{holding:?}");
    s.stop_session(&waiting.key, false).unwrap();
    let stopped = blocked.join().unwrap();
    assert!(stopped.contains("1317"), "{stopped}");
    s.stop_session(&holding.key, true).unwrap();
    assert!(run(&mut *holder, "select 1").is_err());
    assert_eq!(one(&mut *s, "select n from t"), "1");
}

#[test]
fn tables_behind_a_result() {
    let Some(mut s) = connect("ferrit_edit") else { return };
    script(&mut *s, "create table `Odd one` (a int, b int, note text, twice int generated always as (a * 2) stored, primary key (a, b));
        create table plain (x int); create table other (id int primary key); create view v as select * from `Odd one`; insert into `Odd one` (a, b) values (1, 1)");
    let mut target = |sql: &str| {
        let columns = run(&mut *s, sql).unwrap().1.columns;
        s.edit_target(&columns.into_iter().map(|c| c.origin).collect::<Vec<_>>())
    };
    let found = target("select t.note as text, t.a + 1 as next, b, a, twice from `Odd one` t where a > 0").unwrap();
    assert_eq!((found.schema.as_str(), found.table.as_str()), ("ferrit_edit", "Odd one"));
    let names: Vec<_> = found.columns.iter().map(|c| c.as_ref().map(|c| c.name.as_str())).collect();
    assert_eq!(names, [Some("note"), None, Some("b"), Some("a"), Some("twice")]);
    assert!(found.columns[4].as_ref().unwrap().computed);
    for (sql, reason) in [
        ("select a, note from `Odd one`", "primary key b is not"),
        ("select * from plain", "no primary key"),
        ("select t.a, t.b, o.id from `Odd one` t left join other o on true", "more than one table"),
        ("select 1 as a, 2 as b", "computed"),
    ] {
        let error = target(sql).unwrap_err().to_string();
        assert!(error.contains(reason), "{sql}: {error}");
    }
    // Through a view one may see the table, but never without its whole key
    if let Ok(found) = target("select * from v") {
        assert_eq!(found.columns.iter().flatten().filter(|c| c.primary_key).count(), 2);
    }
}

#[test]
fn several_results_of_a_procedure() {
    let Some(mut s) = connect("ferrit_call") else { return };
    script(&mut *s, "create table t (a int); create procedure p() begin select 1 as x; select 2 as y; insert into t values (1), (2); end; create procedure q() insert into t values (3)");
    let mut sink = Collect::default();
    let done = s.run("call p()", &mut sink).unwrap();
    assert_eq!((sink.rows.len(), sink.columns[0].name.as_str(), done.output.len()), (1, "x", 1));
    run(&mut *s, "call q()").unwrap();
    assert_eq!(one(&mut *s, "select count(*) from t"), "3");
}
