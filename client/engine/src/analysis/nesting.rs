//! Which children of a node sit one nesting level deeper than it (spec sections 7.2 and 7.3). Mirrors `engine/nesting.py`.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use super::branches::COMPREHENSION_TYPES;
use super::input::Node;

const TERNARY_TYPES: [&str; 2] = ["ternary_expression", "conditional_expression"];
const COMPREHENSION_CLAUSES: [&str; 2] = ["for_in_clause", "if_clause"];
const NESTED_KINDS: [&str; 14] = [
    "if_statement",
    "elif_clause",
    "case_clause",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "catch_clause",
    "switch_case",
    "switch_default",
    "ternary_expression",
    "conditional_expression",
    "except_clause",
    "else_clause",
];

/// (child, depth) for every direct child of the node, in source order.
pub fn child_frames<'a>(node: Node<'a>, kind: &str, depth: i64, control_flow: bool) -> Vec<(Node<'a>, i64)> {
    if COMPREHENSION_TYPES.contains(&kind) {
        return comprehension_frames(node, depth);
    }
    let nested = nested_children(node, kind, control_flow);
    node.children().into_iter().map(|child| (child, if nested.contains(&child) { depth + 1 } else { depth })).collect()
}

/// True when every child of this kind of node sits at the node's own depth (arrays, statement lists, ...).
pub fn has_uniform_depth(kind: &str, control_flow: bool) -> bool {
    !control_flow && !COMPREHENSION_TYPES.contains(&kind) && !NESTED_KINDS.contains(&kind)
}

/// Score a comprehension like the loop it stands for: clause i sits at depth + i, the element innermost.
fn comprehension_frames(node: Node<'_>, depth: i64) -> Vec<(Node<'_>, i64)> {
    let children = node.children();
    let clauses = children.iter().filter(|child| COMPREHENSION_CLAUSES.contains(&child.kind())).count();
    let innermost = depth + i64::try_from(clauses).unwrap_or(i64::MAX);
    let mut clause_depth = depth;
    let mut frames = Vec::with_capacity(children.len());
    for child in children {
        if COMPREHENSION_CLAUSES.contains(&child.kind()) {
            frames.push((child, clause_depth));
            clause_depth += 1;
        } else {
            frames.push((child, innermost));
        }
    }
    frames
}

/// Children of a decision that go one level deeper (a control-flow boolean's right side).
fn nested_children<'a>(node: Node<'a>, kind: &str, control_flow: bool) -> Vec<Node<'a>> {
    if control_flow {
        return node.field("right").into_iter().collect();
    }
    match kind {
        "if_statement" | "elif_clause" | "case_clause" => node.field("consequence").into_iter().collect(),
        "for_statement" | "for_in_statement" | "while_statement" | "do_statement" | "catch_clause" => node.field("body").into_iter().collect(),
        "switch_case" | "switch_default" => switch_body(node),
        "ternary_expression" | "conditional_expression" => ternary_parts(node),
        "except_clause" => node.children().into_iter().filter(|child| child.kind() == "block").collect(),
        "else_clause" => node.named_children().into_iter().filter(|child| child.kind() != "if_statement").collect(),
        _ => Vec::new(),
    }
}

/// Both branches of a ternary, except an unparenthesized chained alternative (`a ? b : c ? d : e` is a flat chain).
fn ternary_parts(node: Node<'_>) -> Vec<Node<'_>> {
    let (consequence, alternative) = if node.kind() == "ternary_expression" {
        (node.field("consequence"), node.field("alternative"))
    } else {
        let named = node.named_children();
        (named.first().copied(), named.last().copied())
    };
    let chained = alternative.is_some_and(|found| TERNARY_TYPES.contains(&found.kind()));
    let parts = if chained { vec![consequence] } else { vec![consequence, alternative] };
    parts.into_iter().flatten().collect()
}

/// Every named child after `value`: the body field holds only the first statement.
fn switch_body(node: Node<'_>) -> Vec<Node<'_>> {
    let value = node.field("value");
    node.named_children().into_iter().filter(|child| Some(*child) != value).collect()
}
