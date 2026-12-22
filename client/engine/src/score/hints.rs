//! Refactoring hints: where a heavy function is heavy, and a fixed piece of advice for its shape. Mirrors `engine/hints.py` and
//! `engine/prediction.py`. A hint predicts nothing about the score and changes none.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use super::coupling::Partners;
use super::format::{fixed, general, percent};
use super::lines::LineWeights;
use super::result::{FileFinding, FunctionFinding};
use super::rules::{active_rating, combined, rating_master, rating_nesting};
use super::settings::Settings;
use crate::analysis::{Branch, FunctionStats};

const NESTED_DEPTH: i64 = 3;
const SEQUENTIAL_MIN: usize = 8;
const LONG_FUNCTION_LINES: usize = 60;
const SEQUENTIAL_KINDS: [&str; 4] = ["if_statement", "elif_clause", "switch_case", "case_clause"];
const PARTNERS_SHOWN: usize = 3;
const MIN_REGION_LINES: usize = 3;
const WHOLE_FUNCTION_SHARE: f64 = 0.9;

/// A hint's sentence and the block of lines it names.
type Described = (String, Option<(usize, usize)>);

/// One hint: how heavy it is (for ordering), its key, its text, and the block it names.
#[derive(Debug, Clone)]
pub struct Hint {
    pub rating: f64,
    pub key: String,
    pub text: String,
    pub region: Option<(usize, usize)>,
}

/// What a file's hints are computed from.
pub struct Walked<'a> {
    pub filename: &'a str,
    pub functions: &'a [FunctionStats],
    pub module: &'a FunctionStats,
    pub branches: &'a [Branch],
    pub weights: &'a LineWeights,
}

/// A hint for each function over the threshold or nested 3+ deep. `rows` are the rated rows (the module last), paired with the walk's
/// functions by position exactly as the Python engine pairs them.
#[must_use]
pub fn function_hints(walked: &Walked, rows: &[FunctionFinding], settings: &Settings) -> Vec<Hint> {
    let lines: Vec<usize> = walked.branches.iter().map(|branch| branch.line).collect();
    let stats = walked.functions.iter().chain(std::iter::once(walked.module));
    stats
        .zip(rows)
        .filter(|(_, row)| is_heavy(row, settings))
        .filter_map(|(stats, row)| {
            let (text, region) = hint(row, &own_branches(stats, walked.branches, &lines), walked.weights, settings)?;
            Some(Hint { rating: active_rating(row, settings), key: format!("{}:{} {}", walked.filename, row.start_line, row.name), text, region })
        })
        .collect()
}

const fn overloaded(row: &FunctionFinding, settings: &Settings) -> bool {
    row.branches >= settings.max_decisions_per_function || row.score >= settings.max_function_score
}

fn is_heavy(row: &FunctionFinding, settings: &Settings) -> bool {
    active_rating(row, settings) > settings.active_threshold() || row.nested || overloaded(row, settings)
}

/// What makes the function heavy, said first.
fn lead(row: &FunctionFinding, settings: &Settings) -> String {
    let over = active_rating(row, settings) / settings.active_threshold();
    let mut parts = Vec::new();
    if over > 1.0 {
        parts.push(format!("{}x over the threshold", fixed(over, 1)));
    }
    if row.branches >= settings.max_decisions_per_function {
        parts.push(format!("{} decisions (limit {})", row.branches, settings.max_decisions_per_function));
    }
    if row.score >= settings.max_function_score {
        parts.push(format!("nesting score {} (limit {})", row.score, settings.max_function_score));
    }
    parts.iter().map(|part| part.clone() + "; ").collect()
}

/// Hints about a whole file: coupling partners to cut, an over-budget file to split, wrappers to merge.
#[must_use]
pub fn file_hints(findings: &[FileFinding], partners: &Partners, settings: &Settings) -> Vec<Hint> {
    findings.iter().filter_map(|finding| file_hint(finding, partners, settings)).collect()
}

fn file_hint(finding: &FileFinding, partners: &Partners, settings: &Settings) -> Option<Hint> {
    match finding.flag_reason {
        Some("coupling_hotspot") => Some(coupling_hint(finding, partners)),
        Some("file_overload") => Some(budget_hint(finding, settings)),
        _ if finding.overhead_tax > 0.0 => Some(Hint {
            rating: finding.overhead_tax,
            key: finding.filename.clone(),
            text: format!(
                "{} of {} functions are trivial wrappers; merge them into their callers or give them real work",
                finding.trivial_wrapper_count,
                finding.functions.len()
            ),
            region: None,
        }),
        _ => None,
    }
}

