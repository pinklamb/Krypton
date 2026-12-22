//! Scopes, the isolation tax, effective depth, saturation and row names (spec section 8). Mirrors `engine/scopes.py`.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::HashSet;

use super::branches::Branch;
use super::error::{AnalysisError, Found};
use super::input::Node;

const SCOPE_NODE_TYPES: [&str; 13] = [
    "function_definition",
    "lambda",
    "class_definition",
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "function",
    "generator_function",
    "arrow_function",
    "method_definition",
    "class_declaration",
    "class",
    "abstract_class_declaration",
];
const CLASS_KINDS: [&str; 4] = ["class_definition", "class_declaration", "class", "abstract_class_declaration"];
const DECLARATION_KINDS: [&str; 7] = [
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "class_definition",
    "class_declaration",
    "abstract_class_declaration",
];

/// The field that names a function bound by this kind of parent.
fn binding_field(parent_kind: &str) -> Option<&'static str> {
    match parent_kind {
        "variable_declarator" | "public_field_definition" => Some("name"),
        "pair" => Some("key"),
        "field_definition" => Some("property"),
        "assignment" => Some("left"),
        _ => None,
    }
}

/// Running totals for one open scope; the module is the outermost frame (index 0).
#[derive(Debug)]
pub struct Frame {
    pub kind: String,
    pub name: Option<String>,
    pub qualname: String,
    pub start_line: usize,
    pub end_line: usize,
    /// Character offsets of the scope's source, end exclusive.
    pub start_index: usize,
    pub end_index: usize,
    pub base: i64,
    pub row_owner: Option<usize>,
    pub score: i64,
    pub unowned: i64,
    pub flat: i64,
    pub branches: i64,
    pub max_depth: i64,
    pub saturated: bool,
    pub outputs: HashSet<String>,
    pub child_rows: Vec<usize>,
}

impl Frame {
    /// Named functions and the module get rows; classes and anonymous functions don't.
    pub fn is_row(&self) -> bool {
        self.name.is_some() && !CLASS_KINDS.contains(&self.kind.as_str())
    }
}

/// True for named function, lambda and class nodes (`function`, `class`, `lambda` are also bare keyword tokens).
pub fn is_scope(node: &Node, kind: &str) -> bool {
    SCOPE_NODE_TYPES.contains(&kind) && node.is_named()
}

/// All frames ever opened (an arena), and which are open now, innermost last.
pub struct Scopes {
    pub frames: Vec<Frame>,
    open: Vec<usize>,
    cap: i64,
}

impl Scopes {
    pub fn new(line_count: usize, text_len: usize, cap: i64) -> Self {
        let module = Frame {
            kind: "module".to_string(),
            name: Some("<module>".to_string()),
            qualname: "<module>".to_string(),
            start_line: 1,
            end_line: line_count.max(1),
            start_index: 0,
            end_index: text_len,
            base: 0,
            row_owner: None,
            score: 0,
            unowned: 0,
            flat: 0,
            branches: 0,
            max_depth: -1,
            saturated: false,
            outputs: HashSet::new(),
            child_rows: Vec::new(),
        };
        Self { frames: vec![module], open: vec![0], cap }
    }

    /// The lines this frame owns: its own lines minus the lines of named functions nested directly in it.
    pub fn own_lines(&self, id: usize) -> Vec<(usize, usize)> {
        let frame = &self.frames[id];
        let mut ranges = Vec::new();
        let mut cursor = frame.start_line;
        for child in self.children_by(id, |row| row.start_line) {
            if child.start_line > cursor {
                ranges.push((cursor, child.start_line - 1));
            }
            cursor = cursor.max(child.end_line + 1);
        }
        if cursor <= frame.end_line {
            ranges.push((cursor, frame.end_line));
        }
        ranges
    }

    /// The characters this frame owns, with the spans of named functions nested directly in it cut out.
    pub fn own_chars(&self, id: usize) -> Vec<(usize, usize)> {
        let frame = &self.frames[id];
        let mut ranges = Vec::new();
        let mut cursor = frame.start_index;
        for child in self.children_by(id, |row| row.start_index) {
            if child.start_index > cursor {
                ranges.push((cursor, child.start_index));
            }
            cursor = cursor.max(child.end_index);
        }
        if cursor < frame.end_index {
            ranges.push((cursor, frame.end_index));
        }
        ranges
    }

    /// The named rows a frame owns, sorted by a key (a stable sort, like Python's).
    fn children_by(&self, id: usize, key: fn(&Frame) -> usize) -> Vec<&Frame> {
        let mut rows: Vec<&Frame> = self.frames[id].child_rows.iter().map(|&row| &self.frames[row]).collect();
        rows.sort_by_key(|row| key(row));
        rows
    }

    pub fn current_id(&self) -> usize {
        self.open[self.open.len() - 1]
    }

    pub fn current_mut(&mut self) -> &mut Frame {
        let id = self.current_id();
        &mut self.frames[id]
    }

