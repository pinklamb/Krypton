//! One file: skip it, refuse it, fail it closed, or measure it and apply the per-file rules. Mirrors `_analyze_file` in `engine/run.py`.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::{HashMap, HashSet};

use super::check::{skeleton_length, waivers_of};
use super::error::ScoreError;
use super::exemptions::{exempt_reason, Waivers};
use super::format::round_even;
use super::hints::{function_hints, Hint, Walked};
use super::lines::{Altered, LineShape, LineWeights, Shape};
use super::request::ScoreFile;
use super::result::{FileFinding, FunctionFinding};
use super::rules::{active_rating, flag_reason, over_points, overhead_points, overloaded, rating_master, rating_nesting};
use super::settings::Settings;
use super::unchecked::{Unchecked, FILE_TOO_LARGE, LINE_TOO_LONG, NODE_TOO_WIDE};
use crate::analysis::{AnalysisError, FileMetrics, FunctionStats, Prepared};

/// A file that was analyzed: its finding, what the walk found (none if it failed closed), its worst function and its hints.
pub struct Analyzed {
    pub finding: FileFinding,
    pub metrics: Option<FileMetrics>,
    pub worst: String,
    pub hints: Vec<Hint>,
}

/// What became of one file.
pub enum Outcome {
    Analyzed(Box<Analyzed>),
    Unchecked(Vec<Unchecked>),
}

/// The file as the rules read it.
pub struct Loaded<'a> {
    pub file: &'a ScoreFile,
    pub prepared: Prepared,
    pub shapes: Vec<LineShape>,
    pub cr: HashSet<usize>,
}

/// What the rules read about a file once its tree has been taken for the walk.
struct Facts {
    shapes: Vec<LineShape>,
    cr: HashSet<usize>,
}

/// The extension-based language of a path, or `None` if unsupported.
#[must_use]
pub fn language_for(path: &str) -> Option<&'static str> {
    let name = path.replace('\\', "/");
    let base = name.rsplit('/').next().unwrap_or("");
    let (_, extension) = base.rsplit_once('.').filter(|(stem, _)| stem.chars().any(|c| c != '.'))?;
    match extension.to_lowercase().as_str() {
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "py" => Some("python"),
        _ => None,
    }
}

