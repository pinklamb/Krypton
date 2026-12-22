//! Ratings, flag rules, fragmentation, the purity score and the conclusion. Mirrors `engine/rules.py`.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::format::round_half_up;
use super::result::{FileFinding, FunctionFinding};
use super::settings::Settings;

const MAX_OVERSHOOT_POINTS: f64 = 30.0;
const FLAG_RATIO_POINTS: f64 = 70.0;
/// The highest purity score: no measurement of structure is certain enough to call code perfect, so clean code scores 90, not 100.
pub const PURITY_CEILING: i64 = 90;

/// When several reasons apply, the flag takes the first in this order.
pub const FLAG_PRIORITY: [&str; 6] = ["unparseable", "concentration_rule", "semantic_path_logic", "function_overload", "file_overload", "coupling_hotspot"];

#[allow(clippy::cast_precision_loss, reason = "the products are far below 2^53 for any file the limits admit")]
fn quotient(numerator: i128, outputs: usize) -> f64 {
    numerator as f64 / outputs.max(1) as f64
}

/// Master rating, per function: branches squared times altered lines over outputs.
#[must_use]
pub fn rating_master(branches: i64, effective_lines_altered: usize, outputs_effective: usize) -> f64 {
    quotient(i128::from(branches) * i128::from(branches) * effective_lines_altered as i128, outputs_effective)
}

/// Nesting rating: the nesting score already grows quadratically for a deep nest.
#[must_use]
pub fn rating_nesting(score: i64, effective_lines_altered: usize, outputs_effective: usize) -> f64 {
    quotient(i128::from(score) * effective_lines_altered as i128, outputs_effective)
}

/// The function's rating in the active rating mode.
#[must_use]
pub fn active_rating(function: &FunctionFinding, settings: &Settings) -> f64 {
    combined(function.rating_master, function.rating_nesting, settings)
}

/// The higher of a function's two ratings, in the active mode's units: the depth-blind master rating (decisions squared times lines) and
/// the nesting rating (each decision weighted by its depth), the other one scaled by the ratio of the two thresholds. So a function is
/// over the limit when either rating is over its own threshold: ten `if`s nested ten deep, which the master rating rates like ten in a
/// row, are caught by the nesting rating (amended Nov 2026).
#[must_use]
pub fn combined(master: f64, nesting: f64, settings: &Settings) -> f64 {
    let scale = settings.semantic_path_flag_threshold / settings.nesting_flag_threshold;
    if settings.rating_nesting {
        nesting.max(master / scale)
    } else {
        master.max(nesting * scale)
    }
}

fn concentration(finding: &FileFinding, settings: &Settings) -> bool {
    i64::try_from(finding.effective_lines).is_ok_and(|lines| lines > settings.line_threshold)
        && finding.async_boundary_count > settings.async_boundary_threshold
}

/// A function over the decision or nesting-score floor, whatever its rating.
#[must_use]
pub const fn overloaded(row: &FunctionFinding, settings: &Settings) -> bool {
    row.branches >= settings.max_decisions_per_function || row.score >= settings.max_function_score
}

fn function_overload(rows: &[FunctionFinding], settings: &Settings) -> bool {
    rows.iter().any(|row| overloaded(row, settings))
}

/// The reasons that apply to a parsed file, in priority order: the first is the flag.
#[must_use]
pub fn flag_reason(finding: &FileFinding, rows: &[FunctionFinding], settings: &Settings) -> Option<&'static str> {
    let hits = [
        concentration(finding, settings),
        finding.logic_complexity_rating > settings.active_threshold(),
        function_overload(rows, settings),
        finding.nesting_score >= settings.max_file_weight,
    ];
    FLAG_PRIORITY[1..5].iter().zip(hits).find(|(_, hit)| *hit).map(|(name, _)| *name)
}

/// Whether a whole-file rule on the file's own content applies (concentration, or file overload), whatever reason the flag shows: a file
/// can show "semantic path" for a heavy function and still be too heavy as a whole, and then all its lines count. Coupling is left out on
/// purpose: by the spec it flags only a file nothing else flags, and its threshold has not been fitted on real projects (counting every
/// wired file as a whole cut well-known projects' scores by 20 to 30 points).
fn judged_whole(finding: &FileFinding, settings: &Settings) -> bool {
    concentration(finding, settings) || finding.nesting_score >= settings.max_file_weight
}

/// A file wired to more than the threshold of others and big enough to matter.
#[must_use]
pub fn coupling_hotspot(finding: &FileFinding, settings: &Settings) -> bool {
    let wired = i64::try_from(finding.coupling_weight).is_ok_and(|weight| weight > settings.coupling_limit(&finding.language));
    wired && i64::try_from(finding.effective_lines).is_ok_and(|lines| lines >= settings.coupling_min_lines)
}

