//! Reads which column of which table each value of a simple query is. Only for Oracle,
//! which does not tell. Whatever is not surely simple counts as computed.

use crate::script::{Scanner, Token};
use crate::Kind;

/// What a query reads, if that is the rows of one table.
#[derive(Debug, PartialEq, Eq)]
pub struct Selection {
    pub schema: Option<String>,
    pub table: String,
    items: Vec<Item>,
}

#[derive(Debug, PartialEq, Eq)]
enum Item {
    /// All columns of the table.
    All,
    /// A column, and its name in the result.
    Column(String, String),
    Computed,
}

/// A name, or a sign as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Name { name: String, quoted: bool },
    Sign(String),
}

impl Part {
    fn is(&self, word: &str) -> bool {
        match self {
            Part::Name { name, quoted } => !quoted && name.eq_ignore_ascii_case(word),
            Part::Sign(sign) => sign == word,
        }
    }

    fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|word| self.is(word))
    }

    fn name(&self) -> Option<String> {
        match self {
            Part::Name { name, .. } => Some(name.clone()),
            Part::Sign(_) => None,
        }
    }
}

/// The parts outside of parentheses. What is inside of them becomes the sign "()".
fn parts(sql: &str) -> Option<Vec<Part>> {
    let mut scanner = Scanner::new(sql, Kind::Oracle);
    let mut parts = Vec::new();
    let mut depth = 0usize;
    while let Some((token, start)) = scanner.next() {
        let text = &sql[start..scanner.at];
        match text {
            "(" => {
                if depth == 0 {
                    parts.push(Part::Sign("()".into()));
                }
                depth += 1;
            }
            ")" => depth = depth.checked_sub(1)?,
            _ if depth > 0 => {}
            _ => parts.push(match token {
                Token::Word => Part::Name { name: text.to_uppercase(), quoted: false },
                Token::Text => match text.strip_prefix('"').and_then(|text| text.strip_suffix('"')) {
                    Some(name) => Part::Name { name: name.into(), quoted: true },
                    None => Part::Sign("'".into()),
                },
                _ => Part::Sign(text.into()),
            }),
        }
    }
    (depth == 0).then_some(parts)
}

/// `a`, `a.b` or `a.b.c` at the start, and how many parts that takes.
fn path(parts: &[Part]) -> Option<(Vec<String>, usize)> {
    let mut names = vec![parts.first()?.name()?];
    let mut length = 1;
    while parts.get(length).is_some_and(|part| part.is(".")) {
        let Some(name) = parts.get(length + 1).and_then(Part::name) else { break };
        names.push(name);
        length += 2;
    }
    Some((names, length))
}

impl Selection {
    pub fn read(sql: &str) -> Option<Self> {
        // After the table there may be conditions and an order, but nothing that joins or groups
        const AFTER: [&str; 7] = ["where", "order", "fetch", "offset", "for", "start", "connect"];
        const NEVER: [&str; 9] = ["union", "intersect", "minus", "except", "group", "having", "model", "qualify", "into"];
        let parts = parts(sql)?;
        if !parts.first()?.is("select") || parts.iter().any(|part| part.is_any(&NEVER)) {
            return None;
        }
        let from = parts.iter().position(|part| part.is("from"))?;
        let (list, rest) = (&parts[1..from], &parts[from + 1..]);
        if list.first()?.is_any(&["distinct", "unique", "all"]) {
            return None;
        }
        let (mut names, length) = path(rest)?;
        let table = names.pop()?;
        let schema = names.pop();
        if !names.is_empty() {
            return None;
        }
        let mut rest = &rest[length..];
        let mut alias = None;
        if let Some(name) = rest.first().filter(|part| !part.is_any(&AFTER)) {
            alias = Some(name.name()?);
            rest = &rest[1..];
        }
        if rest.first().is_some_and(|part| !part.is_any(&AFTER)) {
            return None;
        }

        // With an alias the name of the table means nothing any more
        let ours = |path: &[String]| match path {
            [] => true,
            [name] => name == alias.as_ref().unwrap_or(&table),
            [owner, name] => alias.is_none() && schema.as_ref() == Some(owner) && *name == table,
            _ => false,
        };
        let item = |parts: &[Part]| {
            if parts.len() == 1 && parts[0].is("*") {
                return Item::All;
            }
            let Some((mut names, length)) = path(parts) else { return Item::Computed };
            let rest = &parts[length..];
            if let [dot, star] = rest && dot.is(".") && star.is("*") {
                return if ours(&names) { Item::All } else { Item::Computed };
            }
            let Some(column) = names.pop() else { return Item::Computed };
            let shown = match rest {
                [] => Some(column.clone()),
                [name] => name.name(),
                [word, name] if word.is("as") => name.name(),
                _ => None,
            };
            match shown {
                Some(shown) if ours(&names) => Item::Column(column, shown),
                _ => Item::Computed,
            }
        };
        let items: Vec<Item> = list.split(|part| part.is(",")).map(item).collect();
        Some(Self { schema, table, items })
    }

