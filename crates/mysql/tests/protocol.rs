//! Talks to a small stand-in that speaks the protocol of MySQL and answers with fixed
//! texts. It shows that pages, cancelling and transactions fit together; what a real
//! server says to the statements it cannot show. For that:
//! `FERRIT_TEST_MYSQL=host:port:user:password cargo test -p ferrit-mysql`

use ferrit_driver::{Collect, Column, Driver, Flow, Kind, Row, Session, Sink, Ssl, Target};
use ferrit_mysql::Mysql;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Shared {
    log: Mutex<Vec<String>>,
    killed: AtomicBool,
}

fn send(stream: &mut TcpStream, number: &mut u8, body: &[u8]) -> std::io::Result<()> {
    let mut packet = (body.len() as u32).to_le_bytes()[..3].to_vec();
    packet.push(*number);
    packet.extend_from_slice(body);
    *number = number.wrapping_add(1);
    stream.write_all(&packet)
}

fn receive(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 4];
    stream.read_exact(&mut head)?;
    let mut body = vec![0; u32::from_le_bytes([head[0], head[1], head[2], 0]) as usize];
    stream.read_exact(&mut body)?;
    Ok((head[3], body))
}

fn text(value: &str) -> Vec<u8> {
    let mut bytes = vec![value.len() as u8];
    bytes.extend_from_slice(value.as_bytes());
    bytes
}

const OK: [u8; 7] = [0, 2, 0, 2, 0, 0, 0];

fn error(code: u16, message: &str) -> Vec<u8> {
    let mut body = vec![0xff];
    body.extend(code.to_le_bytes());
    body.extend(b"#42000");
    body.extend(message.as_bytes());
    body
}

/// Columns are name, type and character set.
fn result(stream: &mut TcpStream, n: &mut u8, columns: &[(&str, u8, u16)], rows: impl Iterator<Item = Vec<Option<String>>>, shared: &Shared) -> std::io::Result<()> {
    send(stream, n, &[columns.len() as u8])?;
    for (name, kind, charset) in columns {
        let mut body = [text("def"), text(""), text(""), text(""), text(name), text(name), vec![0x0c]].concat();
        body.extend(charset.to_le_bytes());
        body.extend([255, 0, 0, 0, *kind, 0, 0, 0, 0, 0]);
        send(stream, n, &body)?;
    }
    send(stream, n, &[0xfe, 0, 0, 2, 0])?;
    for row in rows {
        if shared.killed.swap(false, Ordering::SeqCst) {
            return send(stream, n, &error(1317, "Query execution was interrupted"));
        }
        send(stream, n, &row.iter().flat_map(|v| v.as_ref().map_or(vec![0xfb], |v| text(v))).collect::<Vec<_>>())?;
    }
    send(stream, n, &[0xfe, 0, 0, 2, 0])
}

