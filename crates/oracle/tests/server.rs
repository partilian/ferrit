//! Needs an Oracle database that may be written to. Everything the tests create is in the
//! schema of the user, begins with FERRIT_ and is dropped at the end:
//!
//! `FERRIT_TEST_ORACLE_CLIENT=<folder> FERRIT_TEST_ORACLE=<file> cargo test -p ferrit-oracle --test server`
//!
//! The file has five lines: host, port, service, user, password.

use ferrit_driver::{Collect, Column, Driver, Flow, Kind, ObjectKind, Row, Session, Sink, Target, plan::Node};
use ferrit_oracle::Oracle;
use std::time::{Duration, Instant};

fn server() -> Option<(Oracle, Target, String)> {
    let (Ok(client_folder), Ok(file)) = (std::env::var("FERRIT_TEST_ORACLE_CLIENT"), std::env::var("FERRIT_TEST_ORACLE")) else {
        eprintln!("skipped: FERRIT_TEST_ORACLE_CLIENT or FERRIT_TEST_ORACLE is not set");
        return None;
    };
    let text = std::fs::read_to_string(file).unwrap();
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(|line| line.trim().to_string());
    let mut next = || lines.next().expect("five lines: host, port, service, user, password");
    let (host, port, database, user, password) = (next(), next(), next(), next(), next());
    let target = Target { kind: Kind::Oracle, host, port: port.parse().unwrap(), database, user, ..Target::default() };
    Some((Oracle { client_folder }, target, password))
}

fn another(autocommit: bool, read_only: bool) -> Box<dyn Session> {
    let (driver, target, password) = server().unwrap();
    driver.connect(&Target { autocommit, read_only, ..target }, &password).unwrap_or_else(|e| panic!("{e:#}"))
}

/// A session that drops the objects of a test before and after it.
struct Clean(Box<dyn Session>, &'static [&'static str]);

impl Clean {
    fn drop_all(&mut self) {
        for object in self.1 {
            let end = if object.starts_with("table") { " cascade constraints purge" } else { "" };
            run(&mut *self.0, &format!("drop {object}{end}")).ok();
        }
    }
}

impl Drop for Clean {
    fn drop(&mut self) {
        self.0.rollback().ok();
        self.drop_all();
    }
}

fn connect(objects: &'static [&'static str]) -> Option<Clean> {
    server()?;
    let mut clean = Clean(another(true, false), objects);
    clean.drop_all();
    Some(clean)
}

fn run(s: &mut dyn Session, sql: &str) -> anyhow::Result<(Option<u64>, Collect)> {
    let mut sink = Collect::default();
    let done = s.run(sql, &mut sink)?;
    Ok((done.affected, sink))
}

fn script(s: &mut dyn Session, text: &str) {
    for statement in ferrit_driver::script::split(text, Kind::Oracle) {
        run(s, &statement.sql).unwrap_or_else(|e| panic!("{e:#}\n{}", statement.sql));
    }
}

fn one(s: &mut dyn Session, sql: &str) -> String {
    run(s, sql).unwrap_or_else(|e| panic!("{e:#}\n{sql}")).1.rows[0][0].clone().unwrap_or("NULL".into())
}

fn error(s: &mut dyn Session, sql: &str) -> String {
    format!("{:#}", run(s, sql).err().unwrap_or_else(|| panic!("no error: {sql}")))
}

#[test]
fn the_server() {
    let Some((driver, target, _)) = server() else { return };
    let mut s = another(true, false);
    println!("{}", s.server());
    assert!(s.server().starts_with("Oracle Database "));
    let (schemas, current) = s.schemas().unwrap();
    let current = current.unwrap();
    assert_eq!(current, target.user.to_uppercase());
    assert!(schemas.contains(&current) && schemas.contains(&"SYS".into()));
    s.use_schema("SYS").unwrap();
    assert_eq!(s.schemas().unwrap().1.as_deref(), Some("SYS"));
    let refused = driver.connect(&Target { user: "ferrit_no_such_user".into(), ..target }, "wrong").err().unwrap();
    assert!(format!("{refused:#}").contains("ORA-01017"), "{refused:#}");
}

