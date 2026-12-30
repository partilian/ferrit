use anyhow::{Context, Result};
use ferrit_driver::plan::{Node, Plan};
use serde_json::Value;

/// Reads the answer of EXPLAIN (FORMAT JSON).
pub fn read(text: String, measured: bool) -> Result<Plan> {
    let json: Value = serde_json::from_str(&text).context("the plan is not readable")?;
    let statement = json.get(0).context("the server returned no plan")?;
    let mut notes = Vec::new();
    for name in ["Planning Time", "Execution Time"] {
        if let Some(ms) = statement[name].as_f64() {
            notes.push((name.to_string(), format!("{ms:.3} ms")));
        }
    }
    for trigger in statement["Triggers"].as_array().into_iter().flatten() {
        let name = trigger["Trigger Name"].as_str().unwrap_or("");
        notes.push((format!("Trigger {name}"), format!("{} ms, {} calls", trigger["Time"], trigger["Calls"])));
    }
    // A rule may turn one statement into several
    let nodes = json.as_array().into_iter().flatten().filter_map(|s| s.get("Plan")).map(node).collect();
    Ok(Plan { nodes, text, measured, notes })
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(list) => list.iter().map(plain).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn title(plan: &Value) -> String {
    let text = |name: &str| plan[name].as_str();
    let kind = text("Node Type").unwrap_or("Step");
    let mut title = match kind {
        "ModifyTable" => text("Operation").unwrap_or(kind).to_string(),
        "Aggregate" => match text("Strategy") {
            Some("Hashed") => "Hash Aggregate".into(),
            Some("Sorted") => "Group Aggregate".into(),
            Some("Mixed") => "Mixed Aggregate".into(),
            _ => kind.into(),
        },
        "Hash Join" | "Merge Join" | "Nested Loop" => match text("Join Type") {
            Some("Inner") | None => kind.to_string(),
            Some(join) if kind == "Nested Loop" => format!("Nested Loop {join} Join"),
            Some(join) => kind.replace("Join", &format!("{join} Join")),
        },
        _ => kind.to_string(),
    };
    if plan["Parallel Aware"] == true {
        title.insert_str(0, "Parallel ");
    }
    if let Some(index) = text("Index Name") {
        title.push_str(&format!(" using {index}"));
    }
    let object = text("Relation Name").or(text("CTE Name")).or(text("Function Name")).or(text("Subplan Name"));
    if let Some(object) = object {
        title.push_str(&format!(" on {object}"));
        if let Some(alias) = text("Alias").filter(|alias| *alias != object) {
            title.push_str(&format!(" {alias}"));
        }
    }
    title
}

fn node(plan: &Value) -> Node {
    const SHOWN: [&str; 26] = [
        "Node Type", "Operation", "Strategy", "Join Type", "Parallel Aware", "Async Capable", "Index Name", "Relation Name",
        "CTE Name", "Function Name", "Alias", "Plans", "Startup Cost", "Total Cost", "Plan Rows", "Actual Rows",
        "Actual Startup Time", "Actual Total Time", "Actual Loops", "Parent Relationship", "Workers", "Partial Mode",
        "Scan Direction", "Inner Unique", "Disabled", "Schema",
    ];
    let number = |name: &str| plan[name].as_f64();
    let loops = number("Actual Loops");
    let all = |value: Option<f64>| value.map(|value| value * loops.unwrap_or(1.0));
    let mut notes = Vec::new();
    match loops {
        Some(0.0) => notes.push(("Runs".into(), "never".into())),
        Some(loops) if loops != 1.0 => notes.push(("Runs".into(), loops.to_string())),
        _ => {}
    }
    if plan["Disabled"] == true {
        notes.push(("Disabled".into(), "by a setting, there was no other way".into()));
    }
    for (name, value) in plan.as_object().into_iter().flatten() {
        // Most counters are zero
        if !SHOWN.contains(&name.as_str()) && value.as_f64() != Some(0.0) && !value.is_object() {
            notes.push((name.clone(), plain(value)));
        }
    }
    Node {
        title: title(plan),
        rows: all(number("Plan Rows")),
        cost: number("Total Cost"),
        actual_rows: all(number("Actual Rows")),
        ms: all(number("Actual Total Time")),
        notes,
        children: plan["Plans"].as_array().into_iter().flatten().map(node).collect(),
    }
}
