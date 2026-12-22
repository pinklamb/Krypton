//! The pull-request comment body. Mirrors `engine/summary.py`.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::HashMap;

use super::format::{fixed, general, percent, round_even};
use super::result::{EngineResult, FileFinding, FunctionFinding};
use super::settings::Settings;

const MAX_PR_HINTS: usize = 5;
const MAX_EXEMPT_SHOWN: usize = 8;

fn rule_name(reason: &str) -> &'static str {
    match reason {
        "concentration_rule" => "Concentration Rule",
        "coupling_hotspot" => "Coupling Hotspot",
        "function_overload" => "Function Overload",
        "file_overload" => "File Overload",
        "semantic_path_logic" => "Semantic Path Logic",
        _ => "Unparseable",
    }
}

/// The markdown body. `worst` maps a filename to the function whose rating flagged it.
#[must_use]
pub fn build(result: &EngineResult, settings: &Settings, worst: &HashMap<&str, &str>) -> String {
    let mut lines = vec![format!("### Krypton Structural Review -- Purity Score: {}%", result.purity_score), String::new()];
    lines.extend(flagged_table(result, settings, worst));
    lines.push(format!("{} of {} changed files flagged.", result.flagged_file_count, result.findings.len()));
    lines.push(distance_line(result));
    lines.extend(hints_section(&result.hints));
    for note in notices(result) {
        lines.push(String::new());
        lines.push(note);
    }
    lines.extend(unchecked_section(&result.errors));
    lines.join("\n") + "\n"
}

fn flagged_table(result: &EngineResult, settings: &Settings, worst: &HashMap<&str, &str>) -> Vec<String> {
    let flagged: Vec<&FileFinding> = result.findings.iter().filter(|finding| finding.flagged).collect();
    if flagged.is_empty() {
        return Vec::new();
    }
    let mut rows = vec!["| File | Issue | Rule |".to_string(), "|---|---|---|".to_string()];
    for finding in flagged {
        let function = worst.get(finding.filename.as_str()).copied().unwrap_or("<module>");
        rows.push(format!("| {} | {} | {} |", finding.filename, issue(finding, settings, function), rule_name(finding.flag_reason.unwrap_or(""))));
    }
    rows.push(String::new());
    rows
}

fn notices(result: &EngineResult) -> Vec<String> {
    [fragmentation_note(result), skipped_note(result), exempt_note(result), markers_note(result)].into_iter().flatten().collect()
}

fn fragmentation_note(result: &EngineResult) -> Option<String> {
    result.fragmentation_flagged.then(|| format!("Fragmentation: these files import each other heavily: {}.", result.fragmentation_cluster.join(", ")))
}

fn skipped_note(result: &EngineResult) -> Option<String> {
    if result.skipped_files.is_empty() {
        return None;
    }
    let shown: Vec<String> = result.skipped_files.iter().map(|skip| format!("{} ({})", skip.filename, skip.reason.replace('_', " "))).collect();
    Some(format!("Skipped: {}.", shown.join(", ")))
}

fn exempt_note(result: &EngineResult) -> Option<String> {
    let rows: Vec<String> = result
        .findings
        .iter()
        .flat_map(|finding| finding.functions.iter().filter_map(move |function| function.exempt_reason.as_ref().map(|reason| (finding, function, reason))))
        .map(|(finding, function, reason)| format!("{}:{} {} ({reason})", finding.filename, function.start_line, function.name))
        .collect();
    if rows.is_empty() {
        return None;
    }
    let more = if rows.len() > MAX_EXEMPT_SHOWN { format!(" and {} more", rows.len() - MAX_EXEMPT_SHOWN) } else { String::new() };
    Some(format!("Exempt from the gate: {}{more}.", rows.iter().take(MAX_EXEMPT_SHOWN).cloned().collect::<Vec<_>>().join(", ")))
}