fn serve(mut stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut hello = vec![10];
    hello.extend(b"8.4.0-test\0");
    hello.extend(7u32.to_le_bytes());
    hello.extend(b"12345678\0");
    // Without encryption
    let capabilities: u32 = 0x0008_a209 | 0x0003_0000;
    hello.extend((capabilities as u16).to_le_bytes());
    hello.push(45);
    hello.extend([2, 0]);
    hello.extend(((capabilities >> 16) as u16).to_le_bytes());
    hello.push(21);
    hello.extend([0; 10]);
    hello.extend(b"123456789012\0");
    hello.extend(b"mysql_native_password\0");
    send(&mut stream, &mut 0, &hello)?;
    let (number, _) = receive(&mut stream)?;
    send(&mut stream, &mut (number + 1), &OK)?;
    let mut transaction = false;
    loop {
        let (number, body) = receive(&mut stream)?;
        let mut n = number + 1;
        let sql = String::from_utf8_lossy(&body[1..]).into_owned();
        if body[0] == 1 {
            return Ok(());
        }
        shared.log.lock().unwrap().push(sql.clone());
        let one = |value: &str| std::iter::once(vec![Some(value.to_string())]);
        match sql.as_str() {
            "SELECT VERSION()" => result(&mut stream, &mut n, &[("v", 253, 45)], one("8.4.0-test"), shared)?,
            "SELECT @@max_allowed_packet" => result(&mut stream, &mut n, &[("i", 8, 63)], one("67108864"), shared)?,
            "SELECT CONNECTION_ID()" => result(&mut stream, &mut n, &[("i", 8, 63)], one("7"), shared)?,
            "KILL QUERY 7" => {
                shared.killed.store(true, Ordering::SeqCst);
                send(&mut stream, &mut n, &OK)?;
            }
            "START TRANSACTION" | "COMMIT" | "ROLLBACK" => {
                transaction = sql.starts_with("START");
                send(&mut stream, &mut n, &OK)?;
            }
            "RELEASE SAVEPOINT ferrit_probe" if !transaction => send(&mut stream, &mut n, &error(1305, "SAVEPOINT does not exist"))?,
            "select wrong" => send(&mut stream, &mut n, &error(1054, "Unknown column 'wrong'"))?,
            "select endless" => {
                let rows = (0u64..).map(|i| vec![Some(i.to_string())]);
                result(&mut stream, &mut n, &[("i", 8, 63)], rows, shared)?;
            }
            "select types" => {
                let row = vec![Some("1".into()), Some("é".into()), None, Some("ab".into()), Some("{}".into())];
                let columns = [("a", 3, 63), ("b", 253, 45), ("c", 253, 45), ("d", 252, 63), ("e", 245, 63)];
                result(&mut stream, &mut n, &columns, std::iter::once(row), shared)?;
            }
            _ => send(&mut stream, &mut n, &OK)?,
        }
    }
}

fn start() -> (u16, Arc<Shared>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let shared = Arc::new(Shared::default());
    let own = shared.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let shared = own.clone();
            thread::spawn(move || serve(stream, &shared));
        }
    });
    (port, shared)
}

fn connect(port: u16, autocommit: bool, read_only: bool) -> Box<dyn Session> {
    let target = Target { kind: Kind::Mysql, host: "127.0.0.1".into(), port, user: "u".into(), autocommit, read_only, ..Target::default() };
    Mysql.connect(&target, "p").unwrap()
}

struct TwoPages(usize);

impl Sink for TwoPages {
    fn columns(&mut self, _: Vec<Column>) {}
    fn page_size(&self) -> usize {
        10
    }
    fn page(&mut self, rows: Vec<Row>) -> Flow {
        self.0 += rows.len();
        if self.0 >= 20 { Flow::Stop } else { Flow::Continue }
    }
}

#[test]
fn values_and_errors() {
    let (port, _) = start();
    let mut s = connect(port, true, false);
    assert_eq!(s.server(), "MySQL 8.4.0-test");
    let mut sink = Collect::default();
    s.run("select types", &mut sink).unwrap();
    assert_eq!(sink.rows[0].iter().map(Option::as_deref).collect::<Vec<_>>(), [Some("1"), Some("é"), None, Some("0x6162"), Some("{}")]);
    assert_eq!(sink.columns.iter().map(|c| c.type_name.as_str()).collect::<Vec<_>>(), ["int", "varchar", "varchar", "blob", "json"]);
    assert!(sink.columns[0].numeric && !sink.columns[1].numeric);
    let error = s.run("select wrong", &mut Collect::default()).unwrap_err().to_string();
    assert_eq!(error, "Unknown column 'wrong' (error 1054, 42000)");
    assert_eq!(s.run("insert into t values (1), (2)", &mut Collect::default()).unwrap().affected, Some(2));

    let target = Target { kind: Kind::Mysql, host: "127.0.0.1".into(), port, ssl: Ssl::Require, ..Target::default() };
    assert!(Mysql.connect(&target, "").is_err(), "a server without encryption");
}

#[test]
fn an_endless_query_ends_when_nobody_reads_on() {
    let (port, _) = start();
    let mut s = connect(port, true, false);
    let started = Instant::now();
    let mut sink = TwoPages(0);
    s.run("select endless", &mut sink).unwrap();
    assert_eq!(sink.0, 20);
    // The connection still works
    s.run("select types", &mut Collect::default()).unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn cancel() {
    let (port, _) = start();
    let mut s = connect(port, true, false);
    let cancel = s.canceller();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        cancel().unwrap();
    });
    struct Nothing;
    impl Sink for Nothing {
        fn columns(&mut self, _: Vec<Column>) {}
        fn page_size(&self) -> usize {
            1000
        }
        fn page(&mut self, _: Vec<Row>) -> Flow {
            Flow::Continue
        }
    }
    let error = s.run("select endless", &mut Nothing).unwrap_err().to_string();
    assert!(error.contains("1317"), "{error}");
}

