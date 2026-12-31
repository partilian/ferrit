//! Divides a script into statements. This is a small scanner instead of a full
//! parser, because a script in an editor is often unfinished or wrong, and the
//! statement under the cursor should run all the same.

use crate::Kind;
use serde::Serialize;

/// Where a statement is, in UTF-16 units as the editor counts them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Statement {
    pub start: usize,
    pub end: usize,
    pub sql: String,
    pub risk: Option<Risk>,
    /// Changes nothing, as far as the text tells.
    pub reads: bool,
}

/// What a person should confirm before it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Risk {
    /// UPDATE or DELETE without WHERE, or TRUNCATE.
    AllRows,
    /// Changes the structure or the rights of a database.
    Structure,
}

/// Looks only at the text: what a function, a DO block or dynamic SQL does stays unknown.
pub fn risk(sql: &str, kind: Kind) -> Option<Risk> {
    let words = words(sql, kind);
    let word = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    match word(0) {
        "truncate" => return Some(Risk::AllRows),
        "alter" if word(1) == "session" => return None,
        "create" | "alter" | "drop" | "rename" | "grant" | "revoke" | "comment" => return Some(Risk::Structure),
        "update" | "delete" | "with" | "begin" | "declare" => {}
        "explain" if words.iter().any(|w| w == "analyze") => {}
        // MariaDB runs the statement and shows its plan
        "analyze" if kind == Kind::Mysql => {}
        _ => return None,
    }
    let merges = words.iter().any(|w| w == "merge");
    // One entry per open parenthesis: whether an UPDATE or DELETE still lacks its WHERE
    let mut open = vec![false];
    let mut before = String::new();
    let mut scanner = Scanner::new(sql, kind);
    while let Some((token, start)) = scanner.next() {
        let text = sql[start..scanner.at].to_ascii_lowercase();
        match (token, text.as_str()) {
            (Token::Word, "update" | "delete") => {
                // FOR UPDATE, ON DELETE, DO UPDATE and the like are parts of other statements
                let part = matches!(before.as_str(), "for" | "key" | "do" | "on" | "." | "as") || merges && before == "then";
                if !part {
                    open.pop();
                    open.push(true);
                }
            }
            (Token::Word, "where") => {
                open.pop();
                open.push(false);
            }
            (Token::Other, "(") => open.push(false),
            (Token::Other, ")") if open.len() > 1 => {
                if open.pop() == Some(true) {
                    return Some(Risk::AllRows);
                }
            }
            (Token::Semicolon, _) if open.contains(&true) => return Some(Risk::AllRows),
            _ => {}
        }
        before = text;
    }
    open.contains(&true).then_some(Risk::AllRows)
}

/// Whether a read-only connection lets a statement through. The drivers make the
/// server refuse changes too, but Oracle would still run DDL.
pub fn only_reads(sql: &str, kind: Kind) -> bool {
    let words = words(sql, kind);
    match words.first().map(String::as_str) {
        // MySQL would write a file on the server
        Some("select" | "with" | "table" | "values")
            if kind == Kind::Mysql && words.iter().any(|w| w == "outfile" || w == "dumpfile") =>
        {
            false
        }
        Some("select" | "with") => true,
        Some("values" | "explain") => kind != Kind::Oracle,
        Some("table" | "show") => matches!(kind, Kind::Postgres | Kind::Mysql),
        Some("desc" | "describe") => kind == Kind::Mysql,
        Some("pragma") => kind == Kind::Sqlite,
        _ => false,
    }
}

