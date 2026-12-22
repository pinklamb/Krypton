//! Effective lines: an effective line (any character outside whitespace and comments) weighs
//! `max(1, statements starting on it, ceil(chars / width))`. Mirrors `engine/lines.py`.
//!
//! The server never holds source text. Each line is rebuilt as a skeleton of the same shape (`x` for a visible character, a blank for
//! everything else), and every rule here gives the same answer on the skeleton as on the real text.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::{HashMap, HashSet};

/// One physical line as the client described it: its length and the `[start, end)` runs of visible characters.
#[derive(Debug, Clone)]
pub struct LineShape {
    pub length: usize,
    pub runs: Vec<(usize, usize)>,
}

/// What the client says about a file's text.
#[derive(Debug, Clone, Copy)]
pub struct Shape<'a> {
    pub lines: &'a [LineShape],
    pub cr: &'a HashSet<usize>,
}

/// (start line, start column, end line, end column), all 0-based, end exclusive.
pub type Span = [usize; 4];

/// Line numbers (1-based) a run counts; `None` means every line.
pub type Altered = Option<HashSet<i64>>;

/// Per-line effective weight with prefix sums, for any line range or altered subset.
#[derive(Debug)]
pub struct LineWeights {
    weights: Vec<usize>,
    prefix: Vec<usize>,
    starts: Vec<usize>,
    code: Vec<Vec<u8>>,
    code_chars: Vec<usize>,
}

fn skeleton(shape: &LineShape) -> Vec<u8> {
    let mut line = vec![b' '; shape.length];
    for &(start, end) in &shape.runs {
        line.iter_mut().take(end).skip(start).for_each(|byte| *byte = b'x');
    }
    line
}

/// The lines the text would split into: a file with no lines has one empty line.
fn physical(shape: Shape) -> Vec<Vec<u8>> {
    if shape.lines.is_empty() {
        return vec![Vec::new()];
    }
    shape.lines.iter().map(skeleton).collect()
}

/// The part of one line a (possibly multi-line) comment covers, as blanks. Python slice rules: a column past the end clamps.
fn blank_columns(line: &[u8], index: usize, span: Span) -> Vec<u8> {
    let [start_line, start_col, end_line, end_col] = span;
    let left = if index == start_line { start_col } else { 0 };
    let right = if index == end_line { end_col } else { line.len() };
    let mut blanked = line[..left.min(line.len())].to_vec();
    blanked.extend(std::iter::repeat_n(b' ', right.saturating_sub(left)));
    blanked.extend_from_slice(&line[right.min(line.len())..]);
    blanked
}

fn blank_out(lines: &[Vec<u8>], spans: &[Span]) -> Vec<Vec<u8>> {
    let mut code = lines.to_vec();
    for &span in spans {
        let last = span[2].min(code.len().saturating_sub(1));
        for (index, line) in code.iter_mut().enumerate().take(last + 1).skip(span[0]) {
            *line = blank_columns(line, index, span);
        }
    }
    code
}

fn stripped_length(shape: &LineShape) -> usize {
    match (shape.runs.first(), shape.runs.last()) {
        (Some(first), Some(last)) => last.1 - first.0,
        _ => 0,
    }
}

fn non_space(line: &[u8]) -> usize {
    line.iter().filter(|byte| !byte.is_ascii_whitespace()).count()
}

impl LineWeights {
    /// `statements` maps a 0-based line to the number of statements starting on it.
    #[must_use]
    pub fn build(shape: Shape, comment_spans: &[Span], width: usize, statements: &HashMap<usize, usize>) -> Self {
        let lines = physical(shape);
        let code = blank_out(&lines, comment_spans);
        let code_chars: Vec<usize> = code.iter().map(|line| non_space(line)).collect();
        let weights: Vec<usize> = (0..lines.len())
            .map(|index| {
                let length = shape.lines.get(index).map_or(0, stripped_length);
                if code_chars[index] == 0 {
                    return 0;
                }
                1.max(statements.get(&index).copied().unwrap_or(0)).max(length.div_ceil(width))
            })
            .collect();
        let starts: Vec<usize> = lines
            .iter()
            .enumerate()
            .scan(0, |offset, (index, line)| {
                let start = *offset;
                *offset += line.len() + usize::from(shape.cr.contains(&index)) + 1;
                Some(start)
            })
            .collect();
        let prefix = std::iter::once(0)
            .chain(weights.iter().scan(0, |sum, weight| {
                Some({
                    *sum += weight;
                    *sum
                })
            }))
            .collect();
        Self { weights, prefix, starts, code, code_chars }
    }

    /// Effective lines of the whole file.
    #[must_use]
    pub fn total(&self) -> usize {
        self.prefix[self.prefix.len() - 1]
    }

    /// How many physical lines the text has.
    #[must_use]
    pub const fn line_count(&self) -> usize {
        self.weights.len()
    }

