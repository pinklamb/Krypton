//! Per-node counters gathered during the walk: outputs and async boundaries (spec section 9). Mirrors `engine/collectors.py`.
//! Imports, comments and statement counts are added in later stages.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::branches::{DEAD, MUTED};
use super::config::Config;
use super::error::Found;
use super::input::Node;
use super::scopes::Frame;

const BLOCK_KINDS: [&str; 6] = ["statement_block", "program", "switch_case", "switch_default", "block", "module"];
/// Containers whose named children are statements.
const STATEMENT_LISTS: [&str; 7] = ["statement_block", "program", "switch_case", "switch_default", "block", "module", "class_body"];
const TERMINATOR_KINDS: [&str; 3] = ["return_statement", "throw_statement", "raise_statement"];
const DOCSTRING_OWNERS: [&str; 2] = ["function_definition", "class_definition"];

/// A (namespace, member) pair, as two fingerprints.
pub type NamePair = (String, String);

#[derive(Default)]
pub struct Collectors {
    pub async_receivers: HashSet<String>,
    pub async_sites: usize,
    /// (start line, start column, end line, end column), 0-based, in the order the walk meets them.
    pub comment_spans: Vec<[usize; 4]>,
    /// 0-based line -> number of statements that start on it.
    pub statement_starts: BTreeMap<usize, usize>,
    /// (namespace, member) assigned at top level / read anywhere, as digests: `Racer.world = ...`, `Racer.world`.
    pub ns_defs: BTreeSet<NamePair>,
    pub ns_refs: BTreeSet<NamePair>,
}

fn span(node: &Node) -> [usize; 4] {
    [node.start_line(), node.start_col(), node.end_line(), node.end_col()]
}

/// A string that opens a module, or the body block of a def / class, is a docstring.
fn is_first_statement(node: &Node) -> bool {
    let Some(parent) = node.parent() else { return false };
    let owned = match parent.kind() {
        "block" => parent.parent().is_some_and(|owner| DOCSTRING_OWNERS.contains(&owner.kind())),
        "module" => true,
        _ => false,
    };
    owned && parent.named_children().into_iter().find(|child| child.kind() != "comment") == Some(*node)
}

/// {(object, property)} when a member expression is `identifier.property`.
fn namespace_member(node: &Node) -> Found<Option<NamePair>> {
    let (Some(owner), Some(member)) = (node.field("object"), node.field("property")) else { return Ok(None) };
    if owner.kind() != "identifier" {
        return Ok(None);
    }
    Ok(Some((owner.digest()?.to_string(), member.digest()?.to_string())))
}

/// (inherited MUTED bit, DEAD bit before the first child) for a node's children.
fn child_flag_base(kind: &str, flags: u8, in_test: bool) -> (u8, u8) {
    let inherited = (flags & MUTED) | if in_test && kind == "assert_statement" { MUTED } else { 0 };
    (inherited, flags & DEAD)
}

/// Flags for each child: DEAD after a terminator in a block, MUTED inside test asserts.
pub fn child_flags(node: &Node, kind: &str, flags: u8, in_test: bool) -> Vec<u8> {
    let (inherited, mut dead) = child_flag_base(kind, flags, in_test);
    let children = node.children();
    if !BLOCK_KINDS.contains(&kind) {
        return vec![inherited | dead; children.len()];
    }
    let mut result = Vec::with_capacity(children.len());
    for child in children {
        result.push(inherited | dead);
        if TERMINATOR_KINDS.contains(&child.kind()) {
            dead = DEAD;
        }
    }
    result
}

/// Whitespace-collapsed returned expression, outer parentheses removed (on the wire: its digest).
fn output_key(node: Node) -> Found<String> {
    let mut current = node;
    loop {
        let named = current.named_children();
        match named.as_slice() {
            [only] if current.kind() == "parenthesized_expression" => current = *only,
            _ => return current.digest().map(str::to_string),
        }
    }
}

/// The set key for a listener's receiver expression ('' when there is none).
fn receiver_key(node: Option<Node>) -> Found<String> {
    node.map_or(Ok(String::new()), |found| found.digest().map(str::to_string))
}

/// True if the node's digest is the digest of one of the names.
fn name_in(node: Option<Node>, names: &HashSet<String>) -> Found<bool> {
    node.map_or(Ok(false), |found| found.digest().map(|digest| names.contains(digest)))
}

/// `@app.task`, `@shared_task`, `@celery.task(bind=True)` -> the node named `task` / `shared_task`.
fn last_attribute<'a>(decorator: &Node<'a>) -> Option<Node<'a>> {
    let mut target = decorator.named_children().first().copied();
    if target.is_some_and(|found| found.kind() == "call") {
        target = target.and_then(|found| found.field("function"));
    }
    if target.is_some_and(|found| found.kind() == "attribute") {
        target = target.and_then(|found| found.field("attribute"));
    }
    target
}

impl Collectors {
    /// A Python lambda body or an expression-bodied arrow is the scope's output.
    pub fn scope_output(node: &Node, kind: &str, frame: &mut Frame) -> Found<()> {
        let Some(body) = node.field("body") else { return Ok(()) };
        if (kind == "lambda" || kind == "arrow_function") && body.kind() != "statement_block" {
            frame.outputs.insert(output_key(body)?);
        }
        Ok(())
    }