#[test]
fn transactions() {
    let (port, shared) = start();
    let mut s = connect(port, false, false);
    let run = |s: &mut Box<dyn Session>, sql: &str| s.run(sql, &mut Collect::default()).map(|_| s.in_transaction());
    assert!(!run(&mut s, "select types").unwrap());
    assert!(run(&mut s, "update t set a = 1 where b = 2").unwrap());
    assert!(run(&mut s, "select types").unwrap());
    s.commit().unwrap();
    assert!(!s.in_transaction());
    let log = shared.log.lock().unwrap().clone();
    assert_eq!(log.iter().filter(|sql| *sql == "START TRANSACTION").count(), 1);
    drop(s);

    let (port, shared) = start();
    connect(port, false, true);
    assert!(shared.log.lock().unwrap().contains(&"SET SESSION TRANSACTION READ ONLY".to_string()));
}

/// Everything that needs a server that understands SQL.
#[test]
fn a_real_server() {
    let Ok(server) = std::env::var("FERRIT_TEST_MYSQL") else {
        eprintln!("skipped: FERRIT_TEST_MYSQL is not set");
        return;
    };
    use ferrit_driver::ObjectKind;
    let parts: Vec<&str> = server.splitn(4, ':').collect();
    let target = |autocommit, read_only| Target {
        kind: Kind::Mysql, host: parts[0].into(), port: parts[1].parse().unwrap(), user: parts[2].into(), autocommit, read_only, ..Target::default()
    };
    let mut s = Mysql.connect(&target(true, false), parts[3]).unwrap();
    fn run(s: &mut dyn Session, sql: &str) -> anyhow::Result<Vec<Row>> {
        let mut sink = Collect::default();
        s.run(sql, &mut sink)?;
        Ok(sink.rows)
    }
    for sql in ["drop database if exists ferrit_test", "create database ferrit_test", "use ferrit_test",
        "create table t (id int primary key, name varchar(20) not null, key by_name (name))",
        "create view v as select id from t", "create procedure p(in a int, out b int) begin set b = a; select 1; end",
        "create function f(a int) returns int deterministic return a", "create trigger g before insert on t for each row set new.name = upper(new.name)",
        "insert into t values (1, 'a'), (2, 'b')"] {
        run(&mut *s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let objects = s.objects("ferrit_test").unwrap();
    assert_eq!(objects.len(), 6, "{objects:?}");
    for object in &objects {
        let ddl = s.ddl("ferrit_test", &object.name, object.kind).unwrap();
        assert!(ddl.contains("`ferrit_test`.`"), "{ddl}");
    }
    assert!(s.table_columns("ferrit_test", "t").unwrap()[0].primary_key);
    let routine = s.routines("ferrit_test", "p", ObjectKind::Procedure).unwrap().remove(0);
    assert_eq!(routine.parameters.iter().map(|p| p.direction.as_str()).collect::<Vec<_>>(), ["in", "out"]);
    for measure in [false, true] {
        assert!(!s.plan("select * from t join v using (id) where name = 'a'", measure).unwrap().nodes.is_empty());
    }
    s.plan("update t set name = 'x' where id = 1", false).unwrap();
    assert_eq!(run(&mut *s, "select name from t order by id").unwrap()[0][0].as_deref(), Some("A"));

    assert!(s.activity().unwrap().note.is_none());

    let mut manual = Mysql.connect(&target(false, false), parts[3]).unwrap();
    manual.use_schema("ferrit_test").unwrap();
    run(&mut *manual, "delete from t").unwrap();
    assert!(manual.in_transaction());
    manual.rollback().unwrap();
    assert_eq!(run(&mut *manual, "select * from t").unwrap().len(), 2);
    let mut reader = Mysql.connect(&target(true, true), parts[3]).unwrap();
    assert!(run(&mut *reader, "delete from ferrit_test.t").is_err());
    run(&mut *s, "drop database ferrit_test").unwrap();
}
