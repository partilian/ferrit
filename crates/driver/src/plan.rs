//! The plan of a statement as a tree, in the same shape for every database.

use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Plan {
    pub nodes: Vec<Node>,
    /// The plan as the database writes it.
    pub text: String,
    pub measured: bool,
    /// About the whole statement, such as the time for planning.
    pub notes: Vec<(String, String)>,
}

/// One step. Rows and time are those of all its runs together.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Node {
    pub title: String,
    /// Expected number of rows.
    pub rows: Option<f64>,
    /// Expected cost including the steps below.
    pub cost: Option<f64>,
    pub actual_rows: Option<f64>,
    /// Milliseconds including the steps below.
    pub ms: Option<f64>,
    pub notes: Vec<(String, String)>,
    pub children: Vec<Node>,
}

/// Builds a tree from rows of id, parent and step. A parent comes before its children.
pub fn tree<T: PartialEq>(rows: Vec<(T, Option<T>, Node)>) -> Vec<Node> {
    let parents: Vec<Option<usize>> = rows
        .iter()
        .enumerate()
        .map(|(i, (_, parent, _))| parent.as_ref().and_then(|p| rows[..i].iter().rposition(|(id, ..)| id == p)))
        .collect();
    let mut nodes: Vec<Option<Node>> = rows.into_iter().map(|(.., node)| Some(node)).collect();
    let mut roots = Vec::new();
    // From the end, so that a node has all its children when it moves to its parent
    for i in (0..nodes.len()).rev() {
        let Some(mut node) = nodes[i].take() else { continue };
        node.children.reverse();
        match parents[i].and_then(|p| nodes[p].as_mut()) {
            Some(parent) => parent.children.push(node),
            None => roots.push(node),
        }
    }
    roots.reverse();
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_keeps_the_order() {
        let node = |title: &str| Node { title: title.into(), ..Node::default() };
        let rows = vec![(1, None, node("a")), (2, Some(1), node("b")), (3, Some(2), node("c")), (4, Some(1), node("d")), (5, Some(9), node("e"))];
        let roots = tree(rows);
        let titles = |nodes: &[Node]| nodes.iter().map(|n| n.title.clone()).collect::<Vec<_>>();
        assert_eq!(titles(&roots), ["a", "e"]);
        assert_eq!(titles(&roots[0].children), ["b", "d"]);
        assert_eq!(titles(&roots[0].children[0].children), ["c"]);
    }
}