    /// The column of the table behind each column of the result, whose names the server tells.
    pub fn columns(&self, result: &[&str]) -> Vec<Option<String>> {
        let nothing = vec![None; result.len()];
        let stars = self.items.iter().filter(|item| **item == Item::All).count();
        let others = self.items.len() - stars;
        // Every star stands for all columns, so all are equally long
        let Some(under_stars) = result.len().checked_sub(others) else { return nothing };
        if stars == 0 && under_stars != 0 || stars > 0 && under_stars % stars != 0 {
            return nothing;
        }
        let mut columns = Vec::new();
        for item in &self.items {
            match item {
                Item::All => {
                    let star = &result[columns.len()..columns.len() + under_stars / stars];
                    columns.extend(star.iter().map(|name| Some(name.to_string())));
                }
                Item::Column(column, shown) => {
                    // The text was understood wrongly
                    if result[columns.len()] != shown {
                        return nothing;
                    }
                    columns.push(Some(column.clone()));
                }
                Item::Computed => columns.push(None),
            }
        }
        columns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(sql: &str, result: &str) -> Option<String> {
        let selection = Selection::read(sql)?;
        let result: Vec<_> = result.split_whitespace().collect();
        let columns: Vec<_> = selection.columns(&result).into_iter().map(|c| c.unwrap_or("-".into())).collect();
        Some(format!("{}{}: {}", selection.schema.map(|s| s + ".").unwrap_or_default(), selection.table, columns.join(" ")))
    }

    #[test]
    fn simple_queries() {
        for (sql, result, expected) in [
            ("select * from t", "A B", "T: A B"),
            ("Select /* , from x */ a, \"b c\", t.d as e, hr.t.f g FROM hr.T where a in (select x from y group by x)", "A b_c E G", "HR.T: - - - -"),
            ("Select /* , from x */ a, t.d as e, hr.t.f g FROM hr.T where a in (select x from y group by x)", "A E G", "HR.T: A D F"),
            ("select x.*, x.a as again, a + 1, f(a, b) n, 'from' s from \"Odd\" x order by 1", "A B AGAIN A+1 N S", "Odd: A B A - - -"),
            ("select x.*, rowid, x.* from t x for update", "A B ROWID A B", "T: A B ROWID A B"),
            // The alias hides the table, and what looks like a column may be a part of an object
            ("select t.a, u.b, c.d from t u", "A B D", "T: - B -"),
            ("select 1.5, -a, a b from t fetch first 5 rows only", "1.5 -A B", "T: - - A"),
            ("select (select max(a) from u) m, case when a = 1 then b end c, a from t", "M C A", "T: - - A"),
        ] {
            assert_eq!(read(sql, result).as_deref(), Some(expected), "{sql}");
        }
    }

    #[test]
    fn what_is_not_simple() {
        for sql in [
            "select a from t, u", "select a from t join u on 1 = 1", "select a from t x left join u on 1 = 1", "select a from t natural join u",
            "select a from t union select a from u", "select a from t group by a", "select distinct a from t", "select a from (select a from t)",
            "select a from t@far", "select a from t as of timestamp sysdate - 1", "select a from t partition (p)", "select a from t sample (10)",
            "select * from t pivot (sum(a) for b in (1))", "select * from table(f)", "select * from f(1)", "with t as (select 1 a from dual) select a from t",
            "update t set a = 1", "select a from", "select a", "select a from t cross apply u", "(select a from t)", "select a from t where a = 1 union all select 2 from u", "",
        ] {
            assert_eq!(Selection::read(sql), None, "{sql}");
        }
        // The server saw something else than this module
        assert_eq!(read("select a, b from t", "A X").as_deref(), Some("T: - -"));
        assert_eq!(read("select a, b from t", "A B C").as_deref(), Some("T: - - -"));
    }
}
