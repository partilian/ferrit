//! Every session lives on a thread of its own. A query that has more rows stays
//! open there and waits until somebody asks for the next page or for something else.

use anyhow::{Context, Result, anyhow};
use ferrit_driver::{Column, Done, Flow, Row, Session, Sink};
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case", tag = "result")]
pub enum Opened {
    NeedsPassword,
    Session { session: u64, server: String },
}

/// The first or the next page of a statement.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Answer {
    /// Empty if the statement returns no rows, and for all pages after the first.
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub more: bool,
    pub affected: Option<u64>,
    /// What the statement printed.
    pub output: Vec<String>,
    /// `None` while the statement is still open.
    pub in_transaction: Option<bool>,
    pub ms: u64,
}

type Reply = Sender<Result<Answer>>;

enum Message {
    Run { sql: String, page: usize, reply: Reply },
    More(Reply),
    /// Closes an open query.
    Stop,
    Call(Box<dyn FnOnce(&mut dyn Session) + Send>),
}

pub struct Worker {
    inbox: Sender<Message>,
    canceller: Arc<dyn Fn() -> Result<()> + Send + Sync>,
    busy: Arc<AtomicBool>,
}

impl Worker {
    pub fn new(mut session: Box<dyn Session>) -> Self {
        let canceller = session.canceller();
        let busy = Arc::new(AtomicBool::new(false));
        let (inbox, messages) = channel();
        let shared = busy.clone();
        thread::spawn(move || work(session.as_mut(), &messages, &shared));
        Self { inbox, canceller, busy }
    }

    fn ask<T>(&self, message: impl FnOnce(Sender<T>) -> Message) -> Result<T> {
        let (reply, answer) = channel();
        self.inbox.send(message(reply)).ok().context("the connection is closed")?;
        answer.recv().context("the connection was closed")
    }

    pub fn run(&self, sql: &str, page: usize) -> Result<Answer> {
        self.ask(|reply| Message::Run { sql: sql.into(), page: page.max(1), reply })?
    }

    pub fn more(&self) -> Result<Answer> {
        self.ask(Message::More)?
    }

    pub fn call<T: Send + 'static>(&self, f: impl FnOnce(&mut dyn Session) -> T + Send + 'static) -> Result<T> {
        self.ask(|reply| {
            Message::Call(Box::new(move |session| {
                let _ = reply.send(f(session));
            }))
        })
    }

    /// Like `call`, but for work on the server that `cancel` can stop.
    pub fn call_long<T: Send + 'static>(&self, f: impl FnOnce(&mut dyn Session) -> T + Send + 'static) -> Result<T> {
        let busy = self.busy.clone();
        self.call(move |session| {
            busy.store(true, Ordering::SeqCst);
            let result = f(session);
            busy.store(false, Ordering::SeqCst);
            result
        })
    }

    pub fn cancel(&self) -> Result<()> {
        // Asking an idle server to cancel could hit the next statement instead
        if self.busy.load(Ordering::SeqCst) {
            (self.canceller)()
        } else {
            self.inbox.send(Message::Stop).ok().context("the connection is closed")
        }
    }
}

fn work(session: &mut dyn Session, messages: &Receiver<Message>, busy: &AtomicBool) {
    let mut pending = None;
    while let Some(message) = pending.take().or_else(|| messages.recv().ok()) {
        match message {
            Message::Run { sql, page, reply } => {
                let mut pager = Pager {
                    messages,
                    pending: &mut pending,
                    busy,
                    page,
                    reply: Some(reply),
                    columns: Vec::new(),
                    last: Vec::new(),
                };
                busy.store(true, Ordering::SeqCst);
                let done = session.run(&sql, &mut pager);
                busy.store(false, Ordering::SeqCst);
                pager.finish(done, || session.in_transaction());
            }
            // An empty page would look like the end of the result
            Message::More(reply) => {
                let _ = reply.send(Err(anyhow!("the query was closed, run it again to see more rows")));
            }
            Message::Stop => {}
            Message::Call(f) => f(session),
        }
    }
}