fn markers_note(result: &EngineResult) -> Option<String> {
    (!result.ignored_generated_markers.is_empty())
        .then(|| format!("Generated markers ignored (path not in generated_path_globs): {}.", result.ignored_generated_markers.join(", ")))
}

fn issue(finding: &FileFinding, settings: &Settings, function: &str) -> String {
    match finding.flag_reason {
        Some("concentration_rule") => format!("{} effective lines, {} async boundaries", finding.effective_lines, finding.async_boundary_count),
        Some("semantic_path_logic") => {
            let threshold = general(settings.threshold_for(&finding.language));
            format!("Logic complexity {} (threshold {threshold}) in `{function}()`", round_even(finding.logic_complexity_rating))
        }
        Some("function_overload") => {
            format!("A function has {}+ decisions or a nesting score of {}+; split it by job", settings.max_decisions_per_function, settings.max_function_score)
        }
        Some("file_overload") => {
            format!("Total nesting score {} (budget {}); split the file by responsibility", finding.nesting_score, settings.max_file_weight)
        }
        Some("coupling_hotspot") => {
            format!("Coupled to {} other files (threshold {}); split its wiring", finding.coupling_weight, settings.coupling_limit(&finding.language))
        }
        Some("unparseable") => format!("{} of the file could not be parsed", percent(finding.error_coverage)),
        _ => "not analyzed".to_string(),
    }
}

fn counted(finding: &FileFinding) -> impl Iterator<Item = &FunctionFinding> {
    finding.functions.iter().filter(|function| function.exempt_reason.is_none())
}

fn distance_line(result: &EngineResult) -> String {
    let ratios: Vec<f64> = result.findings.iter().flat_map(|finding| ratios_of(result, finding)).collect();
    let over: Vec<f64> = ratios.iter().copied().filter(|&times| times > 1.0).collect();
    let limits = limits_text(result);
    if over.is_empty() {
        return format!("All {} functions are under the threshold ({limits}).", ratios.len());
    }
    let worst = over.iter().copied().fold(f64::MIN, f64::max);
    format!("{} of {} functions are over the threshold ({limits}); the worst is {}x over.", over.len(), ratios.len(), fixed(worst, 1))
}

/// How many times over the limit each counted function of a file is, and its top-level code when that is heavier than all of them.
fn ratios_of<'a>(result: &EngineResult, finding: &'a FileFinding) -> impl Iterator<Item = f64> + 'a {
    let limit = result.thresholds.get(&finding.language).copied().unwrap_or(result.threshold);
    let own = if limit > 0.0 { finding.logic_complexity_rating / limit } else { 0.0 };
    let heaviest = counted(finding).map(|function| function.limit_ratio).fold(0.0, f64::max);
    counted(finding).map(|function| function.limit_ratio).chain((own > heaviest).then_some(own))
}

/// The thresholds in force for the languages scored: one number, or one per language family.
fn limits_text(result: &EngineResult) -> String {
    let python = result.findings.iter().any(|finding| finding.language == "python");
    let script = result.findings.iter().any(|finding| finding.language != "python");
    let limit = |language: &str| general(result.thresholds.get(language).copied().unwrap_or(result.threshold));
    match (python, script) {
        (true, true) => format!("{} for Python, {} for JavaScript and TypeScript", limit("python"), limit("javascript")),
        (false, true) => limit("javascript"),
        _ => limit("python"),
    }
}

fn hints_section(hints: &[(String, String)]) -> Vec<String> {
    if hints.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![String::new(), "**Refactoring hints:**".to_string()];
    lines.extend(hints.iter().take(MAX_PR_HINTS).map(|(key, text)| format!("- `{key}`: {text}")));
    lines
}

fn unchecked_section(errors: &[(String, String)]) -> Vec<String> {
    if errors.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![String::new(), "**Not checked** (the purity score above does not include these files):".to_string()];
    lines.extend(errors.iter().map(|(code, text)| format!("- `{code}`: {text}")));
    lines
}