/// Purity points for a file dense in trivial wrappers: zero under the free share, then linear up to the maximum.
#[must_use]
pub fn overhead_points(trivial: usize, total: usize, settings: &Settings) -> f64 {
    if total < settings.wrapper_min_functions {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss, reason = "function counts are far below 2^53")]
    let density = trivial as f64 / total as f64;
    let free = settings.wrapper_free_density;
    if density <= free {
        return 0.0;
    }
    settings.wrapper_tax_max_points.min(settings.wrapper_tax_max_points * (density - free) / (1.0 - free))
}

/// Whether the fragmentation rule fired, and the files in the group that triggered it.
#[derive(Debug)]
pub struct Fragmentation {
    pub triggered: bool,
    pub cluster: Vec<String>,
}

type Edges = BTreeSet<(String, String)>;

/// Density of the largest group of files that import each other.
#[must_use]
pub fn fragmentation(findings: &[FileFinding], edges: &Edges, settings: &Settings) -> Fragmentation {
    let nodes: BTreeSet<&str> = findings.iter().map(|finding| finding.filename.as_str()).collect();
    let internal: Edges = edges.iter().filter(|(source, target)| nodes.contains(source.as_str()) && nodes.contains(target.as_str())).cloned().collect();
    let groups = connected_groups(&nodes, &internal);
    let Some(largest) = groups.into_iter().max_by_key(|group| (group.len(), edge_count(group, &internal), group.clone())) else {
        return Fragmentation { triggered: false, cluster: Vec::new() };
    };
    let count = edge_count(&largest, &internal);
    let triggered = dense_group(&largest, count, settings) || shattered_group(&largest, count, findings, settings);
    Fragmentation { triggered, cluster: if triggered { largest.into_iter().collect() } else { Vec::new() } }
}

#[allow(clippy::cast_precision_loss, reason = "group sizes are far below 2^53")]
fn per_file(edges: usize, files: usize) -> f64 {
    edges as f64 / files as f64
}

fn dense_group(group: &BTreeSet<String>, edges: usize, settings: &Settings) -> bool {
    group.len() >= settings.fragmentation_min_files && per_file(edges, group.len()) > settings.fragmentation_avg_import_threshold
}

#[allow(clippy::cast_precision_loss, reason = "line counts are far below 2^53")]
fn shattered_group(group: &BTreeSet<String>, edges: usize, findings: &[FileFinding], settings: &Settings) -> bool {
    if group.len() < settings.fragmentation_small_group_files || per_file(edges, group.len()) <= settings.fragmentation_small_group_imports {
        return false;
    }
    let lines: Vec<usize> = findings.iter().filter(|finding| group.contains(&finding.filename)).map(|finding| finding.effective_lines).collect();
    (lines.iter().sum::<usize>() as f64 / lines.len() as f64) < settings.fragmentation_small_file_lines
}

fn edge_count(group: &BTreeSet<String>, edges: &Edges) -> usize {
    edges.iter().filter(|(source, _)| group.contains(source)).count()
}

/// Weakly connected components: import direction is ignored.
fn connected_groups(nodes: &BTreeSet<&str>, edges: &Edges) -> Vec<BTreeSet<String>> {
    let mut neighbours: HashMap<&str, Vec<&str>> = nodes.iter().map(|&node| (node, Vec::new())).collect();
    for (source, target) in edges {
        neighbours.entry(source.as_str()).or_default().push(target.as_str());
        neighbours.entry(target.as_str()).or_default().push(source.as_str());
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut groups = Vec::new();
    for &start in nodes {
        if !seen.contains(start) {
            let group = reachable(start, &neighbours);
            seen.extend(group.iter().copied());
            groups.push(group.into_iter().map(ToString::to_string).collect());
        }
    }
    groups
}

fn reachable<'a>(start: &'a str, neighbours: &HashMap<&'a str, Vec<&'a str>>) -> BTreeSet<&'a str> {
    let mut group = BTreeSet::from([start]);
    let mut frontier = vec![start];
    while let Some(node) = frontier.pop() {
        for &next in neighbours.get(node).map_or(&[][..], Vec::as_slice) {
            if group.insert(next) {
                frontier.push(next);
            }
        }
    }
    group
}