    /// `Cart.total`, `outer.inner`: the nearest enclosing named function or class.
    fn qualifying_parent(&self) -> &str {
        let found = self.open.iter().rev().map(|&id| &self.frames[id]).find(|frame| frame.kind != "module" && frame.name.is_some());
        found.map_or("", |frame| frame.qualname.as_str())
    }

    /// Open a frame for a function / lambda / class defined at the given local depth.
    pub fn enter(&mut self, node: &Node, kind: &str, local_depth: i64) -> Found<()> {
        let parent_id = self.current_id();
        let name = scope_name(node, kind)?;
        let prefix = self.qualifying_parent();
        let qualname = match name.as_deref().filter(|found| !found.is_empty()) {
            Some(found) if !prefix.is_empty() => format!("{prefix}.{found}"),
            Some(found) => found.to_string(),
            None => "<anonymous>".to_string(),
        };
        let parent = &self.frames[parent_id];
        let row_owner = if parent.is_row() || parent_id == 0 { Some(parent_id) } else { parent.row_owner };
        let frame = Frame {
            kind: kind.to_string(),
            name,
            qualname,
            start_line: node.start_line() + 1,
            end_line: node.end_line() + 1,
            start_index: node.start_index(),
            end_index: node.end_index(),
            base: parent.base + local_depth,
            row_owner,
            score: 0,
            unowned: 0,
            flat: 0,
            branches: 0,
            max_depth: -1,
            saturated: false,
            outputs: HashSet::new(),
            child_rows: Vec::new(),
        };
        let id = self.frames.len();
        if let (true, Some(owner)) = (frame.is_row(), row_owner) {
            self.frames[owner].child_rows.push(id);
        }
        self.frames.push(frame);
        self.open.push(id);
        Ok(())
    }

    /// Count a decision in the current frame: flat count, branches, depth and weight.
    pub fn add(&mut self, branch: &Branch) {
        let id = self.current_id();
        let frame = &mut self.frames[id];
        frame.flat += 1;
        frame.branches += 1;
        frame.max_depth = frame.max_depth.max(frame.base + branch.depth);
        self.raise_score(id, branch.weight(), true);
    }

    /// Close the innermost frame; its parent pays inner score x (1 + definition depth). Returns the closed frame's id.
    pub fn exit(&mut self, definition_depth: i64) -> Found<usize> {
        if self.open.len() < 2 {
            return Err(AnalysisError::Internal("a scope was closed that was never opened"));
        }
        let inner_id = self.open.remove(self.open.len() - 1);
        let parent_id = self.current_id();
        let factor = 1 + definition_depth;
        let (flat, saturated, score, unowned, branches, max_depth, is_row) = {
            let inner = &self.frames[inner_id];
            (inner.flat, inner.saturated, inner.score, inner.unowned, inner.branches, inner.max_depth, inner.is_row())
        };
        let parent = &mut self.frames[parent_id];
        parent.flat += flat;
        parent.saturated = parent.saturated || saturated;
        self.raise_score(parent_id, score * factor, false);
        if !is_row {
            let raised = self.frames[parent_id].unowned + unowned * factor;
            let capped = self.capped(parent_id, raised);
            let parent = &mut self.frames[parent_id];
            parent.unowned = capped;
            parent.branches += branches;
            parent.max_depth = parent.max_depth.max(max_depth);
        }
        Ok(inner_id)
    }

    /// Add to a frame's score (and to its unowned score for its own decisions), capped.
    fn raise_score(&mut self, id: usize, amount: i64, own: bool) {
        let raised = self.frames[id].score + amount;
        self.frames[id].score = self.capped(id, raised);
        if own {
            let raised = self.frames[id].unowned + amount;
            self.frames[id].unowned = self.capped(id, raised);
        }
    }

    /// The tax compounds without limit in deep callback chains, so a frame's score stops at the cap.
    fn capped(&mut self, id: usize, value: i64) -> i64 {
        if value > self.cap {
            self.frames[id].saturated = true;
            return self.cap;
        }
        value
    }
}

/// Declarations and methods, or a function that is the direct value of a binding.
fn scope_name(node: &Node, kind: &str) -> Found<Option<String>> {
    if DECLARATION_KINDS.contains(&kind) {
        return node.field("name").map(|named| named.digest().map(str::to_string)).transpose();
    }
    bound_name(node)
}

/// The bound value: `value` / `right` field, else the last named child (class fields).
fn value_of<'a>(binding: &Node<'a>) -> Option<Node<'a>> {
    binding.field("value").or_else(|| binding.field("right")).or_else(|| binding.named_children().last().copied())
}

/// The binding name if the function is the direct value of a declarator, pair, field or assignment.
fn bound_name(node: &Node) -> Found<Option<String>> {
    let Some(parent) = node.parent() else { return Ok(None) };
    let Some(name_field) = binding_field(parent.kind()) else { return Ok(None) };
    if value_of(&parent) != Some(*node) {
        return Ok(None);
    }
    let Some(target) = parent.field(name_field) else { return Ok(None) };
    if parent.kind() == "assignment" && target.kind() != "identifier" {
        return Ok(None);
    }
    target.digest().map(|found| Some(found.to_string()))
}
