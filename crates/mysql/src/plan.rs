use anyhow::{Context, Result};
use ferrit_driver::plan::{Node, tree};
use serde_json::{Map, Value};

/// Reads the text of EXPLAIN FORMAT=TREE and EXPLAIN ANALYZE. The depth of a step is its indentation.
pub fn from_tree(text: &str) -> Vec<Node> {
    let mut rows: Vec<(usize, Option<usize>, Node)> = Vec::new();
    let mut path: Vec<(usize, usize)> = Vec::new();
    for line in text.lines() {
        let step = line.trim_start();
        let Some(step) = step.strip_prefix("-> ") else {
            // A condition with a line break in a text
            if let Some((.., node)) = rows.last_mut() {
                node.title.push_str(&format!(" {step}"));
            }
            continue;
        };
        let depth = line.len() - line.trim_start().len();
        while path.last().is_some_and(|&(other, _)| other >= depth) {
            path.pop();
        }
        let id = rows.len();
        rows.push((id, path.last().map(|&(_, id)| id), step_of(step)));
        path.push((depth, id));
    }
    tree(rows)
}

fn step_of(step: &str) -> Node {
    let step = step.trim_end();
    let expected = step.rfind("(cost=").or_else(|| step.rfind("(rows="));
    let actual = step.rfind("(actual time=").or_else(|| step.rfind("(never executed)"));
    let end = expected.into_iter().chain(actual).min().unwrap_or(step.len());
    let mut node = Node { title: step[..end].trim_end().to_string(), ..Node::default() };
    // `name=1.5..2.5` in the brackets that start at a position, the last number counts
    let number = |at: Option<usize>, name: &str| -> Option<f64> {
        let inside = step[at?..].split(')').next()?;
        let value = inside.split([' ', '(']).find_map(|part| part.strip_prefix(name))?;
        value.rsplit("..").next()?.parse().ok()
    };
    node.cost = number(expected, "cost=");
    node.rows = number(expected, "rows=");
    if let Some(at) = actual {
        let loops = number(actual, "loops=").unwrap_or(0.0);
        node.actual_rows = Some(number(actual, "rows=").unwrap_or(0.0) * loops);
        node.ms = Some(number(actual, "time=").unwrap_or(0.0) * loops);
        node.rows = node.rows.map(|rows| rows * loops);
        if step[at..].starts_with("(never") {
            node.notes.push(("Runs".into(), "never".into()));
        } else if loops != 1.0 {
            node.notes.push(("Runs".into(), loops.to_string()));
        }
    }
    node
}

/// Reads the JSON of MySQL and MariaDB. Both nest the steps, but under other names, so
/// this shows what is there: objects are steps and everything else describes them.
pub fn from_json(text: &str) -> Result<(Vec<Node>, Vec<(String, String)>)> {
    let value: Value = serde_json::from_str(text).context("the plan is not readable")?;
    let object = value.as_object().context("the plan is not readable")?;
    let (nodes, notes) = steps(object);
    // Such as the time for finding the plan
    Ok((nodes, notes))
}

fn title(name: &str) -> String {
    // MariaDB begins the names of measured values like this
    let text = name.strip_prefix("r_").map_or(name.to_string(), |name| format!("actual_{name}")).replace('_', " ");
    let mut letters = text.chars();
    letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok())
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(list) => list.iter().map(plain).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// The steps in an object and the notes about the object itself.
fn steps(object: &Map<String, Value>) -> (Vec<Node>, Vec<(String, String)>) {
    let mut nodes = Vec::new();
    let mut notes = Vec::new();
    for (name, value) in object {
        match value {
            // They describe the step around them and are none themselves
            Value::Object(inner) if matches!(name.as_str(), "cost_info" | "r_engine_stats" | "query_optimization") => {
                let of = if name == "query_optimization" { "Optimization, " } else { "" };
                notes.extend(inner.iter().map(|(name, value)| (format!("{of}{}", title(name)), plain(value))));
            }
            Value::Object(inner) => nodes.push(node(name, inner)),
            Value::Array(list) if list.iter().any(Value::is_object) => {
                let children = list.iter().filter_map(Value::as_object).flat_map(|inner| match steps(inner) {
                    // `{"table": {...}}` is only a wrapper
                    (nodes, notes) if notes.is_empty() => nodes,
                    _ => vec![node(name, inner)],
                });
                let children: Vec<Node> = children.collect();
                nodes.push(Node { title: title(name), cost: sum(&children, |n| n.cost), ms: sum(&children, |n| n.ms), children, ..Node::default() });
            }
            other => notes.push((title(name), plain(other))),
        }
    }
    (nodes, notes)
}

fn sum(nodes: &[Node], value: impl Fn(&Node) -> Option<f64>) -> Option<f64> {
    nodes.iter().filter_map(value).reduce(|a, b| a + b)
}

/// What a step takes alone, together with the steps below it.
fn whole(own: Option<f64>, below: Option<f64>) -> Option<f64> {
    match (own, below) {
        (None, None) => None,
        (own, below) => Some(own.unwrap_or(0.0) + below.unwrap_or(0.0)),
    }
}