    /// Add a return / yield value to the current scope's outputs, unless dead code.
    fn output(node: &Node, flags: u8, frame: &mut Frame) -> Found<()> {
        if flags & DEAD != 0 || !node.is_named() {
            return Ok(());
        }
        let key = match node.named_children().first() {
            Some(value) => output_key(*value)?,
            None => "<void>".to_string(),
        };
        frame.outputs.insert(key);
        Ok(())
    }

    /// Run the handler for this node kind, if any. Python and JS/TS differ in kinds and in the name lists.
    pub fn observe(&mut self, node: &Node, flags: u8, frame: &mut Frame, cfg: &Config, is_python: bool) -> Found<()> {
        let kind = node.kind();
        match kind {
            "return_statement" => return Self::output(node, flags, frame),
            "comment" => self.comment_spans.push(span(node)),
            _ if STATEMENT_LISTS.contains(&kind) => self.statements(node),
            _ => {}
        }
        if is_python {
            self.observe_python(node, kind, flags, frame, cfg)
        } else {
            self.observe_js(node, kind, flags, frame, cfg)
        }
    }

    fn observe_python(&mut self, node: &Node, kind: &str, flags: u8, frame: &mut Frame, cfg: &Config) -> Found<()> {
        match kind {
            "yield" => Self::output(node, flags, frame),
            "call" => self.python_call(node, cfg),
            "decorator" => self.python_decorator(node, cfg),
            "expression_statement" => {
                self.docstring(node);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn observe_js(&mut self, node: &Node, kind: &str, flags: u8, frame: &mut Frame, cfg: &Config) -> Found<()> {
        match kind {
            "yield_expression" => Self::output(node, flags, frame),
            "call_expression" => self.js_call(node, cfg),
            "new_expression" => self.js_constructor(node, cfg),
            "assignment_expression" => self.js_assignment(node, frame, cfg),
            "member_expression" => self.namespace_ref(node),
            _ => Ok(()),
        }
    }

    /// Each statement in a statement list; `a(); b(); c();` on one line counts 3.
    fn statements(&mut self, node: &Node) {
        let value = node.field("value"); // a switch case's `case value:` is not a statement
        for child in node.named_children() {
            if child.kind() != "comment" && Some(child) != value {
                *self.statement_starts.entry(child.start_line()).or_insert(0) += 1;
            }
        }
    }

    /// A module / class / function docstring is a comment span (its lines are not effective).
    fn docstring(&mut self, node: &Node) {
        let named = node.named_children();
        if matches!(named.as_slice(), [only] if only.kind() == "string") && is_first_statement(node) {
            self.comment_spans.push(span(node));
        }
    }

    /// An `x.onmessage = ...` handler, and a top-level `Namespace.member = ...` definition.
    fn js_assignment(&mut self, node: &Node, frame: &Frame, cfg: &Config) -> Found<()> {
        self.js_onmessage(node, cfg)?;
        let Some(left) = node.field("left") else { return Ok(()) };
        if frame.kind == "module" && left.kind() == "member_expression" {
            self.ns_defs.extend(namespace_member(&left)?);
        }
        Ok(())
    }

    /// `Namespace.member` reads; coupling keeps the ones that match a shared global.
    fn namespace_ref(&mut self, node: &Node) -> Found<()> {
        self.ns_refs.extend(namespace_member(node)?);
        Ok(())
    }

    fn listener(&mut self, receiver: Option<Node>) -> Found<()> {
        self.async_receivers.insert(receiver_key(receiver)?);
        Ok(())
    }

    /// Listener calls deduplicated by receiver; consumer constructors (`KafkaConsumer`) per site.
    fn python_call(&mut self, node: &Node, cfg: &Config) -> Found<()> {
        let Some(function) = node.field("function") else { return Ok(()) };
        match function.kind() {
            "attribute" if name_in(function.field("attribute"), &cfg.py_listeners)? => self.listener(function.field("object")),
            "identifier" => {
                self.async_sites += usize::from(name_in(Some(function), &cfg.py_constructors)?);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Async decorators (`@app.task`, `@shared_task`, ...), one per site.
    fn python_decorator(&mut self, node: &Node, cfg: &Config) -> Found<()> {
        self.async_sites += usize::from(name_in(last_attribute(node), &cfg.py_decorators)?);
        Ok(())
    }

    /// Listener calls (socket.on, ...) as async boundaries.
    fn js_call(&mut self, node: &Node, cfg: &Config) -> Found<()> {
        let Some(function) = node.field("function") else { return Ok(()) };
        if function.kind() == "member_expression" && name_in(function.field("property"), &cfg.js_listeners)? {
            return self.listener(function.field("object"));
        }
        Ok(())
    }

    /// `new WebSocket(...)`-style async constructors, one per site.
    fn js_constructor(&mut self, node: &Node, cfg: &Config) -> Found<()> {
        self.async_sites += usize::from(name_in(node.field("constructor"), &cfg.js_constructors)?);
        Ok(())
    }

    /// An `x.onmessage = ...` handler, deduplicated by receiver.
    fn js_onmessage(&mut self, node: &Node, cfg: &Config) -> Found<()> {
        let Some(left) = node.field("left") else { return Ok(()) };
        if left.kind() == "member_expression" && name_in(left.field("property"), &cfg.onmessage)? {
            return self.listener(left.field("object"));
        }
        Ok(())
    }
}
