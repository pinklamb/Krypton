//! The one-pass walk (spec sections 8.5 and 9). Mirrors `engine/ast_counters.py`: an explicit stack, no recursion.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use serde::Serialize;

use super::branches::{decide, Branch, MUTED};
use super::collectors::{child_flags, Collectors};
use super::config::Config;
use super::error::{AnalysisError, Found};
use super::input::Node;
use super::nesting::{child_frames, has_uniform_depth};
use super::scopes::{is_scope, Scopes};

/// One named function (or the `<module>` pseudo-function), before rating.
#[derive(Debug, Serialize)]
pub struct FunctionStats {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub score: i64,
    pub branches: i64,
    pub max_depth: i64,
    pub determinate_outputs: usize,
    pub outputs_effective: usize,
    pub saturated: bool,
    /// Own lines (1-based, inclusive) and own characters (end exclusive), nested named functions cut out.
    pub line_ranges: Vec<(usize, usize)>,
    pub char_ranges: Vec<(usize, usize)>,
}

/// What one file contributes so far (later stages add imports, line weights and ranges).
#[derive(Debug, Serialize)]
pub struct FileMetrics {
    pub path: String,
    pub nesting_score: i64,
    pub cyclomatic_branches: i64,
    pub max_depth: i64,
    pub async_boundary_count: usize,
    pub branches: Vec<Branch>,
    pub functions: Vec<FunctionStats>,
    pub module: FunctionStats,
    pub comment_spans: Vec<[usize; 4]>,
    pub statement_starts: Vec<(usize, usize)>,
    pub namespace_defs: Vec<(String, String)>,
    pub namespace_refs: Vec<(String, String)>,
}

enum Item<'a> {
    Visit(Node<'a>, i64, u8),
    Close(i64),
}

pub struct Walk<'a> {
    cfg: &'a Config,
    in_test: bool,
    is_python: bool,
    scopes: Scopes,
    collectors: Collectors,
    branches: Vec<Branch>,
    rows: Vec<usize>,
    deepest: i64,
    stack: Vec<Item<'a>>,
}

impl<'a> Walk<'a> {
    pub fn new(root: Node<'a>, cfg: &'a Config, is_python: bool, in_test: bool, size: (usize, usize)) -> Self {
        Walk {
            cfg,
            in_test,
            is_python,
            scopes: Scopes::new(size.0, size.1, cfg.raw.score_cap),
            collectors: Collectors::default(),
            branches: Vec::new(),
            rows: Vec::new(),
            deepest: -1,
            stack: vec![Item::Visit(root, 0, 0)],
        }
    }

    /// Pop until empty: end-of-scope markers pay the tax, other items are visited.
    pub fn run(&mut self) -> Found<()> {
        while let Some(item) = self.stack.pop() {
            match item {
                Item::Close(depth) => self.close_scope(depth)?,
                Item::Visit(node, depth, flags) => self.visit(node, depth, flags)?,
            }
        }
        Ok(())
    }

    fn close_scope(&mut self, definition_depth: i64) -> Found<()> {
        let closed = self.scopes.exit(definition_depth)?;
        if self.scopes.frames[closed].is_row() {
            self.rows.push(closed);
        }
        Ok(())
    }

    /// Collect, then open a scope or count a decision, then push the children.
    fn visit(&mut self, node: Node<'a>, depth: i64, flags: u8) -> Found<()> {
        let kind = node.kind();
        let wide = node.child_count() > self.cfg.raw.lazy_children_threshold;
        self.collectors.observe(&node, flags, self.scopes.current_mut(), self.cfg, self.is_python)?;
        if is_scope(&node, kind) {
            self.guard_width(&node)?;
            return self.open_scope(node, kind, depth, flags);
        }
        let control_flow = self.count_decision(&node, kind, depth, flags)?;
        if !(wide && has_uniform_depth(kind, control_flow)) {
            self.guard_width(&node)?;
        }
        self.push_children(node, kind, depth, flags, control_flow);
        Ok(())
    }