#[allow(clippy::cast_precision_loss, reason = "a coupling weight is a small count")]
fn coupling_hint(finding: &FileFinding, partners: &Partners) -> Hint {
    let names: Vec<&str> = partners.get(&finding.filename).into_iter().flatten().take(PARTNERS_SHOWN).map(String::as_str).collect();
    let text = format!("tied to {} files, including {}; cut those dependencies first (events, narrower interfaces)", finding.coupling_weight, names.join(", "));
    Hint { rating: finding.coupling_weight as f64, key: finding.filename.clone(), text, region: None }
}

#[allow(clippy::cast_precision_loss, reason = "a nesting score is capped far below 2^53")]
fn budget_hint(finding: &FileFinding, settings: &Settings) -> Hint {
    let mut by_weight: Vec<&FunctionFinding> = finding.functions.iter().collect();
    by_weight.sort_by_key(|function| std::cmp::Reverse(function.score));
    let heaviest: Vec<&str> = by_weight.iter().take(PARTNERS_SHOWN).map(|function| function.name.as_str()).collect();
    let text = format!(
        "total nesting score {} is over the file budget of {}, so moving code between helpers will not lower it; split the file by responsibility, starting with {}",
        finding.nesting_score,
        settings.max_file_weight,
        heaviest.join(", ")
    );
    Hint { rating: finding.nesting_score as f64, key: finding.filename.clone(), text, region: None }
}

/// The decisions on the function's own lines (nested named functions excluded), in source order.
fn own_branches<'a>(stats: &FunctionStats, branches: &'a [Branch], lines: &[usize]) -> Vec<&'a Branch> {
    let mut own = Vec::new();
    for &(first, last) in &stats.line_ranges {
        let low = lines.partition_point(|&line| line < first);
        let high = lines.partition_point(|&line| line <= last);
        own.extend(&branches[low..high.max(low)]);
    }
    own
}

/// (sentence, block lines): where the weight is, advice for the shape, and the predicted effect.
fn hint(row: &FunctionFinding, own: &[&Branch], weights: &LineWeights, settings: &Settings) -> Option<Described> {
    let deepest = first_deepest(own)?;
    let total: i64 = own.iter().map(|branch| branch.weight()).sum();
    let best = best_region(own, deepest, total);
    let mut place = format!("deepest decision at line {} (depth {})", deepest.line, deepest.depth + 1);
    if let Some((region, held)) = best {
        let word = if region.line <= deepest.line && deepest.end_line <= region.end_line { "inside" } else { "and the heaviest block is" };
        #[allow(clippy::cast_precision_loss, reason = "decision weights are far below 2^53")]
        let share = held as f64 / total as f64;
        let holding = format!(", {word} lines {}-{} which hold {} of this function's decision weight", region.line, region.end_line, percent(share));
        place.push_str(&holding);
    }
    let text = format!("{}{place}; {}", lead(row, settings), advice(row, own, best.map(|(region, _)| region)));
    let Some((region, _)) = best else { return Some((text, None)) };
    let inside: Vec<&Branch> = own.iter().copied().filter(|branch| region.line <= branch.line && branch.end_line <= region.end_line).collect();
    let predicted = predict_extraction(row, &inside, region, weights, settings);
    Some((format!("{text}. {predicted}"), Some((region.line, region.end_line))))
}

/// The first branch with the greatest depth (Python's `max` keeps the first).
fn first_deepest<'a>(own: &[&'a Branch]) -> Option<&'a Branch> {
    own.iter().copied().fold(None, |best: Option<&Branch>, branch| match best {
        Some(current) if current.depth >= branch.depth => Some(current),
        _ => Some(branch),
    })
}

/// The block worth extracting, preferring one that contains the deepest decision, then the heaviest.
fn best_region<'a>(own: &[&'a Branch], deepest: &Branch, total: i64) -> Option<(&'a Branch, i64)> {
    let options = extractable_blocks(own, total);
    let key = |option: &(&Branch, i64)| (option.0.line <= deepest.line && deepest.line <= option.0.end_line, option.1);
    options.into_iter().fold(None, |best: Option<(&Branch, i64)>, option| match best {
        Some(current) if key(&current) >= key(&option) => Some(current),
        _ => Some(option),
    })
}