    /// Sum over 1-based lines `start_line..=end_line`.
    #[must_use]
    pub fn range_total(&self, start_line: usize, end_line: usize) -> usize {
        let start = start_line.max(1) - 1;
        let end = end_line.min(self.weights.len());
        if end > start {
            self.prefix[end] - self.prefix[start]
        } else {
            0
        }
    }

    /// Effective lines in a range, counting only altered lines when a set is given.
    #[must_use]
    pub fn altered_total(&self, start_line: usize, end_line: usize, altered: &Altered) -> usize {
        let Some(lines) = altered else { return self.range_total(start_line, end_line) };
        lines.iter().filter_map(|&line| self.altered_weight(line, start_line, end_line)).sum()
    }

    fn altered_weight(&self, line: i64, start_line: usize, end_line: usize) -> Option<usize> {
        let line = usize::try_from(line).ok()?;
        (start_line <= line && line <= end_line && line <= self.weights.len()).then(|| self.weights[line - 1])
    }

    /// Effective lines owned by character spans (`start`, `end` exclusive). A line wholly inside a span counts in full; a line a span only
    /// partly covers counts by the share of its code characters the span holds.
    #[must_use]
    pub fn own_total(&self, spans: &[(usize, usize)], altered: &Altered) -> f64 {
        spans.iter().fold(0.0, |sum, &(start, end)| sum + self.span_total(start, end, altered))
    }

    fn span_total(&self, start: usize, end: usize, altered: &Altered) -> f64 {
        if end <= start || self.weights.is_empty() {
            return 0.0;
        }
        let (first, last) = (self.line_at(start), self.line_at(end - 1));
        if first == last {
            return self.partial(first, start, end, altered);
        }
        #[allow(clippy::cast_precision_loss, reason = "line weights are far below 2^53")]
        let between = self.whole(first + 1, last, altered) as f64;
        self.partial(first, start, end, altered) + between + self.partial(last, start, end, altered)
    }

    fn line_at(&self, offset: usize) -> usize {
        let after = self.starts.partition_point(|&start| start <= offset);
        after.saturating_sub(1).min(self.weights.len() - 1)
    }

    /// Weights of lines `first..stop` (0-based), counting only altered lines if a set is given.
    fn whole(&self, first: usize, stop: usize, altered: &Altered) -> usize {
        let Some(lines) = altered else { return self.prefix[stop] - self.prefix[first] };
        let inside = |&&line: &&i64| usize::try_from(line).is_ok_and(|number| first < number && number <= stop && number <= self.weights.len());
        lines.iter().filter(inside).filter_map(|&line| usize::try_from(line).ok()).map(|number| self.weights[number - 1]).sum()
    }

    /// One boundary line's weight times the share of its code characters inside `[start, end)`.
    fn partial(&self, index: usize, start: usize, end: usize, altered: &Altered) -> f64 {
        let weight = self.weights[index];
        let counted = altered.as_ref().is_none_or(|lines| i64::try_from(index + 1).is_ok_and(|number| lines.contains(&number)));
        if weight == 0 || !counted {
            return 0.0;
        }
        let line = &self.code[index];
        let low = start.saturating_sub(self.starts[index]).min(line.len());
        let high = end.saturating_sub(self.starts[index]).min(line.len()).max(low);
        #[allow(clippy::cast_precision_loss, reason = "counts are far below 2^53")]
        let share = (weight * non_space(&line[low..high])) as f64 / self.code_chars[index] as f64;
        share
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(length: usize, runs: &[(usize, usize)]) -> LineShape {
        LineShape { length, runs: runs.to_vec() }
    }

    // A long line weighs more and blank or comment lines weigh nothing.
    #[test]
    fn test_line_weights() {
        let lines = [line(10, &[(0, 10)]), line(0, &[]), line(100, &[(4, 100)]), line(8, &[(0, 8)])];
        let cr = HashSet::new();
        let weights = LineWeights::build(Shape { lines: &lines, cr: &cr }, &[[3, 0, 3, 8]], 40, &HashMap::new());
        assert_eq!(weights.weights, vec![1, 0, 3, 0]);
        assert_eq!((weights.total(), weights.range_total(2, 3), weights.line_count()), (4, 3, 4));
    }

    // Two functions on one line split its weight.
    #[test]
    fn test_shared_line() {
        let lines = [line(10, &[(0, 10)])];
        let cr = HashSet::new();
        let weights = LineWeights::build(Shape { lines: &lines, cr: &cr }, &[], 40, &HashMap::new());
        assert!((weights.own_total(&[(0, 5), (5, 10)], &None) - 1.0).abs() < 1e-12);
        assert!((weights.own_total(&[(0, 5)], &None) - 0.5).abs() < 1e-12);
    }
}
