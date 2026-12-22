//! Is a received tree well formed? The same checks, in the same order, with the same messages and paths as the Python server's
//! `validate_tree`, so a client sees the same first problem whichever one answers. A tree is untrusted until this accepts it.

#![allow(
    clippy::indexing_slicing,
    reason = "check_sizes proves every array holds `n` entries, and check_parents that every parent is an earlier node, before any index here is used"
)]

use super::input::RawTree;

const MAX_MASK: usize = 256;
const DIGEST_LENGTH: usize = 16;

/// The first problem found: a message and the JSON path it concerns.
#[derive(Debug, PartialEq, Eq)]
pub struct TreeError {
    pub message: String,
    pub path: String,
}

type Check = Result<(), TreeError>;

fn bad(at: &str, array: &str, index: usize, message: &str) -> TreeError {
    TreeError { message: format!("{at}.{array}[{index}] {message}"), path: format!("{at}.{array}[{index}]") }
}

/// Check a received tree: array sizes, table indexes, parent order, geometry and text keys, in that order.
///
/// # Errors
///
/// Returns the first problem found as a [`TreeError`]: a message and the JSON path it concerns, the same as the Python server's validator gives.
pub fn validate_tree(tree: &RawTree, at: &str) -> Check {
    check_sizes(tree, at)?;
    check_tables(tree, at)?;
    check_parents(tree, at)?;
    check_geometry(tree, at)?;
    check_text(tree, at)
}

fn check_sizes(tree: &RawTree, at: &str) -> Check {
    let arrays = [
        ("kind", tree.kind.len()),
        ("field", tree.field.len()),
        ("parent", tree.parent.len()),
        ("flags", tree.flags.len()),
        ("start_line", tree.start_line.len()),
        ("start_col", tree.start_col.len()),
        ("start_index", tree.start_index.len()),
        ("end_line", tree.end_line.len()),
        ("end_col", tree.end_col.len()),
        ("end_index", tree.end_index.len()),
    ];
    for (name, length) in arrays {
        if tree.n < 1 || i64::try_from(length) != Ok(tree.n) {
            return Err(TreeError { message: format!("{at}.{name} has {length} entries, expected n = {}", tree.n), path: format!("{at}.{name}") });
        }
    }
    Ok(())
}

fn check_tables(tree: &RawTree, at: &str) -> Check {
    let (kinds, fields) = (i64::try_from(tree.kinds.len()).unwrap_or(i64::MAX), i64::try_from(tree.fields.len()).unwrap_or(i64::MAX));
    for index in 0..tree.kind.len() {
        let (kind, field, flags) = (tree.kind[index], tree.field[index], tree.flags[index]);
        if !(0..kinds).contains(&kind) {
            return Err(bad(at, "kind", index, &format!("= {kind} is outside the kinds table")));
        }
        if !(-1..fields).contains(&field) {
            return Err(bad(at, "field", index, &format!("= {field} is outside the fields table")));
        }
        if !(0..=15).contains(&flags) {
            return Err(bad(at, "flags", index, &format!("= {flags} is not a combination of the four flag bits")));
        }
    }
    Ok(())
}

/// Pre-order: each node's parent must be the previous node or one of its ancestors (so the path is a stack).
fn check_parents(tree: &RawTree, at: &str) -> Check {
    if tree.parent[0] != -1 {
        return Err(bad(at, "parent", 0, "= the root must have parent -1"));
    }
    let mut path = vec![0usize];
    for (index, &parent) in tree.parent.iter().enumerate().skip(1) {
        extend_path(&mut path, index, parent, at)?;
    }
    Ok(())
}

/// Make `parent` the end of the path of ancestors, then add `index`; refuse a parent that is not on the path.
fn extend_path(path: &mut Vec<usize>, index: usize, parent: i64, at: &str) -> Check {
    let earlier = usize::try_from(parent).ok().filter(|&found| found < index);
    let Some(parent) = earlier else {
        return Err(bad(at, "parent", index, &format!("= {parent} does not point to an earlier node")));
    };
    while path.last().is_some_and(|&last| last != parent) {
        path.pop();
    }
    if path.is_empty() {
        return Err(bad(at, "parent", index, &format!("= {parent} is not an ancestor of the previous node, so the order is not depth-first")));
    }
    path.push(index);
    Ok(())
}

/// Every node starts before it ends, sits inside its parent, and follows the previous sibling.
fn check_geometry(tree: &RawTree, at: &str) -> Check {
    let mut last_child_end = vec![0i64; tree.parent.len()];
    for index in 0..tree.parent.len() {
        check_range(tree, at, index)?;
        if tree.parent[index] >= 0 {
            check_inside(tree, at, index, &mut last_child_end)?;
        }
    }
    Ok(())
}

/// One node's own range: ordered offsets, and lines and columns that are not negative or reversed.
fn check_range(tree: &RawTree, at: &str, index: usize) -> Check {
    let (start, end) = (tree.start_index[index], tree.end_index[index]);
    if !(0 <= start && start <= end) {
        return Err(bad(at, "end_index", index, &format!("= {end} is before start_index {start}")));
    }
    let lines_ok = 0 <= tree.start_line[index] && tree.start_line[index] <= tree.end_line[index];
    if !(lines_ok && tree.start_col[index] >= 0 && tree.end_col[index] >= 0) {
        return Err(bad(at, "end_line", index, "has a negative or reversed line or column"));
    }
    Ok(())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "check_parents proved this parent is an earlier node")]
fn check_inside(tree: &RawTree, at: &str, index: usize, last_child_end: &mut [i64]) -> Check {
    let parent = tree.parent[index] as usize;
    let (start, end) = (tree.start_index[index], tree.end_index[index]);
    if start < tree.start_index[parent] || end > tree.end_index[parent] {
        return Err(bad(at, "start_index", index, &format!("..{end} is outside its parent's range")));
    }
    if start < last_child_end[parent] {
        return Err(bad(at, "start_index", index, &format!("= {start} overlaps the previous sibling")));
    }
    last_child_end[parent] = end;
    Ok(())
}

fn check_text(tree: &RawTree, at: &str) -> Check {
    check_map(tree.n, at, "mask", &tree.mask, MAX_MASK)?;
    check_map(tree.n, at, "digest", &tree.digest, DIGEST_LENGTH)?;
    for (key, value) in &tree.digest {
        let hex = value.chars().count() == DIGEST_LENGTH && value.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
        if !hex {
            return Err(TreeError { message: format!("{at}.digest[{key}] is not 16 hexadecimal characters"), path: format!("{at}.digest.{key}") });
        }
    }
    Ok(())
}

/// A sparse node-index -> string map: every key is a node, every value is short enough.
fn check_map(n: i64, at: &str, name: &str, values: &[(String, String)], longest: usize) -> Check {
    for (key, value) in values {
        if !is_node_index(key, n) {
            return Err(TreeError { message: format!("{at}.{name} has the key {}, which is not a node index", py_repr(key)), path: format!("{at}.{name}") });
        }
        if value.chars().count() > longest {
            return Err(TreeError { message: format!("{at}.{name}[{key}] is too long"), path: format!("{at}.{name}.{key}") });
        }
    }
    Ok(())
}

fn is_node_index(key: &str, n: i64) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_digit()) && key.parse::<u64>().is_ok_and(|number| i64::try_from(number).is_ok_and(|found| found < n))
}

/// `\xNN`, how Python's `repr` writes a control character.
fn hex_escape(c: char) -> String {
    format!("\\x{:02x}", u32::from(c))
}

/// A string as Python's `repr` writes it (single quotes unless the text has one and no double quote).
fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&hex_escape(c));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}
