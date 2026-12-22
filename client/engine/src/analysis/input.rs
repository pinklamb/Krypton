//! A received tree as the rules read it. `RawTree` is what arrives (lenient about numbers, so a hostile value is judged by the
//! validator instead of failing the whole batch); `Tree` is a validated one; `Index` adds child lists; `Node` is the handle the rules use.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::HashMap;
use std::fmt;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Number;

use super::error::{AnalysisError, Found};

const NAMED: u8 = 1;
const ERROR: u8 = 4;
const MISSING: u8 = 8;

/// A JSON number as an i64: whole floats are accepted (as the Python models do), anything out of range saturates.
#[allow(clippy::cast_possible_truncation, reason = "a whole float below 9e18 fits an i64")]
fn clamp(number: &Number) -> i64 {
    if let Some(whole) = number.as_i64() {
        return whole;
    }
    let float = number.as_f64().unwrap_or(0.0);
    if float.fract() == 0.0 && float.abs() < 9.0e18 {
        return float as i64;
    }
    if float < 0.0 {
        i64::MIN
    } else {
        i64::MAX
    }
}

fn lenient<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<i64>, D::Error> {
    let numbers: Vec<Number> = Vec::deserialize(deserializer)?;
    Ok(numbers.iter().map(clamp).collect())
}

fn lenient_one<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    Ok(clamp(&Number::deserialize(deserializer)?))
}

/// A map written as a list of pairs, in the order it was written.
pub type StringPairs = Vec<(String, String)>;

struct Pairs;

impl<'de> Visitor<'de> for Pairs {
    type Value = StringPairs;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map of strings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut pairs = Vec::new();
        while let Some(pair) = map.next_entry::<String, String>()? {
            pairs.push(pair);
        }
        Ok(pairs)
    }
}

/// A map as a list of pairs in the order the client wrote them, so the first bad entry is the same one Python finds.
fn ordered<'de, D: Deserializer<'de>>(deserializer: D) -> Result<StringPairs, D::Error> {
    deserializer.deserialize_map(Pairs)
}

/// One file's tree exactly as it arrived.
#[derive(Debug, Default, Deserialize)]
pub struct RawTree {
    #[serde(deserialize_with = "lenient_one")]
    pub n: i64,
    pub kinds: Vec<String>,
    pub fields: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub kind: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub field: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub parent: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub flags: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub start_line: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub start_col: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub start_index: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub end_line: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub end_col: Vec<i64>,
    #[serde(deserialize_with = "lenient")]
    pub end_index: Vec<i64>,
    #[serde(default, deserialize_with = "ordered")]
    pub mask: StringPairs,
    #[serde(default, deserialize_with = "ordered")]
    pub digest: StringPairs,
}

/// A tree that passed validation: every index is in range, so the rules can index freely.
#[derive(Debug)]
pub struct Tree {
    pub kinds: Vec<String>,
    pub fields: Vec<String>,
    kind: Vec<usize>,
    field: Vec<i64>,
    parent: Vec<i64>,
    flags: Vec<u8>,
    start_line: Vec<usize>,
    start_col: Vec<usize>,
    start_index: Vec<usize>,
    end_line: Vec<usize>,
    end_col: Vec<usize>,
    end_index: Vec<usize>,
    mask: HashMap<String, String>,
    digest: HashMap<String, String>,
}

fn unsigned(values: &[i64]) -> Vec<usize> {
    values.iter().map(|&value| usize::try_from(value).unwrap_or(0)).collect()
}

impl Tree {
    /// Only call this on a tree `validate_tree` accepted.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "validate_tree proved every flag is 0..=15")]
    pub fn from_validated(raw: RawTree) -> Self {
        Self {
            kind: unsigned(&raw.kind),
            field: raw.field,
            parent: raw.parent,
            flags: raw.flags.iter().map(|&flag| flag as u8).collect(),
            start_line: unsigned(&raw.start_line),
            start_col: unsigned(&raw.start_col),
            start_index: unsigned(&raw.start_index),
            end_line: unsigned(&raw.end_line),
            end_col: unsigned(&raw.end_col),
            end_index: unsigned(&raw.end_index),
            mask: raw.mask.into_iter().collect(),
            digest: raw.digest.into_iter().collect(),
            kinds: raw.kinds,
            fields: raw.fields,
        }
    }