/// 10 points per 10x over the threshold, capped at 30.
#[must_use]
pub fn over_points(rating: f64, threshold: f64) -> f64 {
    if rating <= threshold || threshold <= 0.0 {
        return 0.0;
    }
    MAX_OVERSHOOT_POINTS.min(10.0 * (rating / threshold).log10())
}

/// Flags that judge a whole file rather than some of its functions: all of such a file's lines count as flagged.
const WHOLE_FILE_FLAGS: [&str; 4] = ["unparseable", "concentration_rule", "file_overload", "coupling_hotspot"];

/// What a file contributes to the purity score, out of `weight` lines.
struct Share {
    flagged: f64,
    overshoot: f64,
    overhead: f64,
}

/// One file's share. A file flagged as a whole counts all its lines (an unparseable one with the full overshoot); otherwise only its heavy
/// functions' lines count, and the overshoot is theirs, weighted by their lines. With no altered lines anywhere each file weighs 1 and
/// counts as a whole.
#[allow(clippy::cast_precision_loss, reason = "weights are line counts, far below 2^53")]
fn share(finding: &FileFinding, weight: usize, whole_files: bool, settings: &Settings) -> Share {
    let weight = weight as f64;
    let overhead = weight * finding.overhead_tax;
    if finding.flag_reason == Some("unparseable") {
        return Share { flagged: weight, overshoot: weight * MAX_OVERSHOOT_POINTS, overhead };
    }
    let whole_flag = finding.flag_reason.is_some_and(|reason| WHOLE_FILE_FLAGS.contains(&reason)) || (finding.flagged && judged_whole(finding, settings));
    if whole_files || whole_flag {
        let flagged = if finding.flagged { weight } else { 0.0 };
        return Share { flagged, overshoot: weight * finding.overshoot_points, overhead };
    }
    let flagged = if finding.flagged { weight.min(finding.heavy_lines_altered as f64) } else { 0.0 };
    Share { flagged, overshoot: finding.heavy_overshoot.min(weight * MAX_OVERSHOOT_POINTS), overhead }
}

/// 100, less 70 times the share of altered lines in flagged code, less the overshoot and the wrapper tax (both per line), less the
/// fragmentation penalty, and never more than [`PURITY_CEILING`]. Flagged code is the heavy functions of a file, or the whole file for a
/// whole-file flag.
#[must_use]
#[allow(clippy::cast_precision_loss, reason = "weights are line counts, far below 2^53")]
pub fn purity_score(findings: &[FileFinding], fragmented: bool, settings: &Settings) -> i64 {
    if findings.is_empty() {
        return PURITY_CEILING;
    }
    let whole_files = findings.iter().all(|finding| finding.effective_lines_altered == 0);
    let weight = |finding: &FileFinding| if whole_files { 1 } else { finding.effective_lines_altered };
    let total = findings.iter().map(weight).sum::<usize>() as f64;
    let shares: Vec<Share> = findings.iter().map(|finding| share(finding, weight(finding), whole_files, settings)).collect();
    let (flagged, overshoot, overhead) = shares.iter().fold((0.0, 0.0, 0.0), |sum, part| (sum.0 + part.flagged, sum.1 + part.overshoot, sum.2 + part.overhead));
    let mut score = FLAG_RATIO_POINTS.mul_add(-(flagged / total), 100.0) - overshoot / total - overhead / total;
    if fragmented {
        score -= settings.fragmentation_flat_penalty;
    }
    round_half_up(score.clamp(0.0, 100.0)).min(PURITY_CEILING)
}

/// Failure below `purity_score_fail_threshold`, else success.
#[must_use]
pub const fn conclusion(score: i64, settings: &Settings) -> &'static str {
    if score < settings.purity_score_fail_threshold {
        "failure"
    } else {
        "success"
    }
}

/// The undirected links between two different scanned files, whichever edge set they came from.
#[must_use]
pub fn links(names: &BTreeSet<String>, edge_sets: &[&Edges]) -> Edges {
    edge_sets.iter().flat_map(|set| set.iter()).filter(|(a, b)| a != b && names.contains(a) && names.contains(b)).cloned().collect()
}

/// Per file: distinct files it depends on plus distinct files that depend on it.
#[must_use]
pub fn coupling_weights(names: &BTreeSet<String>, links: &Edges) -> BTreeMap<String, usize> {
    let mut weights: BTreeMap<String, usize> = names.iter().map(|name| (name.clone(), 0)).collect();
    for (source, target) in links {
        *weights.entry(source.clone()).or_default() += 1;
        *weights.entry(target.clone()).or_default() += 1;
    }
    weights
}

#[cfg(test)]
mod tests {
    use serde_json::Map;

    use super::*;

