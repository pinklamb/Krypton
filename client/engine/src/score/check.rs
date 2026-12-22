//! What can be judged before anything is scored: the wire version, the size limits, unique paths, and each file's line shapes, references
//! and tree. Mirrors `krypton_server/scoring.py` and `wire_source.py`; the messages, codes and paths are the contract's.

use std::collections::{HashMap, HashSet};

use super::error::ScoreError;
use super::exemptions::Waiver;
use super::lines::LineShape;
use super::request::{ScoreFile, ScoreRequest, WIRE_VERSION};
use crate::analysis::{prepare, AnalysisError, Prepared};

pub const MAX_FILES: usize = 2000;
pub const MAX_NODES_PER_FILE: i128 = 500_000;
pub const MAX_NODES_PER_REQUEST: i128 = 3_000_000;
/// The most text one file may describe: a client that declares an absurd line length is refused before anything is built.
pub const MAX_SKELETON_CHARS: usize = 64_000_000;
const MAX_IMPORTS: usize = 20_000;
const MAX_CANDIDATES: usize = 64;

/// The wire version, the size limits and unique paths.
///
/// # Errors
///
/// 426 for another wire version, 413 for a request over the limits, 422 for a path sent twice.
pub fn version_and_limits(request: &ScoreRequest) -> Result<(), ScoreError> {
    if request.wire_version != WIRE_VERSION {
        let message = format!("wire_version {} is not supported; send {WIRE_VERSION}", request.wire_version);
        return Err(ScoreError::new(426, "unsupported_wire_version", message, "wire_version"));
    }
    if request.files.len() > MAX_FILES {
        return Err(ScoreError::too_large(format!("{} files; the limit is {MAX_FILES}", request.files.len()), "files"));
    }
    let total: i128 = request.files.iter().map(|file| i128::from(file.tree.n)).sum();
    if total > MAX_NODES_PER_REQUEST || request.files.iter().any(|file| i128::from(file.tree.n) > MAX_NODES_PER_FILE) {
        let message = format!("{total} nodes; the limits are {MAX_NODES_PER_FILE} per file and {MAX_NODES_PER_REQUEST} per request");
        return Err(ScoreError::too_large(message, "files"));
    }
    let paths: HashSet<&str> = request.files.iter().map(|file| file.path.as_str()).collect();
    if paths.len() != request.files.len() {
        return Err(ScoreError::request("the same path is sent twice", "files"));
    }
    Ok(())
}

/// How long the skeleton of the file's text is, from the line lengths alone (no string is built).
#[must_use]
pub fn skeleton_length(file: &ScoreFile) -> usize {
    let returns: HashSet<&usize> = file.cr.iter().collect();
    let lengths = file.lines().fold(0_usize, |sum, line| sum.saturating_add(line.length)); // a client's numbers: never wrap past the limit
    lengths.saturating_add(returns.len()).saturating_add(file.line_count().saturating_sub(1)).saturating_add(usize::from(file.final_newline))
}

/// Check the line shapes, the references to lines and the tree, in that order; the first problem is the one reported.
///
/// # Errors
///
/// The [`ScoreError`] for the first problem, with the path of the field it concerns.
pub fn validate_file(file: &ScoreFile, tree: crate::analysis::RawTree, number: usize) -> Result<Prepared, ScoreError> {
    let at = format!("files[{number}]");
    check_lines(file, &at)?;
    let prepared = prepare(tree, &format!("{at}.tree")).map_err(|error| match error {
        AnalysisError::Invalid { message, path } => ScoreError::tree(message, path),
        _ => ScoreError::internal(),
    })?;
    let (end_index, end_line) = prepared.root_end();
    if end_index > skeleton_length(file) || end_line > file.line_count() {
        return Err(ScoreError::tree(format!("{at}.tree reaches past the end of the file shape in `lines`"), format!("{at}.tree")));
    }
    Ok(prepared)
}

fn check_lines(file: &ScoreFile, at: &str) -> Result<(), ScoreError> {
    if skeleton_length(file) > MAX_SKELETON_CHARS {
        return Err(ScoreError::too_large(format!("{at}.lines describe more than {MAX_SKELETON_CHARS} characters"), format!("{at}.lines")));
    }
    file.lines().enumerate().try_for_each(|(number, line)| check_runs(number, line, at))?;
    check_references(file, at)
}

/// The visible-character runs of one line: inside the line, in order, not overlapping.
fn check_runs(number: usize, line: &LineShape, at: &str) -> Result<(), ScoreError> {
    let mut previous_end = 0;
    for &(start, end) in &line.runs {
        if !(previous_end <= start && start < end && end <= line.length) {
            let message = format!("{at}.lines[{number}] has a run ({start}, {end}) outside a line of {} characters or out of order", line.length);
            return Err(ScoreError::request(message, format!("{at}.lines[{number}]")));
        }
        previous_end = end;
    }
    Ok(())
}

/// The carriage-return lines and waiver lines must be lines of this file; imports are a modest number of short lists.
fn check_references(file: &ScoreFile, at: &str) -> Result<(), ScoreError> {
    let lines = file.line_count();
    if file.cr.iter().any(|&number| number >= lines) {
        return Err(ScoreError::request(format!("{at}.cr names a line that does not exist"), format!("{at}.cr")));
    }
    if file.waivers.keys().any(|key| !key.chars().all(|c| c.is_ascii_digit()) || key.parse::<usize>().map_or(true, |number| !(1..=lines).contains(&number))) {
        return Err(ScoreError::request(format!("{at}.waivers names a line that does not exist"), format!("{at}.waivers")));
    }
    if file.imports.len() > MAX_IMPORTS || file.imports.iter().any(|choice| choice.is_empty() || choice.len() > MAX_CANDIDATES) {
        let message = format!("{at}.imports must be at most {MAX_IMPORTS} lists of 1 to {MAX_CANDIDATES} paths");
        return Err(ScoreError::request(message, format!("{at}.imports")));
    }
    Ok(())
}

/// The waivers of a file by 1-based line number.
#[must_use]
pub fn waivers_of(file: &ScoreFile) -> HashMap<usize, Waiver> {
    file.waivers
        .iter()
        .filter_map(|(key, waiver)| Some((key.parse().ok()?, Waiver { comment_only: waiver.comment_only, reason: waiver.reason.clone() })))
        .collect()
}