fn to_count(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// The number of lines `text.splitlines()` would give for the skeleton (a trailing blank line without a final newline is not a line).
fn splitlines_count(file: &ScoreFile) -> usize {
    let lines = file.line_count();
    let last_cr = lines > 0 && file.cr.contains(&(lines - 1));
    let last_empty = file.lines().last().is_some_and(|line| line.length == 0);
    let ends_with_terminator = file.final_newline || last_cr || (lines >= 2 && last_empty);
    if skeleton_length(file) == 0 {
        return 0;
    }
    let terminators = lines.saturating_sub(1) + usize::from(file.final_newline) + usize::from(last_cr && !file.final_newline);
    terminators + usize::from(!ends_with_terminator)
}

fn physical_altered(line_count: usize, altered: &Altered) -> usize {
    altered
        .as_ref()
        .map_or(line_count, |lines| lines.iter().filter(|&&line| usize::try_from(line).is_ok_and(|number| (1..=line_count).contains(&number))).count())
}

fn size_refusals(name: &str, file: &ScoreFile, settings: &Settings) -> Vec<Unchecked> {
    let mut refused = Vec::new();
    for (hit, code) in [(file.bytes > settings.max_file_bytes, FILE_TOO_LARGE), (file.longest_line > settings.max_line_chars, LINE_TOO_LONG)] {
        if hit {
            refused.push(Unchecked { filename: name.to_string(), code, size: file.bytes, longest_line: file.longest_line });
        }
    }
    refused
}

fn function_finding(stats: &FunctionStats, weights: &LineWeights, altered: &Altered) -> FunctionFinding {
    let effective = to_count(round_even(weights.own_total(&stats.char_ranges, &None)));
    let effective_altered = to_count(round_even(weights.own_total(&stats.char_ranges, altered)));
    FunctionFinding {
        name: stats.name.clone(),
        start_line: stats.start_line,
        end_line: stats.end_line,
        score: stats.score,
        branches: stats.branches,
        max_depth: stats.max_depth,
        effective_lines: effective,
        effective_lines_altered: effective_altered,
        determinate_outputs: stats.determinate_outputs,
        outputs_effective: stats.outputs_effective,
        rating_master: rating_master(stats.branches, effective_altered, stats.outputs_effective),
        rating_nesting: rating_nesting(stats.score, effective_altered, stats.outputs_effective),
        nested: stats.max_depth >= 3,
        saturated: stats.saturated,
        exempt_reason: None,
        limit_ratio: 0.0,
    }
}

/// Analyze one file the path rules did not skip.
///
/// # Errors
///
/// A tree whose rules need text the client did not send is a 422; a rule that breaks its own invariant is a 500.
pub fn analyze_file(name: &str, loaded: Loaded, altered: &Altered, settings: &Settings) -> Result<Outcome, ScoreError> {
    let Loaded { file, prepared, shapes, cr } = loaded;
    let facts = Facts { shapes, cr };
    let refused = size_refusals(name, file, settings);
    if !refused.is_empty() {
        return Ok(Outcome::Unchecked(refused));
    }
    let text_len = skeleton_length(file);
    let (has_error, coverage) = prepared.error_measures(text_len);
    let shape = Shape { lines: &facts.shapes, cr: &facts.cr };
    if coverage > settings.max_error_coverage {
        return Ok(Outcome::Analyzed(Box::new(fail_closed(name, &facts, altered, settings, coverage))));
    }
    let in_test = settings.tests.matches(&name.replace('\\', "/"));
    let physical = facts.shapes.len().max(1);
    let is_python = file.language == super::request::Language::Python;
    let metrics = match prepared.walk(&settings.walk, name.to_string(), is_python, in_test, (physical, text_len)) {
        Ok(found) => found,
        Err(AnalysisError::TooWide) => {
            return Ok(Outcome::Unchecked(vec![Unchecked {
                filename: name.to_string(),
                code: NODE_TOO_WIDE,
                size: file.bytes,
                longest_line: file.longest_line,
            }]))
        }
        Err(AnalysisError::MissingText { kind, index }) => {
            return Err(ScoreError::tree(format!("the engine needs the text of node {index} ({kind}) but it was not sent"), format!("tree.text.{index}")))
        }
        Err(_) => return Err(ScoreError::internal()),
    };
    let weights = LineWeights::build(shape, &metrics.comment_spans, settings.effective_line_width, &metrics.statement_starts.iter().copied().collect());
    let ctx = Ctx { altered, settings };
    Ok(Outcome::Analyzed(Box::new(measured(name, file, metrics, &weights, (has_error, coverage), &ctx)?)))
}

/// What the rules need besides the file itself.
struct Ctx<'a> {
    altered: &'a Altered,
    settings: &'a Settings,
}

/// What a file's finding is built from.
struct Basis<'a> {
    name: &'a str,
    file: &'a ScoreFile,
    metrics: &'a FileMetrics,
    weights: &'a LineWeights,
    parse: (bool, f64),
}

fn heaviest<'a>(rows: &'a [FunctionFinding], settings: &Settings) -> Option<&'a FunctionFinding> {
    rows.iter().fold(None, |best: Option<&FunctionFinding>, row| match best {
        Some(current) if active_rating(current, settings) >= active_rating(row, settings) => Some(current),
        _ => Some(row),
    })
}

fn trivial_wrappers(functions: &[FunctionFinding], settings: &Settings) -> usize {
    let small = |lines: usize| i64::try_from(lines).is_ok_and(|lines| lines <= settings.wrapper_max_lines);
    functions.iter().filter(|function| function.branches <= settings.wrapper_max_branches && small(function.effective_lines)).count()
}

fn base_finding(basis: &Basis, functions: &[FunctionFinding], rating: f64, ctx: &Ctx) -> FileFinding {
    let (settings, altered, weights, metrics) = (ctx.settings, ctx.altered, basis.weights, basis.metrics);
    let line_count = weights.line_count();
    let trivial = trivial_wrappers(functions, settings);
    FileFinding {
        filename: basis.name.to_string(),
        line_count,
        async_boundary_count: metrics.async_boundary_count,
        cyclomatic_branches: metrics.cyclomatic_branches,
        lines_altered: physical_altered(line_count, altered),
        determinate_outputs: functions.iter().map(|function| function.outputs_effective).sum(),
        relative_import_count: 0,
        logic_complexity_rating: rating,
        flagged: false,
        flag_reason: None,
        language: basis.file.language.name().to_string(),
        effective_lines: weights.total(),
        effective_lines_altered: weights.altered_total(1, line_count, altered),
        nesting_score: metrics.nesting_score,
        max_depth: metrics.max_depth,
        parse_error: basis.parse.0,
        error_coverage: basis.parse.1,
        functions: functions.to_vec(),
        trivial_wrapper_count: trivial,
        overhead_tax: overhead_points(trivial, functions.len(), settings),
        coupling_weight: 0,
        change_frequency: None,
        heavy_lines_altered: 0,
        heavy_overshoot: 0.0,
        overshoot_points: 0.0,
    }
}

