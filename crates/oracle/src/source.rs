//! The beginning of a PL/SQL source: what it creates and under which name.

use ferrit_driver::{Kind, quote, script::split};

#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    /// As Oracle calls it, for example PACKAGE BODY.
    pub kind: String,
    pub owner: Option<String>,
    pub name: String,
    /// Where the name starts in the text.
    pub at: usize,
}

/// One word or quoted name at a position, after spaces and comments, with its place.
fn token(text: &str, mut at: usize) -> Option<(usize, usize)> {
    loop {
        let rest = &text[at..];
        let spaces = rest.len() - rest.trim_start().len();
        at += spaces;
        let rest = &text[at..];
        let comment = if rest.starts_with("--") {
            rest.find('\n')
        } else if rest.starts_with("/*") {
            rest.find("*/").map(|i| i + 2)
        } else {
            break;
        };
        at += comment?;
    }
    let rest = &text[at..];
    let first = rest.chars().next()?;
    let length = if first == '"' {
        rest[1..].find('"')? + 2
    } else {
        rest.find(|c: char| !(c.is_alphanumeric() || "_$#".contains(c))).unwrap_or(rest.len()).max(first.len_utf8())
    };
    Some((at, at + length))
}

/// Reads `[CREATE [OR REPLACE] [EDITIONABLE]] PROCEDURE owner.name ...`.
pub fn header(text: &str) -> Option<Header> {
    let mut at = 0;
    let mut kind = String::new();
    let name = |(from, to): (usize, usize)| match text[from..to].strip_prefix('"') {
        Some(quoted) => quoted.trim_end_matches('"').to_string(),
        None => text[from..to].to_uppercase(),
    };
    loop {
        let (from, to) = token(text, at)?;
        let word = text[from..to].to_ascii_uppercase();
        at = to;
        match word.as_str() {
            "CREATE" | "OR" | "REPLACE" | "EDITIONABLE" | "NONEDITIONABLE" | "IF" | "NOT" | "EXISTS" if kind.is_empty() => {}
            "PROCEDURE" | "FUNCTION" | "PACKAGE" | "TRIGGER" | "TYPE" if kind.is_empty() => kind = word,
            "BODY" if matches!(kind.as_str(), "PACKAGE" | "TYPE") => kind.push_str(" BODY"),
            _ if kind.is_empty() => return None,
            _ => {
                let first = name((from, to));
                let second = token(text, to).filter(|&(a, b)| &text[a..b] == ".").and_then(|(_, b)| token(text, b));
                return Some(match second {
                    Some(second) => Header { kind, owner: Some(first), name: name(second), at: from },
                    None => Header { kind, owner: None, name: first, at: from },
                });
            }
        }
    }
}

/// A text from ALL_SOURCE as a statement. It names the owner, so that it cannot end up
/// in the schema one happens to work in.
pub fn statement(source: &str, owner: &str) -> String {
    let source = source.trim_end();
    let source = match header(source) {
        Some(found) if found.owner.is_none() => format!("{}{}.{}", &source[..found.at], quote(owner), &source[found.at..]),
        _ => source.to_string(),
    };
    format!("CREATE OR REPLACE {source}\n/\n")
}

/// Whether the text is one single statement for the server.
pub fn is_single(sql: &str) -> bool {
    split(sql, Kind::Oracle).len() == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let read = |text: &str| header(text).map(|h| (h.kind, h.owner, h.name));
        let expected = |kind: &str, owner: Option<&str>, name: &str| Some((kind.to_string(), owner.map(String::from), name.to_string()));
        assert_eq!(read("create or replace procedure p (a int) is begin null; end;"), expected("PROCEDURE", None, "P"));
        assert_eq!(read("CREATE OR REPLACE EDITIONABLE PACKAGE BODY \"Hr\" . pay as"), expected("PACKAGE BODY", Some("Hr"), "PAY"));
        assert_eq!(read("package /* body */ pay is end;"), expected("PACKAGE", None, "PAY"));
        assert_eq!(read("create function -- body\n f return int"), expected("FUNCTION", None, "F"));
        assert_eq!(read("create table t (a int)"), None);
        assert_eq!(read("create or replace package"), None);
        assert_eq!(read("create /* never closed"), None);
    }

    #[test]
    fn sources() {
        assert_eq!(statement("PROCEDURE  p is\nbegin null; end;\n", "HR"), "CREATE OR REPLACE PROCEDURE  \"HR\".p is\nbegin null; end;\n/\n");
        assert_eq!(statement("package body HR.p as end;", "HR"), "CREATE OR REPLACE package body HR.p as end;\n/\n");
        assert_eq!(split(&(statement("package p as x int; end;", "HR") + &statement("package body p as end;", "HR")), Kind::Oracle).len(), 2);
    }
}