struct Pager<'a> {
    messages: &'a Receiver<Message>,
    pending: &'a mut Option<Message>,
    busy: &'a AtomicBool,
    page: usize,
    /// Who waits for the next page.
    reply: Option<Reply>,
    columns: Vec<Column>,
    last: Vec<Row>,
}

impl Sink for Pager<'_> {
    fn columns(&mut self, columns: Vec<Column>) {
        self.columns = columns;
    }

    fn page_size(&self) -> usize {
        self.page
    }

    fn page(&mut self, rows: Vec<Row>) -> Flow {
        if rows.len() < self.page {
            // The last page waits for the end of the statement, which may still fail
            self.last = rows;
            return Flow::Continue;
        }
        self.busy.store(false, Ordering::SeqCst);
        if let Some(reply) = self.reply.take() {
            let columns = std::mem::take(&mut self.columns);
            let _ = reply.send(Ok(Answer { columns, rows, more: true, ..Default::default() }));
        }
        match self.messages.recv() {
            Ok(Message::More(reply)) => {
                self.reply = Some(reply);
                self.busy.store(true, Ordering::SeqCst);
                Flow::Continue
            }
            Ok(Message::Stop) | Err(_) => Flow::Stop,
            Ok(other) => {
                *self.pending = Some(other);
                Flow::Stop
            }
        }
    }
}

impl Pager<'_> {
    fn finish(self, done: Result<Done>, in_transaction: impl FnOnce() -> bool) {
        let Some(reply) = self.reply else { return };
        let _ = reply.send(done.map(|done| Answer {
            columns: self.columns,
            rows: self.last,
            more: false,
            affected: done.affected,
            output: done.output,
            in_transaction: Some(in_transaction()),
            ms: 0,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrit_driver::{Driver, Target};
    use std::time::{Duration, Instant};

    const NUMBERS: &str = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 25) select i from n";

    fn worker(name: &str) -> Worker {
        let file = std::env::temp_dir().join(format!("ferrit-{name}-{}.db", std::process::id()));
        std::fs::write(&file, "").unwrap();
        let target = Target { database: file.display().to_string(), ..Target::default() };
        Worker::new(ferrit_sqlite::Sqlite.connect(&target, "").unwrap())
    }

    #[test]
    fn pages() {
        let worker = worker("pages");
        let first = worker.run(NUMBERS, 10).unwrap();
        assert!(first.more && first.columns.len() == 1 && first.rows.len() == 10);
        assert_eq!(worker.more().unwrap().rows[0], [Some("11".to_string())]);
        let last = worker.more().unwrap();
        assert!(!last.more && last.rows.len() == 5);
        assert!(worker.more().is_err());
    }

    #[test]
    fn a_full_last_page() {
        let worker = worker("full");
        assert!(worker.run(NUMBERS, 25).unwrap().more);
        let last = worker.more().unwrap();
        assert!(last.rows.is_empty() && !last.more);
    }

    #[test]
    fn another_statement_closes_an_open_query() {
        let worker = worker("other");
        assert!(worker.run(NUMBERS, 10).unwrap().more);
        assert_eq!(worker.run("select 7", 10).unwrap().rows, [[Some("7".to_string())]]);
        assert!(worker.run(NUMBERS, 10).unwrap().more);
        worker.cancel().unwrap();
        assert_eq!(worker.run("select 8", 10).unwrap().rows, [[Some("8".to_string())]]);
    }

    #[test]
    fn cancel_a_long_query() {
        let worker = worker("cancel");
        let started = Instant::now();
        thread::scope(|scope| {
            let long = "with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) from n";
            let query = scope.spawn(|| worker.run(long, 10));
            while !query.is_finished() && started.elapsed() < Duration::from_secs(20) {
                thread::sleep(Duration::from_millis(50));
                worker.cancel().unwrap();
            }
            assert!(query.join().unwrap().is_err());
        });
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(worker.run("select 1", 10).is_ok());
    }
}