    /// A Python file of `lines` effective altered lines, `heavy` of them in heavy functions with `overshoot` line-points, flagged for `reason`.
    fn file(lines: usize, heavy: usize, overshoot: f64, reason: Option<&'static str>) -> FileFinding {
        FileFinding {
            filename: "a.py".to_string(),
            line_count: lines,
            async_boundary_count: 0,
            cyclomatic_branches: 0,
            lines_altered: lines,
            determinate_outputs: 0,
            relative_import_count: 0,
            logic_complexity_rating: 0.0,
            flagged: reason.is_some(),
            flag_reason: reason,
            language: "python".to_string(),
            effective_lines: lines,
            effective_lines_altered: lines,
            nesting_score: 0,
            max_depth: 0,
            parse_error: false,
            error_coverage: 0.0,
            functions: Vec::new(),
            trivial_wrapper_count: 0,
            overhead_tax: 0.0,
            coupling_weight: 0,
            change_frequency: None,
            heavy_lines_altered: heavy,
            heavy_overshoot: overshoot,
            overshoot_points: 0.0,
        }
    }

    fn settings() -> Settings {
        Settings::from_request("standard", &Map::new()).unwrap()
    }

    // One heavy function in a big file costs its own lines, not the whole file's.
    #[test]
    fn test_heavy_lines_only() {
        let findings = [file(700, 300, 0.0, Some("semantic_path_logic")), file(300, 0, 0.0, None)];
        assert_eq!(purity_score(&findings, false, &settings()), 79, "100 - 70 x 300/1000");
    }

    // No score is above the ceiling: clean code, or nothing to score, is 90, not 100.
    #[test]
    fn test_ceiling() {
        assert_eq!(purity_score(&[file(1000, 0, 0.0, None)], false, &settings()), 90, "clean code");
        assert_eq!(purity_score(&[file(900, 100, 0.0, Some("semantic_path_logic")), file(100, 0, 0.0, None)], false, &settings()), 90, "93 is capped");
        assert_eq!(purity_score(&[], false, &settings()), 90, "nothing to score");
    }

    // A whole-file flag still costs every line of the file; overshoot is weighted by the heavy lines.
    #[test]
    fn test_whole_file_and_overshoot() {
        let whole = [file(500, 0, 0.0, Some("file_overload")), file(500, 0, 0.0, None)];
        assert_eq!(purity_score(&whole, false, &settings()), 65, "100 - 70 x 500/1000");
        let over = [file(1000, 300, 300.0 * 10.0, Some("semantic_path_logic"))];
        assert_eq!(purity_score(&over, false, &settings()), 76, "100 - 21 for the lines - 3 for 10 points over 300 of 1000 lines");
    }

    // A file shown as "semantic path" that is also too heavy as a whole (file overload) still costs every line.
    #[test]
    fn test_whole_behind_another_reason() {
        let mut heavy = file(500, 50, 0.0, Some("semantic_path_logic"));
        heavy.nesting_score = 600;
        assert_eq!(purity_score(&[heavy, file(500, 0, 0.0, None)], false, &settings()), 65, "all 500 lines, not the 50 heavy ones");
        let mut wired = file(500, 200, 0.0, Some("semantic_path_logic"));
        (wired.coupling_weight, wired.effective_lines) = (29, 500);
        assert_eq!(
            purity_score(&[wired, file(500, 0, 0.0, None)], false, &settings()),
            86,
            "coupling behind another reason does not count the whole file: 100 - 70 x 200/1000"
        );
    }

    // Either rating over its threshold puts a function over: master 2,000 and nesting 1,870 in JavaScript is 5.2x over by depth though the
    // master rating alone is under.
    #[test]
    fn test_either_rating() {
        let script = settings().for_language("javascript");
        let times = combined(2000.0, 1870.0, &script) / script.active_threshold();
        assert!((times - 1870.0 / 357.0).abs() < 1e-9 && times > 5.2, "over by depth: {times}");
        assert!((combined(9000.0, 100.0, &script) - 9000.0).abs() < f64::EPSILON, "the master rating when it is the higher");
    }

    // The thresholds are half each language family's 95th percentile, and levels scale them.
    #[test]
    fn test_thresholds() {
        let standard = settings();
        assert!((standard.threshold_for("python") - 1550.0).abs() < f64::EPSILON && (standard.threshold_for("typescript") - 2227.5).abs() < f64::EPSILON);
        assert!((over_points(31_000.0, 3100.0) - 10.0).abs() < 1e-9, "10 points per 10x");
        assert!(over_points(3000.0, 3100.0).abs() < f64::EPSILON, "under the threshold");
    }
}