    /// Nodes that need per-child depth rules keep a cap on their width.
    fn guard_width(&self, node: &Node) -> Found<()> {
        if node.child_count() > self.cfg.raw.max_children {
            return Err(AnalysisError::TooWide);
        }
        Ok(())
    }

    /// Count the node if it is a decision; true when it is a control-flow boolean.
    fn count_decision(&mut self, node: &Node, kind: &str, depth: i64, flags: u8) -> Found<bool> {
        let Some(branch) = decide(node, kind, depth, flags, self.cfg, self.in_test)? else { return Ok(false) };
        let control_flow = branch.control_flow;
        self.scopes.add(&branch);
        self.deepest = self.deepest.max(self.scopes.current_mut().base + branch.depth);
        self.branches.push(branch);
        Ok(control_flow)
    }

    /// Queue every child with its depth and flags (all of them at once: memory is not the constraint here).
    fn push_children(&mut self, node: Node<'a>, kind: &str, depth: i64, flags: u8, control_flow: bool) {
        let frames = child_frames(node, kind, depth, control_flow);
        let frame_flags = child_flags(&node, kind, flags, self.in_test);
        for ((child, child_depth), flag) in frames.into_iter().zip(frame_flags).rev() {
            self.stack.push(Item::Visit(child, child_depth, flag));
        }
    }

    /// A function / lambda / class is scored on its own scale, from depth 0.
    fn open_scope(&mut self, node: Node<'a>, kind: &str, depth: i64, flags: u8) -> Found<()> {
        self.scopes.enter(&node, kind, depth)?;
        Collectors::scope_output(&node, kind, self.scopes.current_mut())?;
        self.stack.push(Item::Close(depth));
        for child in node.children().into_iter().rev() {
            self.stack.push(Item::Visit(child, 0, flags & MUTED));
        }
        Ok(())
    }

    /// The file's metrics once the walk has finished.
    pub fn finish(self, path: String) -> FileMetrics {
        let scopes = &self.scopes;
        let mut rows = self.rows.clone();
        rows.sort_by_key(|&id| scopes.frames[id].start_line);
        let mut branches = self.branches.clone();
        branches.sort_by_key(|branch| branch.line);
        let module = &scopes.frames[0];
        FileMetrics {
            path,
            nesting_score: module.score,
            cyclomatic_branches: module.flat,
            max_depth: self.deepest + 1,
            async_boundary_count: self.collectors.async_receivers.len() + self.collectors.async_sites,
            branches,
            functions: rows.into_iter().map(|id| stats(scopes, id, scopes.frames[id].score)).collect(),
            module: stats(scopes, 0, module.unowned),
            comment_spans: self.collectors.comment_spans.clone(),
            statement_starts: self.collectors.statement_starts.iter().map(|(&line, &count)| (line, count)).collect(),
            namespace_defs: self.collectors.ns_defs.iter().cloned().collect(),
            namespace_refs: self.collectors.ns_refs.iter().cloned().collect(),
        }
    }
}

/// Freeze a closed frame into `FunctionStats`, capping outputs at branches + 1.
fn stats(scopes: &Scopes, id: usize, score: i64) -> FunctionStats {
    let frame = &scopes.frames[id];
    let raw = frame.outputs.len();
    let cap = usize::try_from(frame.branches + 1).unwrap_or(0);
    FunctionStats {
        name: frame.qualname.clone(),
        start_line: frame.start_line,
        end_line: frame.end_line,
        score,
        branches: frame.branches,
        max_depth: frame.max_depth + 1,
        determinate_outputs: raw,
        outputs_effective: raw.min(cap).max(1),
        saturated: frame.saturated,
        line_ranges: scopes.own_lines(id),
        char_ranges: scopes.own_chars(id),
    }
}
