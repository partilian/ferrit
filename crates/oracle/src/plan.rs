//! Oracle may decide between two joins while a statement runs. Such a plan lists the steps of
//! both, and a map in its XML says which of them count and how these hang together.

use ferrit_driver::plan::Node;

/// A step of the map: its number in the list, its number and parent among the active steps.
#[derive(Debug, PartialEq)]
pub struct Step {
    listed: i64,
    number: i64,
    parent: i64,
    skipped: bool,
}

/// The map in the column OTHER_XML; empty if the plan is an ordinary one.
pub fn active(xml: &str) -> Vec<Step> {
    let Some((_, map)) = xml.split_once("<display_map>") else { return Vec::new() };
    let map = map.split("</display_map>").next().unwrap_or_default();
    let read = |row: &str| {
        let value = |name: &str| row.split_once(&format!(" {name}=\""))?.1.split('"').next()?.parse::<i64>().ok();
        Some(Step { listed: value("op")?, number: value("dis")?, parent: value("par")?, skipped: value("skp")? != 0 })
    };
    map.split("<row").skip(1).filter_map(read).collect()
}

/// Leaves out the steps that Oracle has decided against.
pub fn only_active(rows: Vec<(i64, Option<i64>, Node)>, map: &[Step]) -> Vec<(i64, Option<i64>, Node)> {
    let place = |(id, parent, node)| match map.iter().find(|step| step.listed == id) {
        Some(step) if step.skipped => None,
        Some(step) => Some((step.number, Some(step.parent), node)),
        None => Some((id, parent, node)),
    };
    rows.into_iter().filter_map(place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrit_driver::plan::tree;

    #[test]
    fn steps_that_were_decided_against() {
        let xml = r#"<other_xml><info type="x">1</info><display_map><row op="1" dis="1" par="0" prt="0" dep="1" skp="0"/><row op="2" dis="1" par="1" prt="0" dep="1" skp="1"/><row op="3" dis="2" par="1" prt="0" dep="2" skp="0"/><row op="4" dis="2" par="2" prt="0" dep="2" skp="1"/><row op="5" dis="3" par="2" prt="0" dep="3" skp="0"/><row op="6" dis="3" par="1" prt="0" dep="2" skp="1"/></display_map></other_xml>"#;
        let node = |title: &str| Node { title: title.into(), ..Node::default() };
        let rows = [("select", None), ("sort", Some(0)), ("hash", Some(1)), ("loops", Some(2)), ("collector", Some(3)), ("scan", Some(4)), ("full", Some(2))];
        let rows: Vec<_> = rows.into_iter().enumerate().map(|(i, (title, parent))| (i as i64, parent, node(title))).collect();
        let roots = tree(only_active(rows.clone(), &active(xml)));
        let mut at = &roots;
        for title in ["select", "sort", "loops", "scan"] {
            assert_eq!(at.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), [title]);
            at = &at[0].children;
        }
        assert!(at.is_empty());
        assert_eq!(only_active(rows, &active("<other_xml></other_xml>")).len(), 7);
    }
}