fn node(name: &str, object: &Map<String, Value>) -> Node {
    let (children, notes) = steps(object);
    let get = |name: &str| object.get(name).and_then(number);
    let costs = object.get("cost_info").and_then(Value::as_object);
    let cost = |name: &str| costs.and_then(|c| c.get(name)).and_then(number);
    let own_cost = get("cost").or_else(|| cost("read_cost").map(|read| read + cost("eval_cost").unwrap_or(0.0)));
    // Only a query as a whole has numbers that include everything below
    let (cost, ms_below) = if name == "query_block" {
        (own_cost.or_else(|| cost("query_cost")).or_else(|| sum(&children, |n| n.cost)), None)
    } else {
        (whole(own_cost, sum(&children, |n| n.cost)), sum(&children, |n| n.ms))
    };
    let loops = get("r_loops");
    let time = match (get("r_table_time_ms"), get("r_other_time_ms")) {
        (None, None) => get("r_total_time_ms"),
        (table, other) => Some(table.unwrap_or(0.0) + other.unwrap_or(0.0)),
    };
    let text = |name: &str| object.get(name).and_then(Value::as_str);
    let title = match (name, text("table_name")) {
        ("table", Some(table)) => {
            let access = match text("access_type").unwrap_or("") {
                "ALL" => "Full scan",
                "index" => "Full index scan",
                "range" => "Index range scan",
                "ref" | "eq_ref" | "ref_or_null" => "Index lookup",
                "const" | "system" => "Single row",
                other => other,
            };
            let key = text("key").map(|key| format!(" using {key}")).unwrap_or_default();
            format!("{access} on {table}{key}").trim().to_string()
        }
        _ => title(name),
    };
    Node {
        title,
        rows: get("rows").or_else(|| get("rows_produced_per_join")).map(|rows| rows * loops.unwrap_or(1.0)),
        cost,
        actual_rows: get("r_rows").map(|rows| rows * loops.unwrap_or(1.0)),
        ms: whole(time, ms_below),
        notes,
        children,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_of_mysql() {
        let text = "-> Nested loop inner join  (cost=4.95 rows=9) (actual time=0.153..0.200 rows=9 loops=1)\n    -> Filter: (t2.c2 = 'a (b)')  (cost=0.35..1.40 rows=3) (actual time=0.05..0.06 rows=3 loops=1)\n        -> Table scan on t2  (cost=1.40 rows=1.2e+3) (actual time=0.04..0.05 rows=4 loops=1)\n    -> Index lookup on t1 using c1 (c1=t2.c1)  (cost=0.35 rows=2) (actual time=0.01..0.02 rows=3 loops=3)\n    -> Hash  (never executed)\n";
        let nodes = from_tree(text);
        let join = &nodes[0];
        assert_eq!((join.title.as_str(), join.children.len()), ("Nested loop inner join", 3));
        assert_eq!((join.cost, join.rows, join.actual_rows, join.ms), (Some(4.95), Some(9.0), Some(9.0), Some(0.2)));
        assert_eq!((join.children[0].title.as_str(), join.children[0].cost), ("Filter: (t2.c2 = 'a (b)')", Some(1.4)));
        assert_eq!(join.children[0].children[0].rows, Some(1200.0));
        let lookup = &join.children[1];
        assert_eq!((lookup.title.as_str(), lookup.rows, lookup.actual_rows), ("Index lookup on t1 using c1 (c1=t2.c1)", Some(6.0), Some(9.0)));
        assert!((lookup.ms.unwrap() - 0.06).abs() < 1e-9);
        assert_eq!((join.children[2].title.as_str(), join.children[2].ms), ("Hash", Some(0.0)));
        let one = from_tree("-> Rows fetched before execution  (cost=0..0 rows=1)");
        assert_eq!((one[0].rows, one[0].actual_rows), (Some(1.0), None));
    }

    #[test]
    fn json_of_mysql() {
        let text = r#"{"query_block": {"select_id": 1, "cost_info": {"query_cost": "2.40"}, "ordering_operation": {"using_filesort": true,
            "nested_loop": [{"table": {"table_name": "a", "access_type": "ALL", "rows_examined_per_scan": 4, "rows_produced_per_join": 4,
            "cost_info": {"read_cost": "0.25", "eval_cost": "0.40", "prefix_cost": "0.65"}, "used_columns": ["id", "x"]}},
            {"table": {"table_name": "b", "access_type": "eq_ref", "key": "PRIMARY", "attached_condition": "(b.x > 1)"}}]}}}"#;
        let (nodes, _) = from_json(text).unwrap();
        assert_eq!((nodes[0].title.as_str(), nodes[0].cost), ("Query block", Some(2.4)));
        let tables = &nodes[0].children[0].children[0].children;
        assert_eq!(tables.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Full scan on a", "Index lookup on b using PRIMARY"]);
        assert_eq!((tables[0].rows, tables[0].cost), (Some(4.0), Some(0.65)));
        assert!(tables[0].notes.contains(&("Used columns".into(), "id, x".into())));
    }

    #[test]
    fn json_of_mariadb() {
        let text = r#"{"query_block": {"select_id": 1, "r_loops": 1, "r_total_time_ms": 0.5, "nested_loop": [{"table": {"table_name": "t",
            "access_type": "ALL", "r_loops": 2, "rows": 100, "r_rows": 50, "r_table_time_ms": 0.2, "r_other_time_ms": 0.1, "filtered": 100, "r_engine_stats": {"r_pages_accessed": 3}}}]}, "query_optimization": {"r_total_time_ms": 0.1}}"#;
        let (nodes, _) = from_json(text).unwrap();
        let table = &nodes[0].children[0].children[0];
        assert_eq!((nodes[0].ms, table.rows, table.actual_rows), (Some(0.5), Some(200.0), Some(100.0)));
        // The loop has no time of its own, only that of its table
        assert_eq!(nodes[0].children[0].ms, table.ms);
        assert!(table.children.is_empty() && table.notes.contains(&("Actual pages accessed".into(), "3".into())));
        assert!(nodes.len() == 1);
        assert!((table.ms.unwrap() - 0.3).abs() < 1e-9);
    }
}