/// `(block, weight it holds)`: a few lines long, two or more decisions, not the whole function.
fn extractable_blocks<'a>(own: &[&'a Branch], total: i64) -> Vec<(&'a Branch, i64)> {
    let lines: Vec<usize> = own.iter().map(|branch| branch.line).collect();
    let prefix: Vec<i64> = std::iter::once(0)
        .chain(own.iter().scan(0, |sum, branch| {
            Some({
                *sum += branch.weight();
                *sum
            })
        }))
        .collect();
    own.iter()
        .copied()
        .filter_map(|block| {
            let low = lines.partition_point(|&line| line < block.line);
            let high = lines.partition_point(|&line| line <= block.end_line);
            let held = prefix[high] - prefix[low];
            worth_extracting(block, high - low, held, total).then_some((block, held))
        })
        .collect()
}

#[allow(clippy::cast_precision_loss, reason = "decision weights are far below 2^53")]
fn worth_extracting(block: &Branch, decisions: usize, held: i64, total: i64) -> bool {
    block.end_line + 1 - block.line >= MIN_REGION_LINES && decisions >= 2 && held as f64 <= WHOLE_FUNCTION_SHARE * total as f64
}

/// The advice for the function's shape; the first rule that fits wins.
fn advice(row: &FunctionFinding, own: &[&Branch], region: Option<&Branch>) -> String {
    let extract = region.map(|region| format!("move lines {}-{} into a helper", region.line, region.end_line));
    deep_advice(own, extract.as_deref())
        .or_else(|| chain_advice(own))
        .or_else(|| operator_advice(own))
        .or_else(|| long_advice(row, region))
        .or(extract)
        .unwrap_or_else(|| "decisions are spread over single lines; combine related conditions or return early".to_string())
}

fn deep_advice(own: &[&Branch], extract: Option<&str>) -> Option<String> {
    if own.iter().map(|branch| branch.depth).max()? + 1 < NESTED_DEPTH {
        return None;
    }
    Some(format!("invert conditions with early returns{}", extract.map_or_else(String::new, |text| format!(", or {text}"))))
}

fn chain_advice(own: &[&Branch]) -> Option<String> {
    let sequential = own.iter().filter(|branch| branch.depth == 0 && SEQUENTIAL_KINDS.contains(&branch.node_type.as_str())).count();
    (sequential >= SEQUENTIAL_MIN).then(|| format!("{sequential} sequential conditions: use a lookup table or dispatch map, or split by case group"))
}

fn operator_advice(own: &[&Branch]) -> Option<String> {
    let operators = own.iter().filter(|branch| branch.operator.is_some()).count();
    (operators * 2 >= own.len()).then(|| "mostly boolean operators: name the conditions as small predicate helpers".to_string())
}

fn long_advice(row: &FunctionFinding, region: Option<&Branch>) -> Option<String> {
    (row.effective_lines >= LONG_FUNCTION_LINES && region.is_none())
        .then(|| "long function with spread-out decisions: split it into steps at its natural sections".to_string())
}

/// One sentence: both ratings after extracting the block, and whether that clears the flag.
fn predict_extraction(row: &FunctionFinding, inside: &[&Branch], region: &Branch, weights: &LineWeights, settings: &Settings) -> String {
    let block_lines = weights.range_total(region.line, region.end_line);
    let parent_lines = row.effective_lines_altered.saturating_sub(block_lines) + 1;
    let (parent, helper) = predicted_ratings(row, inside, region, (parent_lines, block_lines + 1), settings);
    let threshold = settings.active_threshold();
    let verdict = if parent.max(helper) <= threshold { "clears the flag" } else { "still over the threshold" };
    format!("predicted after extracting: this function {}, helper {} (threshold {}), {verdict}", fixed(parent, 0), fixed(helper, 0), general(threshold))
}

/// `(parent, helper)` ratings after the extraction: both ratings of each, combined as the flag rule combines them.
fn predicted_ratings(row: &FunctionFinding, inside: &[&Branch], region: &Branch, lines: (usize, usize), settings: &Settings) -> (f64, f64) {
    let parent_score = (row.score - inside.iter().map(|branch| branch.weight()).sum::<i64>()).max(0);
    let helper_score: i64 = inside.iter().map(|branch| rebased_weight(branch, region.depth)).sum();
    let moved = i64::try_from(inside.len()).unwrap_or(i64::MAX);
    let parent = combined(
        rating_master((row.branches - moved).max(0), lines.0, row.outputs_effective),
        rating_nesting(parent_score, lines.0, row.outputs_effective),
        settings,
    );
    let helper = combined(rating_master(moved, lines.1, 1), rating_nesting(helper_score, lines.1, 1), settings);
    (parent, helper)
}

/// The decision's weight when the block's own depth becomes depth 0.
fn rebased_weight(branch: &Branch, base_depth: i64) -> i64 {
    if branch.operator.is_some() && !branch.control_flow {
        return 1;
    }
    (branch.depth - base_depth).max(0) + 1
}