    pub const fn len(&self) -> usize {
        self.kind.len()
    }

    /// Where the root node ends: `(character offset, line)`.
    pub fn root_end(&self) -> (usize, usize) {
        (self.end_index[0], self.end_line[0])
    }

    /// `(has_error, error_coverage)`: ERROR spans merged, MISSING nodes outside them counted, over a text of `text_len` characters.
    #[allow(clippy::cast_precision_loss, reason = "character counts are far below 2^53")]
    pub fn error_measures(&self, text_len: usize) -> (bool, f64) {
        let mut spans: Vec<(usize, usize)> =
            (0..self.len()).filter(|&i| self.flags[i] & ERROR != 0).map(|i| (self.start_index[i], self.end_index[i])).collect();
        spans.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (start, end) in spans {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        let inside = |position: usize| {
            let after = merged.partition_point(|&(start, _)| start <= position);
            after > 0 && position <= merged[after - 1].1
        };
        let missing = (0..self.len()).filter(|&i| self.flags[i] & MISSING != 0 && !inside(self.start_index[i])).count();
        let error_chars: usize = merged.iter().map(|&(start, end)| end - start).sum();
        (!merged.is_empty() || missing > 0, (((error_chars + missing) as f64) / (text_len.max(1) as f64)).min(1.0))
    }
}

fn default_at() -> String {
    "tree".to_string()
}

/// A file as the analysis receives it.
#[derive(Debug, Deserialize)]
pub struct FileIn {
    pub path: String,
    pub language: String,
    #[serde(default)]
    pub in_test: bool,
    /// Length in characters of the text the tree describes (the module's end offset).
    pub text_len: usize,
    /// Where this tree sits in the request, for error paths: `files[3].tree`.
    #[serde(default = "default_at")]
    pub at: String,
    pub lines: Vec<IgnoredAny>,
    pub tree: RawTree,
}

/// A file as it sits in a POST /v1/score body (the fields the rules read).
#[derive(Debug, Deserialize)]
pub struct RequestFile {
    pub path: String,
    pub language: String,
    pub lines: Vec<IgnoredAny>,
    pub tree: RawTree,
}

/// What the caller knows about a file that the body does not say: whether its path is a test path, the text's length, and where the
/// file sits in the request.
#[derive(Debug, Deserialize)]
pub struct Meta {
    pub in_test: bool,
    pub text_len: usize,
    #[serde(default = "default_at")]
    pub at: String,
}

#[derive(Debug, Deserialize)]
pub struct RequestIn {
    pub files: Vec<RequestFile>,
}

impl FileIn {
    #[must_use]
    pub fn from_parts(file: RequestFile, meta: &Meta) -> Self {
        Self {
            path: file.path,
            language: file.language,
            in_test: meta.in_test,
            text_len: meta.text_len,
            at: meta.at.clone(),
            lines: file.lines,
            tree: file.tree,
        }
    }
}

/// Child lists and sibling positions for one validated tree, built once.
pub struct Index {
    tree: Tree,
    children: Vec<Vec<usize>>,
    position: Vec<usize>,
    field_ids: HashMap<String, i64>,
}

impl Index {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "validate_tree proved every parent is an earlier node and the field table is small"
    )]
    pub fn new(tree: Tree) -> Self {
        let mut children = vec![Vec::new(); tree.len()];
        let mut position = vec![0; tree.len()];
        for (index, &parent) in tree.parent.iter().enumerate().skip(1) {
            let slot = parent as usize;
            position[index] = children[slot].len();
            children[slot].push(index);
        }
        let field_ids = tree.fields.iter().enumerate().map(|(number, name)| (name.clone(), number as i64)).collect();
        Self { tree, children, position, field_ids }
    }

    pub const fn root(&self) -> Node<'_> {
        Node { ix: self, i: 0 }
    }
}

