//! Shape an `EngineResult` for the response: `summary` (the default) or `full`.
//!
//! `summary` keeps the scores, flags, hints and the markdown, and leaves out the raw metric columns (ratings, branch counts, effective
//! lines, nesting score, coupling weight, wrapper tax): they are the formula's inputs and outputs, and enough samples of them would let
//! someone fit it. `full` is the whole result, for a private network and development. The two numbers `summary` adds to what the formula-free view would carry
//! are a file's `line_count` and a function's `times_over_limit` (a ratio, which the pull-request comment already states for flagged functions).

use serde_json::{json, Map, Value};

use super::request::Detail;
use super::result::{EngineResult, FileFinding, FunctionFinding};

/// How many times over the limit a function is, to one decimal, for a function at or over it. The pull-request comment already says this for
/// every flagged function ("3.3x over the threshold"); the number is the ratio, never the rating or the limit.
fn times_over_limit(function: &FunctionFinding) -> Option<f64> {
    if function.exempt_reason.is_some() {
        return None;
    }
    let times = function.limit_ratio;
    (times >= 1.0).then(|| (times * 10.0).round_ties_even() / 10.0)
}

fn function_view(function: &FunctionFinding) -> Value {
    json!({
        "name": function.name, "start_line": function.start_line, "end_line": function.end_line, "score": function.score,
        "max_depth": function.max_depth, "nested": function.nested, "exempt_reason": function.exempt_reason,
        "times_over_limit": times_over_limit(function),
    })
}

fn file_view(finding: &FileFinding) -> Value {
    json!({
        "filename": finding.filename, "language": finding.language, "flagged": finding.flagged, "flag_reason": finding.flag_reason,
        "parse_error": finding.parse_error, "line_count": finding.line_count,
        "functions": finding.functions.iter().map(function_view).collect::<Vec<_>>(),
    })
}

fn ordered<T: serde::Serialize>(pairs: &[(String, T)]) -> Value {
    Value::Object(pairs.iter().map(|(key, value)| (key.clone(), serde_json::to_value(value).unwrap_or(Value::Null))).collect::<Map<String, Value>>())
}

/// The `result` object of the response.
///
/// # Errors
///
/// The result could not be written as JSON (never expected).
pub fn shape_result(result: &EngineResult, detail: Detail) -> Result<Value, serde_json::Error> {
    if detail == Detail::Full {
        return serde_json::to_value(result);
    }
    Ok(json!({
        "purity_score": result.purity_score,
        "check_conclusion": result.check_conclusion,
        "flagged_file_count": result.flagged_file_count,
        "files": result.findings.iter().map(file_view).collect::<Vec<_>>(),
        "skipped_files": result.skipped_files,
        "errors": ordered(&result.errors),
        "hints": ordered(&result.hints),
        "hint_regions": ordered(&result.hint_regions),
        "fragmentation_flagged": result.fragmentation_flagged,
        "fragmentation_cluster": result.fragmentation_cluster,
        "ignored_generated_markers": result.ignored_generated_markers,
        "summary_markdown": result.summary_markdown,
    }))
}