/// Stricter than [`only_reads`]: a query that contains a change is none.
fn reads(sql: &str, kind: Kind) -> bool {
    let changes = ["insert", "update", "delete", "merge", "replace", "into"];
    only_reads(sql, kind) && !words(sql, kind).iter().any(|w| changes.contains(&w.as_str()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Word,
    Text,
    Semicolon,
    /// A line with nothing but a slash, which ends a PL/SQL block.
    Slash,
    Other,
}

pub(crate) struct Scanner<'a> {
    text: &'a str,
    pub(crate) at: usize,
    kind: Kind,
}

impl<'a> Scanner<'a> {
    pub(crate) fn new(text: &'a str, kind: Kind) -> Self {
        Self { text, at: 0, kind }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn skip_past(&mut self, end: &str) {
        self.at = self.rest().find(end).map_or(self.text.len(), |i| self.at + i + end.len());
    }

    fn skip_block_comment(&mut self) {
        self.at += 2;
        let mut depth = 1;
        while depth > 0 && self.at < self.text.len() {
            let rest = self.rest();
            if rest.starts_with("*/") {
                depth -= 1;
                self.at += 2;
            } else if self.kind == Kind::Postgres && rest.starts_with("/*") {
                depth += 1;
                self.at += 2;
            } else {
                self.at += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
    }

    /// `at` is on the opening quote. A doubled quote reads as two texts, which
    /// makes no difference here.
    fn skip_quoted(&mut self, quote: char, backslash: bool) {
        let mut escaped = false;
        for (i, c) in self.rest().char_indices().skip(1) {
            if escaped {
                escaped = false;
            } else if backslash && c == '\\' {
                escaped = true;
            } else if c == quote {
                self.at += i + 1;
                return;
            }
        }
        self.at = self.text.len();
    }

    fn alone_on_line(&self) -> bool {
        let before = self.text[..self.at].rsplit('\n').next().unwrap_or("");
        let after = self.text[self.at + 1..].split('\n').next().unwrap_or("");
        before.trim().is_empty() && after.trim().is_empty()
    }

    fn comment_line(&self) -> bool {
        let rest = self.rest();
        if self.kind != Kind::Mysql {
            return rest.starts_with("--");
        }
        // In MySQL `1--1` is a calculation
        rest.starts_with('#')
            || rest.strip_prefix("--").is_some_and(|r| r.chars().next().is_none_or(|c| c.is_whitespace() || c.is_control()))
    }

    /// MySQL runs what is in `/*! ... */`, so it must not pass as a comment. Returns the
    /// length of the mark. The end of the comment then reads as two signs.
    fn hidden_code(&self) -> Option<usize> {
        let rest = self.rest();
        let mark = ["/*!", "/*M!"].into_iter().find(|mark| rest.starts_with(mark)).filter(|_| self.kind == Kind::Mysql)?;
        let digits = rest[mark.len()..].bytes().take_while(u8::is_ascii_digit).count();
        Some(mark.len() + digits)
    }

    /// The next token without spaces and comments, with its start.
    pub(crate) fn next(&mut self) -> Option<(Token, usize)> {
        loop {
            let c = self.rest().chars().next()?;
            if c.is_whitespace() || c == '\u{feff}' {
                self.at += c.len_utf8();
            } else if self.comment_line() {
                self.skip_past("\n");
            } else if let Some(mark) = self.hidden_code() {
                self.at += mark;
            } else if self.rest().starts_with("/*") {
                self.skip_block_comment();
            } else {
                break;
            }
        }
        let start = self.at;
        let rest = self.rest();
        let c = rest.chars().next()?;
        let token = match c {
            ';' => {
                self.at += 1;
                Token::Semicolon
            }
            '/' if self.kind == Kind::Oracle && self.alone_on_line() => {
                self.at += 1;
                Token::Slash
            }
            '\'' | '"' => {
                self.skip_quoted(c, self.kind == Kind::Mysql);
                Token::Text
            }
            '`' if matches!(self.kind, Kind::Sqlite | Kind::Mysql) => {
                self.skip_quoted(c, false);
                Token::Text
            }
            '[' if self.kind == Kind::Sqlite => {
                self.skip_past("]");
                Token::Text
            }
            '$' if self.kind == Kind::Postgres && dollar_tag(rest).is_some() => {
                let tag = dollar_tag(rest).unwrap_or_default();
                self.at += tag.len();
                self.skip_past(tag);
                Token::Text
            }
            c if c.is_alphabetic() || c == '_' => {
                let word = rest.find(|c: char| !(c.is_alphanumeric() || "_$#".contains(c))).unwrap_or(rest.len());
                self.at += word;
                let quoted = self.rest().starts_with('\'');
                match rest[..word].to_ascii_lowercase().as_str() {
                    "q" | "nq" if quoted && self.kind == Kind::Oracle => {
                        self.at += 1;
                        if let Some(open) = self.rest().chars().next() {
                            let close = match open {
                                '[' => ']',
                                '(' => ')',
                                '{' => '}',
                                '<' => '>',
                                other => other,
                            };
                            self.at += open.len_utf8();
                            self.skip_past(&format!("{close}'"));
                        }
                        Token::Text
                    }
                    "e" if quoted && self.kind == Kind::Postgres => {
                        self.skip_quoted('\'', true);
                        Token::Text
                    }
                    _ => Token::Word,
                }
            }
            c if c.is_ascii_digit() => {
                self.at += rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
                Token::Other
            }
            c => {
                self.at += c.len_utf8();
                Token::Other
            }
        };
        Some((token, start))
    }
}

/// `$$` or `$name$` at the start of the text.
fn dollar_tag(text: &str) -> Option<&str> {
    let end = text[1..].find('$')? + 1;
    let name = &text[1..end];
    let valid = name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit());
    valid.then(|| &text[..=end])
}

/// The words of a statement in lower case, without texts and comments.
pub fn words(sql: &str, kind: Kind) -> Vec<String> {
    let mut scanner = Scanner::new(sql, kind);
    let mut words = Vec::new();
    while let Some((token, start)) = scanner.next() {
        if token == Token::Word {
            words.push(sql[start..scanner.at].to_ascii_lowercase());
        }
    }
    words
}

/// What the words so far say about semicolons inside the statement.
#[derive(Default)]
struct Body {
    words: Vec<String>,
    /// Open BEGIN and CASE in a body that ends with its END.
    depth: usize,
    /// The last word was an END that closed something.
    closed: bool,
}

impl Body {
    /// PL/SQL has semicolons inside and ends only at a slash.
    fn plsql(&self) -> bool {
        let first = |i: usize| self.words.get(i).map(String::as_str).unwrap_or("");
        match first(0) {
            "declare" | "begin" => true,
            "create" => {
                let named = self.words.iter().skip(1).find(|w| {
                    !matches!(w.as_str(), "or" | "replace" | "editionable" | "noneditionable" | "if" | "not" | "exists")
                });
                match named.map(String::as_str) {
                    Some("procedure" | "function" | "package" | "trigger") => true,
                    Some("type") => self.words.iter().any(|w| w == "body"),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn add(&mut self, word: String, kind: Kind) {
        let created = self.words.first().is_some_and(|w| w == "create");
        let has = |name: &str| self.words.iter().any(|w| w == name);
        let last = self.words.last().map(String::as_str).unwrap_or("");
        let inside = matches!(word.as_str(), "if" | "loop" | "while" | "repeat" | "for");
        match word.as_str() {
            // END IF and the like close something that was not counted
            _ if kind == Kind::Mysql && self.closed && last == "end" && inside => self.depth += 1,
            "case" if kind == Kind::Mysql && self.closed && last == "end" => {}
            "begin" if created && kind == Kind::Sqlite && has("trigger") => self.depth += 1,
            "begin"
                if created
                    && kind == Kind::Mysql
                    && (self.depth > 0 || ["procedure", "function", "trigger", "event"].into_iter().any(has)) =>
            {
                self.depth += 1
            }
            "atomic" if created && kind == Kind::Postgres && self.words.last().is_some_and(|w| w == "begin") => {
                self.depth += 1
            }
            "case" if self.depth > 0 => self.depth += 1,
            "end" if self.depth > 0 => {
                self.depth -= 1;
                self.closed = true;
                self.words.push(word);
                return;
            }
            _ => {}
        }
        self.closed = false;
        self.words.push(word);
    }
}

pub fn split(text: &str, kind: Kind) -> Vec<Statement> {
    let mut found = Vec::new();
    let mut scanner = Scanner::new(text, kind);
    let mut start = None;
    let mut end = 0;
    let mut body = Body::default();
    // Set by a DELIMITER line, which only the client understands
    let mut delimiter: Option<&str> = None;
    while let Some((token, at)) = scanner.next() {
        if kind == Kind::Mysql && start.is_none() && text[at..scanner.at].eq_ignore_ascii_case("delimiter") {
            let line = text[scanner.at..].split('\n').next().unwrap_or("");
            scanner.at += line.len();
            delimiter = Some(line.trim()).filter(|d| !d.is_empty() && *d != ";");
            continue;
        }
        if let Some(mark) = delimiter {
            // A word may run into the delimiter, as in `end$$`
            let inside = if token == Token::Word { text[at..scanner.at].find(mark) } else { None };
            if let Some(i) = inside.or(text[at..].starts_with(mark).then_some(0)) {
                scanner.at = at + i + mark.len();
                if i > 0 {
                    start.get_or_insert(at);
                    end = at + i;
                }
                found.extend(start.take().map(|start| (start, end)));
                body = Body::default();
                continue;
            }
        }
        let plsql = kind == Kind::Oracle && body.plsql();
        let ends = match token {
            Token::Slash => true,
            Token::Semicolon => !plsql && body.depth == 0 && delimiter.is_none(),
            _ => false,
        };
        if ends {
            if let Some(start) = start.take() {
                found.push((start, end));
            }
            body = Body::default();
            continue;
        }
        if token == Token::Semicolon && start.is_none() && delimiter.is_none() {
            continue;
        }
        start.get_or_insert(at);
        end = scanner.at;
        if token == Token::Word {
            body.add(text[at..end].to_ascii_lowercase(), kind);
        }
    }
    found.extend(start.map(|start| (start, end)));

    // Bytes to UTF-16 units in one pass
    let mut units = 0;
    let mut byte = 0;
    let mut to_units = |to: usize| {
        units += text[byte..to].encode_utf16().count();
        byte = to;
        units
    };
    found
        .into_iter()
        .map(|(start, end)| Statement { start: to_units(start), end: to_units(end), sql: text[start..end].to_string(), risk: risk(&text[start..end], kind), reads: reads(&text[start..end], kind) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql(text: &str, kind: Kind) -> Vec<String> {
        split(text, kind).into_iter().map(|s| s.sql).collect()
    }

    #[test]
    fn plain_statements() {
        assert_eq!(sql("select 1; select 2 ;\n;; select 3", Kind::Postgres), ["select 1", "select 2", "select 3"]);
        assert!(sql(" -- nothing\n /* ; */ ;", Kind::Sqlite).is_empty());
    }

    #[test]
    fn semicolons_in_texts_and_comments() {
        for kind in [Kind::Oracle, Kind::Postgres, Kind::Sqlite] {
            let text = "select ';', 'it''s;', \"a;b\" -- x;\n, 2 /* ; */ from t; select 2";
            assert_eq!(sql(text, kind).len(), 2, "{kind:?}");
        }
    }

    #[test]
    fn postgres_quotes() {
        assert_eq!(sql("do $$ begin a; end $$; select $x$ $$ ; $x$; select 1", Kind::Postgres).len(), 3);
        assert_eq!(sql(r"select e'\';'; select '\'; select 1", Kind::Postgres).len(), 3);
        assert_eq!(sql("select /* a /* ; */ ; */ 1; select 2", Kind::Postgres).len(), 2);
        assert_eq!(sql("select a$b, $1; select 2", Kind::Postgres).len(), 2);
    }

    #[test]
    fn oracle_blocks_end_at_a_slash() {
        let text = "begin\n  null;\nend;\n/\nselect 4 / 2 from dual;\ncreate or replace package body p as\n x int;\nend;\n/\ncreate table t (a int);";
        let found = sql(text, Kind::Oracle);
        assert_eq!(found.len(), 4);
        assert_eq!(found[0], "begin\n  null;\nend;");
        assert_eq!(found[1], "select 4 / 2 from dual");
        assert_eq!(sql("select q'[it's; ok]' from dual; select 1 from dual", Kind::Oracle).len(), 2);
    }

    #[test]
    fn bodies_that_end_with_end() {
        let text = "create trigger t after insert on a begin update a set x = case when 1 then 2 end; delete from b; end; select 1";
        assert_eq!(sql(text, Kind::Sqlite).len(), 2);
        let text = "create function f() returns int begin atomic select 1; select 2; end; select 1";
        assert_eq!(sql(text, Kind::Postgres).len(), 2);
        assert_eq!(sql("begin; insert into a values (1); end; select 1", Kind::Sqlite).len(), 4);
    }

    #[test]
    fn positions_are_utf16() {
        let found = split("select '😀é'; select 2", Kind::Sqlite);
        assert_eq!((found[0].start, found[0].end), (0, 12));
        assert_eq!((found[1].start, found[1].end), (14, 22));
    }

    #[test]
    fn risks() {
        let all = Some(Risk::AllRows);
        let cases = [
            ("update t set a = 1", all),
            ("UPDATE t SET a = 1 WHERE id = 2", None),
            ("update t set a = (select b from c where d = 1)", all),
            ("delete from t -- where id = 1", all),
            ("delete from t where note = 'x'", None),
            ("delete from \"where\"", all),
            ("with d as (delete from t returning id) select * from d where id = 1", all),
            ("with d as (delete from t where id = 1 returning id) select * from d", None),
            ("select * from t for update", None),
            ("insert into t values (1) on conflict (id) do update set a = 1", None),
            ("explain update t set a = 1", None),
            ("explain analyze update t set a = 1", all),
            ("truncate table t", all),
            ("drop table t", Some(Risk::Structure)),
            ("create index i on t (a)", Some(Risk::Structure)),
            ("select 'drop table t; delete from t'", None),
        ];
        for (sql, expected) in cases {
            assert_eq!(risk(sql, Kind::Postgres), expected, "{sql}");
        }
        assert_eq!(risk("begin delete from t; delete from u where a = 1; end;", Kind::Oracle), all);
        assert_eq!(risk("begin if x then update t set a = 1; end if; end;", Kind::Oracle), all);
        assert_eq!(risk("alter session set current_schema = x", Kind::Oracle), None);
        assert_eq!(risk("begin", Kind::Postgres), None);
    }

    #[test]
    fn reading() {
        for sql in ["select 1", "(select 1) union select 2", "/* x */ with a as (select 1) select * from a"] {
            assert!(only_reads(sql, Kind::Oracle), "{sql}");
        }
        for sql in ["insert into t values (1)", "begin null; end;", "set x = 1", "call f()", "drop table t", "commit", "explain plan for select 1 from dual"] {
            assert!(!only_reads(sql, Kind::Oracle), "{sql}");
        }
        assert!(only_reads("show search_path", Kind::Postgres) && !only_reads("do $$ begin end $$", Kind::Postgres));
        assert!(only_reads("pragma table_info(t)", Kind::Sqlite) && !only_reads("attach 'x' as y", Kind::Sqlite));
    }

    #[test]
    fn mysql() {
        let kind = Kind::Mysql;
        assert_eq!(sql(r"select 'it\'s;', `a;b` # x;
, 1--1 -- ;
; select 2", kind).len(), 2);
        let body = "create procedure p(a int)\nbegin\n  if a > 1 then select 1; end if;\n  while a do set a = case a when 1 then 0 end; end while;\n  case a when 1 then select 2; end case;\n  begin select 3; end;\nend";
        assert_eq!(sql(&format!("{body};\nselect 1"), kind), [body, "select 1"]);
        let text = format!("drop procedure p;\nDELIMITER $$\n{body}$$\ncreate function f() returns int return 1 $$\ndelimiter ;\nselect 1;select 2");
        let found = sql(&text, kind);
        assert_eq!(found.len(), 5, "{found:?}");
        assert_eq!((found[1].as_str(), found[4].as_str()), (body, "select 2"));
        assert_eq!(sql("delimiter //\nselect 1; select 2//\nselect 3//", kind), ["select 1; select 2", "select 3"]);
        // Code in a comment runs
        assert_eq!(risk("/*!50000 delete from t */", kind), Some(Risk::AllRows));
        assert!(!only_reads("/*!50000 delete */ from t", kind));
        assert!(!only_reads("select * from t /*! into outfile 'x' */", kind));
        assert!(only_reads("show tables", kind) && only_reads("desc t", kind) && !only_reads("analyze delete from t", kind));
        assert_eq!(risk("analyze delete from t", kind), Some(Risk::AllRows));
        assert_eq!(risk("update a join b using (id) set a.x = 1 where b.y = 2", kind), None);
        assert_eq!(risk("insert into t values (1) on duplicate key update a = 1", kind), None);
    }

    #[test]
    fn statements_that_read() {
        let reads = |sql| split(sql, Kind::Postgres)[0].reads;
        assert!(reads("select 1") && !reads("with d as (delete from t where id = 1 returning id) select * from d"));
        assert!(!reads("update t set a = 1 where id = 2"));
    }

    #[test]
    fn unfinished_text() {
        for text in ["select 'abc", "select /* x", "select $$ x", "/", "$", "q'", "e'", "select [a", "delimiter", "delimiter $$\nend$", "/*!", "`", "'\\"] {
            for kind in [Kind::Mysql, Kind::Oracle, Kind::Postgres, Kind::Sqlite] {
                split(text, kind);
                only_reads(text, kind);
            }
        }
    }
}