/// One node of a received tree: the interface the rules use, the same words as the Python engine's node.
#[derive(Clone, Copy)]
pub struct Node<'a> {
    ix: &'a Index,
    i: usize,
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.i == other.i
    }
}

impl<'a> Node<'a> {
    const fn at(&self, i: usize) -> Self {
        Node { ix: self.ix, i }
    }

    pub fn kind(&self) -> &'a str {
        let tree = &self.ix.tree;
        tree.kinds[tree.kind[self.i]].as_str()
    }

    pub fn is_named(&self) -> bool {
        self.ix.tree.flags[self.i] & NAMED != 0
    }

    pub fn start_line(&self) -> usize {
        self.ix.tree.start_line[self.i]
    }

    pub fn end_line(&self) -> usize {
        self.ix.tree.end_line[self.i]
    }

    pub fn start_col(&self) -> usize {
        self.ix.tree.start_col[self.i]
    }

    pub fn end_col(&self) -> usize {
        self.ix.tree.end_col[self.i]
    }

    /// Character offset where the node starts.
    pub fn start_index(&self) -> usize {
        self.ix.tree.start_index[self.i]
    }

    /// Character offset where the node ends (exclusive).
    pub fn end_index(&self) -> usize {
        self.ix.tree.end_index[self.i]
    }

    pub fn child_count(&self) -> usize {
        self.ix.children[self.i].len()
    }

    pub fn children(&self) -> Vec<Self> {
        self.ix.children[self.i].iter().map(|&child| self.at(child)).collect()
    }

    pub fn named_children(&self) -> Vec<Self> {
        self.children().into_iter().filter(Node::is_named).collect()
    }

    pub fn parent(&self) -> Option<Self> {
        usize::try_from(self.ix.tree.parent[self.i]).ok().map(|parent| self.at(parent))
    }

    /// Every earlier sibling.
    pub fn prev_all(&self) -> Vec<Self> {
        let Some(parent) = self.parent() else { return Vec::new() };
        parent.ix.children[parent.i][..self.ix.position[self.i]].iter().map(|&sibling| self.at(sibling)).collect()
    }

    /// The first child that plays the role `name`.
    pub fn field(&self, name: &str) -> Option<Self> {
        let number = *self.ix.field_ids.get(name)?;
        self.ix.children[self.i].iter().find(|&&child| self.ix.tree.field[child] == number).map(|&child| self.at(child))
    }

    /// The first node of this kind in the subtree, this node included, in pre-order.
    pub fn find(&self, kind: &str) -> Option<Self> {
        let mut stack = vec![self.i];
        while let Some(current) = stack.pop() {
            if self.at(current).kind() == kind {
                return Some(self.at(current));
            }
            stack.extend(self.ix.children[current].iter().rev());
        }
        None
    }

    fn missing_text(&self) -> AnalysisError {
        AnalysisError::MissingText { kind: self.kind().to_string(), index: self.i }
    }

    /// Not source text: a mask where the client sent one, the token itself for an unnamed node, empty for a missing node.
    pub fn text(&self) -> Found<&'a str> {
        if let Some(found) = self.ix.tree.mask.get(&self.i.to_string()) {
            return Ok(found.as_str());
        }
        if self.ix.tree.flags[self.i] & MISSING != 0 {
            return Ok("");
        }
        if self.is_named() {
            return Err(self.missing_text());
        }
        Ok(self.kind())
    }

    /// The digest the client sent for this name or expression.
    pub fn digest(&self) -> Found<&'a str> {
        self.ix.tree.digest.get(&self.i.to_string()).map(String::as_str).ok_or_else(|| self.missing_text())
    }
}