fn measured(name: &str, file: &ScoreFile, metrics: FileMetrics, weights: &LineWeights, parse: (bool, f64), ctx: &Ctx) -> Result<Analyzed, ScoreError> {
    let settings = ctx.settings;
    let mut functions: Vec<FunctionFinding> = metrics.functions.iter().map(|stats| function_finding(stats, weights, ctx.altered)).collect();
    mark_exempt(&mut functions, file, settings);
    let mut module = function_finding(&metrics.module, weights, ctx.altered);
    for row in functions.iter_mut().chain(std::iter::once(&mut module)) {
        row.limit_ratio = active_rating(row, settings) / settings.active_threshold();
    }
    let rated: Vec<FunctionFinding> = functions.iter().filter(|function| function.exempt_reason.is_none()).cloned().chain(std::iter::once(module)).collect();
    let worst = heaviest(&rated, settings).ok_or_else(ScoreError::internal)?;
    let basis = Basis { name, file, metrics: &metrics, weights, parse };
    let mut finding = base_finding(&basis, &functions, active_rating(worst, settings), ctx);
    finding.flag_reason = flag_reason(&finding, &rated, settings);
    finding.flagged = finding.flag_reason.is_some();
    weigh_heavy(&mut finding, &rated, settings);
    let walked = Walked { filename: name, functions: &metrics.functions, module: &metrics.module, branches: &metrics.branches, weights };
    let hints = function_hints(&walked, &rated, settings);
    let worst = worst.name.clone();
    Ok(Analyzed { finding, metrics: Some(metrics), worst, hints })
}

/// The file's flagged code for the purity score: its rated functions (top-level code included) over the threshold or a floor, their
/// effective altered lines and their overshoot, and the file rating's own overshoot.
#[allow(clippy::cast_precision_loss, reason = "line counts are far below 2^53")]
fn weigh_heavy(finding: &mut FileFinding, rated: &[FunctionFinding], settings: &Settings) {
    let threshold = settings.active_threshold();
    let heavy = rated.iter().filter(|row| active_rating(row, settings) > threshold || overloaded(row, settings));
    for row in heavy {
        finding.heavy_lines_altered = finding.heavy_lines_altered.saturating_add(row.effective_lines_altered);
        finding.heavy_overshoot = (row.effective_lines_altered as f64).mul_add(over_points(active_rating(row, settings), threshold), finding.heavy_overshoot);
    }
    finding.overshoot_points = over_points(finding.logic_complexity_rating, threshold);
}

fn mark_exempt(functions: &mut [FunctionFinding], file: &ScoreFile, settings: &Settings) {
    if !settings.allow_waivers {
        return;
    }
    let found: HashMap<usize, _> = waivers_of(file);
    let waivers = Waivers { found: &found, lines: splitlines_count(file) };
    for function in functions {
        function.exempt_reason = exempt_reason(Some(&waivers), function.start_line);
    }
}

/// Fail closed: not scored, counted as flagged, weighted by its non-blank lines.
fn fail_closed(name: &str, loaded: &Facts, altered: &Altered, settings: &Settings, coverage: f64) -> Analyzed {
    let shape = Shape { lines: &loaded.shapes, cr: &loaded.cr };
    let weights = LineWeights::build(shape, &[], settings.effective_line_width, &HashMap::new());
    let line_count = weights.line_count();
    let finding = FileFinding {
        filename: name.to_string(),
        line_count,
        async_boundary_count: 0,
        cyclomatic_branches: 0,
        lines_altered: physical_altered(line_count, altered),
        determinate_outputs: 0,
        relative_import_count: 0,
        logic_complexity_rating: 0.0,
        flagged: true,
        flag_reason: Some("unparseable"),
        language: language_for(name).unwrap_or("").to_string(),
        effective_lines: weights.total(),
        effective_lines_altered: weights.altered_total(1, line_count, altered),
        nesting_score: 0,
        max_depth: 0,
        parse_error: true,
        error_coverage: coverage,
        functions: Vec::new(),
        trivial_wrapper_count: 0,
        overhead_tax: 0.0,
        coupling_weight: 0,
        change_frequency: None,
        heavy_lines_altered: 0,
        heavy_overshoot: 0.0,
        overshoot_points: 0.0,
    };
    Analyzed { finding, metrics: None, worst: "<module>".to_string(), hints: Vec::new() }
}
