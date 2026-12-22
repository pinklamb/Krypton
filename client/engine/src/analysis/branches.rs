//! What counts as a decision (spec section 6) and how much it weighs (section 7). Mirrors `engine/branches.py`.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use serde::Serialize;

use super::config::Config;
use super::error::Found;
use super::input::Node;

pub const DEAD: u8 = 1;
pub const MUTED: u8 = 2;

const BRANCH_NODE_TYPES: [&str; 13] = [
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "switch_case",
    "catch_clause",
    "elif_clause",
    "except_clause",
    "assert_statement",
    "ternary_expression",
    "conditional_expression",
    "for_in_clause",
];
pub const COMPREHENSION_TYPES: [&str; 4] = ["list_comprehension", "set_comprehension", "dictionary_comprehension", "generator_expression"];
const ELSE_BRANCH_PARENTS: [&str; 3] = ["for_statement", "while_statement", "try_statement"];
const BOOLEAN_OPERATORS: [&str; 8] = ["&&", "||", "??", "&&=", "||=", "??=", "and", "or"];
const CONTROL_FLOW_OPERATORS: [&str; 5] = ["&&", "||", "??", "and", "or"];
const BOOLEAN_KINDS: [&str; 2] = ["binary_expression", "boolean_operator"];
const EXTRA_CANDIDATES: [&str; 7] =
    ["case_clause", "if_clause", "else_clause", "binary_expression", "augmented_assignment_expression", "boolean_operator", "call_expression"];

/// A counted decision, its one-based line, and its local nesting depth (from 0).
#[derive(Debug, Clone, Serialize)]
pub struct Branch {
    pub node_type: String,
    pub line: usize,
    pub operator: Option<String>,
    pub depth: i64,
    pub control_flow: bool,
    pub end_line: usize,
}

impl Branch {
    /// Structures cost depth + 1; plain boolean operators a flat 1 (before scope tax).
    pub const fn weight(&self) -> i64 {
        if self.operator.is_some() && !self.control_flow {
            1
        } else {
            self.depth + 1
        }
    }
}

fn make(node: &Node, operator: Option<String>, control_flow: bool) -> Branch {
    Branch { node_type: node.kind().to_string(), line: node.start_line() + 1, operator, depth: 0, control_flow, end_line: node.end_line() + 1 }
}

fn parent_kind<'a>(node: &Node<'a>) -> &'a str {
    node.parent().map_or("", |parent| parent.kind())
}

/// The decision at this node with its depth, or None; skips test-file asserts and the booleans inside them.
pub fn decide(node: &Node, kind: &str, depth: i64, flags: u8, cfg: &Config, in_test: bool) -> Found<Option<Branch>> {
    let candidate = BRANCH_NODE_TYPES.contains(&kind) || EXTRA_CANDIDATES.contains(&kind);
    if !candidate || (in_test && kind == "assert_statement") {
        return Ok(None);
    }
    let Some(mut branch) = branch_for(node, kind, cfg)? else { return Ok(None) };
    if flags & MUTED != 0 && branch.operator.is_some() {
        return Ok(None);
    }
    branch.depth = depth;
    Ok(Some(branch))
}

fn branch_for(node: &Node, kind: &str, cfg: &Config) -> Found<Option<Branch>> {
    if BRANCH_NODE_TYPES.contains(&kind) {
        return Ok(Some(make(node, None, false)));
    }
    if let Some(counts) = conditional(node, kind, cfg)? {
        return Ok(counts.then(|| make(node, None, false)));
    }
    let Some(operator) = operator_of(node) else { return Ok(None) };
    let control_flow = cfg.raw.control_flow_booleans && is_control_flow_boolean(node);
    Ok(Some(make(node, Some(operator), control_flow)))
}

/// For the kinds that are a decision only in some positions: Some(counts?); None for every other kind.
fn conditional(node: &Node, kind: &str, cfg: &Config) -> Found<Option<bool>> {
    Ok(match kind {
        "case_clause" => Some(!is_default_case(node)?),
        "if_clause" => Some(COMPREHENSION_TYPES.contains(&parent_kind(node))),
        "else_clause" => Some(ELSE_BRANCH_PARENTS.contains(&parent_kind(node))),
        "call_expression" => Some(cfg.raw.count_optional_calls && is_optional_call(node)),
        _ => None,
    })
}

/// The node's boolean operator token (&&, or, ??=, ...), if it has one.
fn operator_of(node: &Node) -> Option<String> {
    let found = node.children().into_iter().find(|child| !child.is_named() && BOOLEAN_OPERATORS.contains(&child.kind()))?;
    Some(found.kind().to_string())
}

/// `ok && run()` as a statement is an `if` in disguise, not a condition.
fn is_control_flow_boolean(node: &Node) -> bool {
    let operator = operator_of(node);
    if !BOOLEAN_KINDS.contains(&node.kind()) || !operator.is_some_and(|op| CONTROL_FLOW_OPERATORS.contains(&op.as_str())) {
        return false;
    }
    let (mut child, mut parent) = (*node, node.parent());
    while let Some(current) = parent {
        match current.kind() {
            "expression_statement" => return true,
            "parenthesized_expression" => (child, parent) = (current, current.parent()),
            kind if BOOLEAN_KINDS.contains(&kind) && current.field("right") == Some(child) => return is_control_flow_boolean(&current),
            _ => return false,
        }
    }
    false
}

/// `fn?.()` and `a?.b()` run conditionally; a plain `a?.b` is no call.
fn is_optional_call(node: &Node) -> bool {
    let direct = node.children().iter().any(|child| child.kind() == "optional_chain");
    direct || node.field("function").is_some_and(|callee| callee.find("optional_chain").is_some())
}

/// Only the first catch-all case in a match block is free.
fn is_default_case(node: &Node) -> Found<bool> {
    if !is_catch_all_case(node)? {
        return Ok(false);
    }
    for sibling in node.prev_all() {
        if sibling.kind() == "case_clause" && is_catch_all_case(&sibling)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// No guard, and a single pattern that is `_` or a bare capture name.
fn is_catch_all_case(node: &Node) -> Found<bool> {
    let named = node.named_children();
    if named.iter().any(|child| child.kind() == "if_clause") {
        return Ok(false);
    }
    let patterns: Vec<_> = named.iter().filter(|child| child.kind() == "case_pattern").collect();
    match patterns.as_slice() {
        [only] if !has_comma(node) => is_catch_all_pattern(only),
        _ => Ok(false),
    }
}

/// True for `case x,:` and `(x,)`: sequences, never catch-alls.
fn has_comma(node: &Node) -> bool {
    node.children().iter().any(|child| child.kind() == ",")
}

/// `_`, a bare capture name, or either one wrapped in parentheses.
fn is_catch_all_pattern(pattern: &Node) -> Found<bool> {
    if pattern.text()? == "_" {
        return Ok(true);
    }
    let parts = pattern.named_children();
    let [part] = parts.as_slice() else { return Ok(false) };
    match part.kind() {
        "dotted_name" => Ok(!part.text()?.contains('.')),
        "tuple_pattern" => match part.named_children().as_slice() {
            [inner] if !has_comma(part) => is_catch_all_pattern(inner),
            _ => Ok(false),
        },
        _ => Ok(false),
    }
}