#[test]
fn values_of_many_types() {
    let Some(mut c) = connect(&["table ferrit_types"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_types (a number, b number(38), c number(20,4), d binary_double, e binary_float, f varchar2(20 char), g clob, h blob,
        i raw(2), j date, k timestamp(3), l timestamp with time zone, m interval day to second, n interval year to month, o char(4), p nvarchar2(10), q nclob, r rowid, s float);
        insert into ferrit_types values (0.1, 12345678901234567890123456789012345678, 1234567890123456.789, 0.1, 0.5, 'é😀', to_clob('a;b'), hextoraw('00FF'),
          hextoraw('0102'), to_date('2026-12-30 10:11:12', 'YYYY-MM-DD HH24:MI:SS'), to_timestamp('2026-12-30 10:11:12.345', 'YYYY-MM-DD HH24:MI:SS.FF3'),
          to_timestamp_tz('2026-12-30 10:11:12.5 +05:00', 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM'), interval '1 02:03:04.5' day to second, interval '1-2' year to month, 'ab', n'ω', to_nclob(n'λ'), null, 1.5);
        insert into ferrit_types (a) values (null)");
    let (_, sink) = run(s, "select * from ferrit_types order by a nulls last").unwrap();
    println!("{:?}", sink.columns.iter().map(|c| c.type_name.as_str()).collect::<Vec<_>>());
    println!("{:?}", sink.rows[0]);
    let row: Vec<_> = sink.rows[0].iter().map(|v| v.as_deref().unwrap_or("NULL")).collect();
    assert_eq!(row[..9], ["0.1", "12345678901234567890123456789012345678", "1234567890123456.789", "0.1", "0.5", "é😀", "a;b", "0x00FF", "0x0102"]);
    assert!(row[9].starts_with("2026-12-30 10:11:12") && row[10].contains("10:11:12.345") && row[11].contains("+05:00"), "{row:?}");
    assert_eq!(row[14..], ["ab  ", "ω", "λ", "NULL", "1.5"]);
    assert!(sink.rows[1].iter().all(Option::is_none));
    let numeric: String = sink.columns.iter().map(|c| if c.numeric { 'n' } else { '-' }).collect();
    assert_eq!(numeric, "nnnnn-------------n");
    // Longer than what is read of a CLOB at once
    script(s, "declare whole clob; begin for i in 1..20 loop whole := whole || rpad('ω', 10000, 'ω'); end loop; update ferrit_types set g = whole where a is not null; end;\n/");
    assert_eq!(one(s, "select g from ferrit_types where a is not null").chars().count(), 200_000);
    assert_eq!(one(s, "select to_number('0,5', '9D9', 'NLS_NUMERIC_CHARACTERS='',.''') from dual").trim_start_matches('0'), ".5");
    assert!(error(s, "select nonsense from dual").contains("ORA-00904"));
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
    let Some(mut c) = connect(&[]) else { return };
    let started = Instant::now();
    let mut sink = Pages(0, 0);
    c.0.run("select level n, rpad('x', 200, 'x') t from dual connect by level < 5000000", &mut sink).unwrap();
    assert_eq!(sink.1, 30);
    assert_eq!(one(&mut *c.0, "select 1 from dual"), "1");
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

#[test]
fn cancel() {
    let Some(mut c) = connect(&[]) else { return };
    let cancel = c.0.canceller();
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            cancel().unwrap();
        });
        let text = error(&mut *c.0, "select count(*) from (select level n from dual connect by level <= 3000) a, (select level n from dual connect by level <= 3000) b,
            (select level n from dual connect by level <= 3000) c where mod(a.n * b.n + c.n, 7) = 3");
        assert!(text.contains("ORA-01013"), "{text}");
    });
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
    assert_eq!(one(&mut *c.0, "select 1 from dual"), "1");
}

#[test]
fn transactions() {
    let Some(mut c) = connect(&["table ferrit_trans", "table ferrit_trans2"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_trans (a int primary key); insert into ferrit_trans values (1)");
    assert!(!s.in_transaction());
    let mut manual = another(false, false);
    let count = "select count(*) from ferrit_trans";
    run(&mut *manual, count).unwrap();
    assert!(!manual.in_transaction());
    assert_eq!(run(&mut *manual, "insert into ferrit_trans values (2)").unwrap().0, Some(1));
    assert!(manual.in_transaction());
    assert!(error(&mut *manual, "insert into ferrit_trans values (1)").contains("ORA-00001"));
    assert_eq!(one(s, count), "1");
    manual.commit().unwrap();
    assert!(!manual.in_transaction());
    assert_eq!(one(s, count), "2");
    run(&mut *manual, "delete from ferrit_trans").unwrap();
    manual.rollback().unwrap();
    assert_eq!(one(s, count), "2");
    // A new table commits
    run(&mut *manual, "insert into ferrit_trans values (3)").unwrap();
    run(&mut *manual, "create table ferrit_trans2 (a int)").unwrap();
    assert!(!manual.in_transaction());
    assert_eq!(one(s, count), "3");
}

#[test]
fn read_only() {
    let Some(mut c) = connect(&["function ferrit_write", "table ferrit_read"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_read (a int);\ncreate function ferrit_write return int is begin insert into ferrit_read values (1); return 1; end;\n/\n");
    // Right after a table is made, a read-only transaction may not read it (ORA-01466)
    std::thread::sleep(Duration::from_secs(5));
    let mut reader = another(false, true);
    run(&mut *reader, "select * from ferrit_read").unwrap();
    for sql in ["insert into ferrit_read values (1)", "select ferrit_write() from dual", "begin insert into ferrit_read values (1); end;"] {
        let text = error(&mut *reader, sql);
        assert!(text.contains("ORA-01456") || text.contains("ORA-14551"), "{sql}: {text}");
    }
    assert!(!reader.in_transaction());
    assert_eq!(one(s, "select count(*) from ferrit_read"), "0");
}

const PACKAGE: &str = "create or replace package ferrit_pack as
  function plus(a number, b number default 1) return number;
  procedure say(what in varchar2, back out varchar2, both in out nocopy varchar2);
  procedure say(what in number);
  procedure nothing;
end;
/
create or replace package body ferrit_pack as
  function plus(a number, b number default 1) return number is begin return a + b; end;
  procedure say(what in varchar2, back out varchar2, both in out nocopy varchar2) is begin back := what; end;
  procedure say(what in number) is begin dbms_output.put_line('n;' || what); dbms_output.put_line(''); dbms_output.put_line('é'); end;
  procedure nothing is begin null; end;
end;
/
";

#[test]
fn definitions() {
    let Some(mut c) = connect(&["view ferrit_view", "table ferrit_child", "table ferrit_parent", "sequence ferrit_seq", "procedure ferrit_proc", "package ferrit_pack"]) else { return };
    let s = &mut *c.0;
    let schema = s.schemas().unwrap().1.unwrap();
    script(s, "create table ferrit_parent (id number(9) primary key, name varchar2(20) default 'it''s' not null);
        create index ferrit_by_name on ferrit_parent (name); comment on table ferrit_parent is 'one; two';
        create table ferrit_child (id number generated always as identity primary key, parent number(9) references ferrit_parent, twice as (parent * 2));
        create view ferrit_view as select id, name from ferrit_parent where name <> ';'; create sequence ferrit_seq start with 5");
    script(s, "create table ferrit_bin (a int primary key); drop table ferrit_bin");
    script(s, "create trigger ferrit_trig before insert on ferrit_parent for each row begin :new.name := upper(:new.name); end;\n/\n");
    script(s, "create procedure ferrit_proc(a in int) is begin null; end;\n/\n");
    script(s, PACKAGE);
    let kinds = [("FERRIT_PARENT", ObjectKind::Table), ("FERRIT_CHILD", ObjectKind::Table), ("FERRIT_VIEW", ObjectKind::View), ("FERRIT_BY_NAME", ObjectKind::Index),
        ("FERRIT_SEQ", ObjectKind::Sequence), ("FERRIT_PROC", ObjectKind::Procedure), ("FERRIT_PACK", ObjectKind::Package)];
    let objects = s.objects(&schema).unwrap();
    for (name, kind) in kinds {
        assert!(objects.iter().any(|o| o.name == name && o.kind == kind), "{name}");
    }
    assert!(!objects.iter().any(|o| o.name.starts_with("ISEQ$$") || o.name.starts_with("BIN$")), "{objects:?}");
    let all = |s: &mut dyn Session| kinds.map(|(name, kind)| s.ddl(&schema, name, kind).unwrap_or_else(|e| panic!("{name}: {e:#}")));
    let before = all(s);
    println!("{}", before.join("\n----\n"));
    assert!(before[0].contains("FERRIT_BY_NAME") && before[0].contains("FERRIT_TRIG") && before[0].contains("one; two"), "{}", before[0]);
    script(s, "drop view ferrit_view; drop table ferrit_child purge; drop table ferrit_parent purge; drop sequence ferrit_seq; drop procedure ferrit_proc; drop package ferrit_pack");
    for i in [0, 1, 2, 4, 5, 6] {
        script(s, &before[i]);
    }
    let after = all(s);
    for i in [2, 4, 5, 6] {
        assert_eq!(before[i], after[i]);
    }
    let columns = s.table_columns(&schema, "FERRIT_PARENT").unwrap();
    let columns: Vec<_> = columns.iter().map(|c| (c.name.as_str(), c.type_name.as_str(), c.nullable, c.primary_key)).collect();
    assert_eq!(columns, [("ID", "NUMBER(9,0)", false, true), ("NAME", "VARCHAR2(20)", false, false)]);
    let twice = s.table_columns(&schema, "FERRIT_CHILD").unwrap().remove(2);
    assert_eq!((twice.name.as_str(), twice.computed), ("TWICE", true));
    assert!(s.catalog(&schema).unwrap().iter().any(|t| t.name == "FERRIT_VIEW" && t.columns.len() == 2));
}

#[test]
fn code() {
    let Some(mut c) = connect(&["package ferrit_pack", "procedure ferrit_broken"]) else { return };
    // Not the package of the other test
    let s = &mut *c.0;
    let schema = s.schemas().unwrap().1.unwrap();
    script(s, &PACKAGE.replace("ferrit_pack", "ferrit_pack2"));
    c.1 = &["package ferrit_pack2", "procedure ferrit_broken"];
    let s = &mut *c.0;
    let routines = s.routines(&schema, "FERRIT_PACK2", ObjectKind::Package).unwrap();
    println!("{routines:#?}");
    assert_eq!(routines.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["PLUS", "SAY", "SAY", "NOTHING"]);
    assert_eq!((routines[0].kind, routines[0].returns.as_deref()), (ObjectKind::Function, Some("NUMBER")));
    assert!(!routines[0].parameters[0].optional && routines[0].parameters[1].optional);
    let directions: Vec<_> = routines[1].parameters.iter().map(|p| p.direction.as_str()).collect();
    assert_eq!(directions, ["in", "out", "in out"]);
    assert!(routines[3].parameters.is_empty());
    let mut sink = Collect::default();
    let done = s.run("begin ferrit_pack2.say(5); end;", &mut sink).unwrap();
    assert_eq!(done.output, ["n;5", "", "é"]);
    let done = s.run("call ferrit_pack2.say(6)", &mut sink).unwrap();
    assert_eq!(done.output[0], "n;6");
    let text = error(s, "create or replace procedure ferrit_broken is\nbegin\n  nonsense;\nend;");
    assert!(text.contains("does not compile") && text.contains("Line 3") && text.contains("PLS-00201"), "{text}");
    // The warning does not stay
    run(s, "select 1 from dual").unwrap();
    run(s, "begin null; end;").unwrap();
}

fn find<'a>(nodes: &'a [Node], text: &str) -> Option<&'a Node> {
    nodes.iter().find_map(|n| if n.title.contains(text) { Some(n) } else { find(&n.children, text) })
}

#[test]
fn plans() {
    let Some(mut c) = connect(&["table ferrit_plan"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_plan (id int primary key, n int); insert into ferrit_plan select level, mod(level, 10) from dual connect by level <= 900");
    let plan = s.plan("select n, count(*) from ferrit_plan where id > 5 group by n", false).unwrap();
    println!("{}\n{:#?}", plan.text, plan.nodes);
    assert!(find(&plan.nodes, "FERRIT_PLAN").or_else(|| find(&plan.nodes, "SYS_C")).is_some_and(|step| step.rows.is_some()));
    assert_eq!(plan.nodes.len(), 1);
    assert!(!s.in_transaction());
    s.plan("update ferrit_plan set n = 1", false).unwrap();
    assert_eq!(one(s, "select count(*) from ferrit_plan where n = 1"), "90");
    let mut manual = another(false, false);
    run(&mut *manual, "delete from ferrit_plan where id = 1").unwrap();
    manual.plan("select * from ferrit_plan", false).unwrap();
    assert!(manual.in_transaction());
    assert_eq!(one(&mut *manual, "select count(*) from ferrit_plan"), "899");
    manual.rollback().unwrap();
    assert!(s.plan("select nonsense from dual", false).unwrap_err().to_string().contains("ORA-00904"));
}

/// All steps, from the top.
fn all<'a>(nodes: &'a [Node], into: &mut Vec<&'a Node>) {
    for node in nodes {
        into.push(node);
        all(&node.children, into);
    }
}

#[test]
fn measured_plans() {
    let Some(mut c) = connect(&["table ferrit_m1", "table ferrit_m2", "table ferrit_m3", "sequence ferrit_ms"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_m1 (id int primary key, n int, pad varchar2(100)); create table ferrit_m2 (id int primary key, a int, pad varchar2(100));
        create table ferrit_m3 (id int primary key, j json); create sequence ferrit_ms; create index ferrit_m2_a on ferrit_m2 (a);
        insert into ferrit_m1 select level, mod(level, 10), rpad('x', 100, 'x') from dual connect by level <= 5000;
        insert into ferrit_m2 select level, mod(level, 5000), rpad('x', 100, 'x') from dual connect by level <= 20000;
        insert into ferrit_m3 values (1, '{\"a\": 1}');");
    run(s, "begin dbms_stats.gather_table_stats(user, 'FERRIT_M1'); dbms_stats.gather_table_stats(user, 'FERRIT_M2'); end;").unwrap();
    let join = "select count(b.pad) from ferrit_m1 a join ferrit_m2 b on b.a = a.id where a.n = 3 and a.pad like 'x%' and a.id < 300 -- the end";
    if let Err(error) = s.plan(join, true) {
        eprintln!("only half tested, the user has no right to see the counters: {error:#}");
        assert!(format!("{error:#}").contains("SELECT_CATALOG_ROLE"), "{error:#}");
        return;
    }
    let level = "select value from v$parameter where name = 'statistics_level'";
    let before = one(s, level);
    let plan = s.plan(join, true).unwrap();
    println!("{}\n{:#?}", plan.text, plan.nodes);
    assert!(plan.measured && plan.text.contains("A-Rows") && plan.nodes.len() == 1);
    let mut steps = Vec::new();
    all(&plan.nodes, &mut steps);
    assert!(steps.iter().all(|n| n.ms.is_some() && n.actual_rows.is_some()));
    // Of the two joins that Oracle had prepared there is only the one that ran
    let titles = |plan: &ferrit_driver::plan::Plan| { let mut steps = Vec::new(); all(&plan.nodes, &mut steps); steps.iter().map(|n| n.title.clone()).collect::<Vec<_>>() };
    assert!(!titles(&plan).iter().any(|t| t.contains("STATISTICS COLLECTOR") || t.contains("HASH JOIN")), "{:?}", titles(&plan));
    let expected = s.plan(join, false).unwrap();
    assert!(!titles(&expected).iter().any(|t| t.contains("STATISTICS COLLECTOR") || t.contains("HASH JOIN")), "{:?}", titles(&expected));
    let inner = steps.iter().find(|n| n.title.contains("on FERRIT_M2") && n.title.contains("ROWID")).unwrap();
    assert_eq!(inner.actual_rows, Some(120.0));
    assert!(inner.notes.contains(&("Runs".into(), "120".into())), "{inner:?}");
    assert_eq!(one(s, level), before);

    // More rows than fit into one answer
    let plan = s.plan("select * from ferrit_m2", true).unwrap();
    assert_eq!(find(&plan.nodes, "on FERRIT_M2").unwrap().actual_rows, Some(20000.0));
    let plan = s.plan("select /*+ parallel(4) full(b) */ count(pad) from ferrit_m2 b", true).unwrap();
    assert_eq!(find(&plan.nodes, "on FERRIT_M2").unwrap().actual_rows, Some(20000.0), "{}", plan.text);
    // A type that is read as a text
    let plan = s.plan("select id, j from ferrit_m3", true).unwrap();
    assert_eq!(find(&plan.nodes, "FERRIT_M3").unwrap().actual_rows, Some(1.0));

    // Changes are undone, with a trigger too, and nothing is committed
    run(s, "create trigger ferrit_mt after update on ferrit_m1 for each row begin insert into ferrit_m3 (id) values (10 + :new.id); end;").unwrap();
    let plan = s.plan("update ferrit_m1 set n = 77 where id <= 40", true).unwrap();
    assert!(plan.nodes[0].title.contains("UPDATE") && find(&plan.nodes, "SYS_C").is_some_and(|n| n.actual_rows == Some(40.0)), "{}", plan.text);
    assert!(!s.in_transaction());
    assert_eq!(one(s, "select count(*) from ferrit_m1 where n = 77"), "0");
    assert_eq!(one(s, "select count(*) from ferrit_m3"), "1");
    s.plan("insert into ferrit_m3 (id) select 100 + level from dual connect by level <= 5", true).unwrap();
    s.plan("delete from ferrit_m2 where id < 10", true).unwrap();
    s.plan("merge into ferrit_m1 t using (select 1 id from dual) q on (t.id = q.id) when matched then update set n = 77", true).unwrap();
    s.plan("select * from ferrit_m1 where id = 1 for update", true).unwrap();
    assert!(!s.in_transaction());
    assert_eq!(one(s, "select (select count(*) from ferrit_m3) + (select count(*) from ferrit_m2) + (select count(*) from ferrit_m1 where n = 77) from dual"), "20001");

    // The user's own transaction goes on, after an error too
    let mut manual = another(false, false);
    run(&mut *manual, "delete from ferrit_m1 where id = 1").unwrap();
    manual.plan("delete from ferrit_m1", true).unwrap();
    assert!(manual.plan("insert into ferrit_m1 (id) select id from ferrit_m1", true).unwrap_err().to_string().contains("ORA-00001"));
    assert!(manual.in_transaction());
    assert_eq!(one(&mut *manual, "select count(*) from ferrit_m1"), "4999");
    assert_eq!(one(&mut *manual, level), before);
    manual.rollback().unwrap();

    for sql in ["create table ferrit_m4 as select * from ferrit_m1", "begin null; end;", "create index ferrit_mi on ferrit_m1 (n)"] {
        assert!(s.plan(sql, true).unwrap_err().to_string().contains("measures only"), "{sql}");
    }
    let mut reader = another(false, true);
    // A new table cannot be read in a read-only transaction for a moment
    let started = Instant::now();
    let plan = loop {
        match reader.plan("select count(*) from ferrit_m1", true) {
            Err(error) if error.to_string().contains("ORA-01466") && started.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(500)),
            result => break result.unwrap(),
        }
    };
    assert!(plan.measured);
    assert!(reader.plan("select ferrit_ms.nextval from dual", true).is_ok() && reader.plan("delete from ferrit_m1", true).is_err());

    // Cancel works, and the session stays usable
    let cancel = s.canceller();
    let stop = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(1500)); cancel().unwrap() });
    let started = Instant::now();
    let error = s.plan("select count(*) from ferrit_m2 a, ferrit_m2 b, ferrit_m2 c where a.pad || b.pad <> c.pad", true).unwrap_err();
    stop.join().unwrap();
    assert!(error.to_string().contains("ORA-01013") && started.elapsed() < Duration::from_secs(15), "{error:#}");
    assert_eq!(one(s, level), before);
}

#[test]
fn sessions_that_wait_for_each_other() {
    let Some(mut c) = connect(&["table ferrit_locks"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_locks (id int primary key, n int); insert into ferrit_locks values (1, 1)");
    if let Err(error) = s.activity() {
        eprintln!("only half tested, the user has no right to see sessions: {error:#}");
        assert!(format!("{error:#}").contains("SELECT_CATALOG_ROLE"), "{error:#}");
        return;
    }
    let me = "select sys_context('USERENV', 'SID') from dual";
    let mut holder = another(false, false);
    let first = one(&mut *holder, me);
    run(&mut *holder, "update ferrit_locks set n = 2").unwrap();
    let mut waiter = another(false, false);
    let second = one(&mut *waiter, me);
    let cancel = waiter.canceller();
    let blocked = std::thread::spawn(move || error(&mut *waiter, "update ferrit_locks set n = 3 where id = 1"));
    let started = Instant::now();
    let (waiting, holding) = loop {
        let activity = s.activity().unwrap();
        let peer = |id: &str| activity.sessions.iter().find(|p| p.id == id).cloned();
        let waiting = peer(&second).filter(|p| !p.blocked_by.is_empty());
        if let Some(other) = waiting.as_ref().filter(|p| p.blocked_by != [first.clone()]) {
            // For a moment it may wait for something else, such as a process of the server
            eprintln!("waits for {:?}: {:?}", other.blocked_by, other.waits);
        }
        if let Some(waiting) = waiting.filter(|p| p.blocked_by == [first.clone()]) {
            println!("{:?}", activity.note);
            break (waiting, peer(&first).unwrap());
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{activity:#?}");
        std::thread::sleep(Duration::from_millis(200));
    };
    println!("{waiting:#?}\n{holding:#?}");
    assert_eq!(waiting.blocked_by, [first]);
    assert!(waiting.active && waiting.sql.as_deref().is_some_and(|sql| sql.contains("set n = 3")), "{waiting:?}");
    assert!(!holding.active && holding.transaction_seconds.is_some(), "{holding:?}");
    match s.stop_session(&waiting.key, false) {
        Ok(()) => {}
        Err(error) => {
            eprintln!("no right to stop sessions: {error:#}");
            cancel().unwrap();
        }
    }
    let stopped = blocked.join().unwrap();
    assert!(stopped.contains("ORA-01013"), "{stopped}");
    if s.stop_session(&holding.key, true).is_ok() {
        assert!(run(&mut *holder, "select 1 from dual").is_err());
    }
}

#[test]
fn code_of_other_users() {
    let Some(mut c) = connect(&[]) else { return };
    // Everybody may run it
    let text = c.0.ddl("SYS", "DBMS_OUTPUT", ObjectKind::Package).unwrap();
    assert!(text.starts_with("CREATE OR REPLACE") && text.contains("procedure put_line"), "{text:.300}");
    let routines = c.0.routines("SYS", "DBMS_OUTPUT", ObjectKind::Package).unwrap();
    assert!(routines.iter().any(|r| r.name == "GET_LINE" && r.parameters.len() == 2), "{routines:?}");
    assert!(c.0.objects("SYS").unwrap().len() > 100);
    assert!(!c.0.catalog("SYS").unwrap().is_empty());
}

#[test]
fn tables_behind_a_result() {
    let Some(mut c) = connect(&["view ferrit_edit_view", "synonym ferrit_edit_syn", "table \"Ferrit odd\"", "table ferrit_edit", "table ferrit_loose"]) else { return };
    let s = &mut *c.0;
    let schema = s.schemas().unwrap().1.unwrap();
    script(s, "create table ferrit_edit (a number, b number, note varchar2(20), twice as (a * 2), primary key (a, b)); insert into ferrit_edit (a, b) values (1, 1);
        create table \"Ferrit odd\" (\"Id\" number primary key, note varchar2(9)); create table ferrit_loose (x number, constraint ferrit_off primary key (x) disable);
        create view ferrit_edit_view as select * from ferrit_edit");
    let mut target = |sql: &str| {
        let columns = run(s, sql).unwrap_or_else(|e| panic!("{sql}: {e:#}")).1.columns;
        s.edit_target(&columns.into_iter().map(|c| c.origin).collect::<Vec<_>>())
    };
    let found = target("select t.note as text, a + 1 as next, t.b, a, twice, rowid from ferrit_edit t where a > 0 order by 1").unwrap();
    assert_eq!((found.schema.as_str(), found.table.as_str()), (schema.as_str(), "FERRIT_EDIT"));
    let names: Vec<_> = found.columns.iter().map(|c| c.as_ref().map(|c| c.name.as_str())).collect();
    assert_eq!(names, [Some("NOTE"), None, Some("B"), Some("A"), Some("TWICE"), None]);
    assert!(found.columns[4].as_ref().unwrap().computed);
    assert_eq!(target(&format!("select * from {schema}.ferrit_edit")).unwrap().columns.len(), 4);
    assert_eq!(target("select * from \"Ferrit odd\"").unwrap().columns[0].as_ref().unwrap().name, "Id");
    for (sql, reason) in [
        ("select a, note from ferrit_edit", "primary key B is not"),
        ("select * from ferrit_edit_view", "no primary key"),
        ("select * from ferrit_loose", "no primary key"),
        ("select t.a, t.b, o.\"Id\" from ferrit_edit t left join \"Ferrit odd\" o on 1 = 1", "plain query"),
        ("select max(a) a, max(b) b from ferrit_edit", "plain query"),
    ] {
        let error = target(sql).unwrap_err().to_string();
        assert!(error.contains(reason), "{sql}: {error}");
    }
}

#[test]
fn several_statements_in_one_transaction() {
    let Some(mut c) = connect(&["table ferrit_rows"]) else { return };
    let s = &mut *c.0;
    script(s, "create table ferrit_rows (id number generated always as identity primary key, n number default 5)");
    let count = "select count(*) from ferrit_rows";
    // Although every statement is committed otherwise
    s.begin().unwrap();
    let mut sink = Collect::default();
    let done = s.run("insert into ferrit_rows (id) values (default)", &mut sink).unwrap();
    let id = done.row_id.expect("a new row has a ROWID");
    assert_eq!(one(s, &format!("select n from ferrit_rows where rowid = '{id}'")), "5");
    assert!(s.in_transaction());
    s.rollback().unwrap();
    assert_eq!(one(s, count), "0");
    s.begin().unwrap();
    run(s, "insert into ferrit_rows (n) values (1)").unwrap();
    s.commit().unwrap();
    // From here on again one by one
    run(s, "insert into ferrit_rows (n) values (2)").unwrap();
    assert!(!s.in_transaction());
    assert_eq!(one(&mut *another(true, false), count), "2");
    let mut manual = another(false, false);
    run(&mut *manual, "insert into ferrit_rows (n) values (3)").unwrap();
    run(&mut *manual, "savepoint ferrit_rows").unwrap();
    run(&mut *manual, "delete from ferrit_rows").unwrap();
    run(&mut *manual, "rollback to savepoint ferrit_rows").unwrap();
    manual.release("ferrit_rows").unwrap();
    assert_eq!(one(&mut *manual, count), "3");
    manual.rollback().unwrap();
    // Only the first of several rows would have one
    assert_eq!(s.run("insert into ferrit_rows (n) select level from dual connect by level < 4", &mut sink).unwrap().row_id, None);
}

/// Types that came with versions 21 and 23.
#[test]
fn values_of_new_types() {
    let Some(mut c) = connect(&["table ferrit_new"]) else { return };
    let s = &mut *c.0;
    if let Err(error) = run(s, "create table ferrit_new (id number primary key, b boolean, j json, x xmltype)") {
        eprintln!("skipped: {error:#}");
        return;
    }
    run(s, "insert into ferrit_new values (1, true, json('{\"a\": [1, \"ω\"]}'), xmltype('<a>1</a>'))").unwrap();
    for column in ["b", "j", "x"] {
        let (_, sink) = run(s, &format!("select {column} from ferrit_new")).unwrap_or_else(|e| panic!("{column}: {e:#}"));
        println!("{column}: {} {:?}", sink.columns[0].type_name, sink.rows[0]);
        assert!(sink.rows[0][0].is_some());
    }
    let (_, sink) = run(s, "select * from ferrit_new t where id > 0 order by id -- all").unwrap();
    assert_eq!(sink.columns.iter().map(|c| c.type_name.as_str()).collect::<Vec<_>>(), ["NUMBER", "BOOLEAN", "JSON", "XML"]);
    assert_eq!(sink.rows[0][2].as_deref(), Some("{\"a\":[1,\"ω\"]}"));
    assert!(sink.columns.iter().all(|c| c.origin.is_some()));
}
