//! The scoring engine: received trees in, an `EngineResult` out. Stage 2 of the Rust engine; each module mirrors one Python module and is
//! pinned to it by the parity scripts and the gate tests.
//!
//! | Module | Mirrors | Job |
//! |---|---|---|
//! | `request` | `wire_models.py` | the request body, strict |
//! | `check` | `scoring.py`, `wire_source.py` | version, limits, line shapes, trees |
//! | `settings` | `config.py` | every tunable value; clients may set only file selection |
//! | `lines` | `lines.py` | effective lines from line shapes |
//! | `file` | `run.py` | one file: skip, refuse, fail closed, or measure and flag |
//! | `rules` | `rules.py` | ratings, flags, fragmentation, purity, conclusion |
//! | `link` + `coupling` | `run.py`, `coupling.py` | imports and coupling across files |
//! | `exemptions` | `exemptions.py` | waivers |
//! | `hints` | `hints.py`, `prediction.py` | refactoring hints |
//! | `summary` | `summary.py` | the pull-request comment |
//! | `unchecked` | `unchecked.py` | refusals and their explanations |
//! | `shape` | `shape.py` | `summary` or `full` view |

#![allow(
    clippy::indexing_slicing,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

mod check;
mod coupling;
mod error;
mod exemptions;
mod file;
mod format;
mod hints;
mod lines;
mod link;
mod request;
mod result;
mod rules;
mod settings;
mod shape;
mod summary;
mod unchecked;

use std::collections::{HashMap, HashSet};

use file::{analyze_file, language_for, Analyzed, Loaded, Outcome};
use hints::Hint;
use lines::Altered;
use result::{EngineResult, FileFinding, SkippedFile};
use rules::{conclusion, fragmentation, purity_score};
use unchecked::{build_errors, Unchecked};

pub use check::{MAX_FILES, MAX_NODES_PER_FILE, MAX_NODES_PER_REQUEST};
pub use error::ScoreError;
pub use request::{parse, refuse, Detail, ScoreRequest, WIRE_VERSION};
pub use settings::{Settings, GENERATED_GLOBS, OVERRIDABLE, VENDORED_GLOBS};
pub use shape::shape_result;

/// What a request produced.
pub struct Scored {
    pub result: EngineResult,
    pub files: usize,
    pub nodes: i128,
}

/// Score a parsed request.
///
/// # Errors
///
/// The [`ScoreError`] the contract gives the first problem: wire version, limits, a malformed tree, a config the server will not take.
pub fn score(mut request: ScoreRequest) -> Result<Scored, ScoreError> {
    check::version_and_limits(&request)?;
    let configured = Settings::from_request(request.options.level.name(), &request.options.config);
    let nodes = request.files.iter().map(|file| i128::from(file.tree.n)).sum();
    let mut loaded = Vec::with_capacity(request.files.len());
    for (number, file) in request.files.iter_mut().enumerate() {
        let tree = std::mem::take(&mut file.tree);
        loaded.push(check::validate_file(file, tree, number)?);
    }
    let settings = configured.map_err(|message| ScoreError::request(message, "options.config"))?;
    // the same settings with JavaScript and TypeScript's thresholds in force; each file is analyzed with its own family's
    let script = Settings::from_request(request.options.level.name(), &request.options.config)
        .map_err(|message| ScoreError::request(message, "options.config"))?
        .for_language("javascript");
    let result = run(&request, loaded, (&settings, &script))?;
    Ok(Scored { result, files: request.files.len(), nodes })
}

/// Each file's altered lines by path.
type AlteredByPath<'a> = HashMap<&'a str, HashSet<i64>>;

/// `None` when no file carries altered lines (every line counts); else each file's set, or all its lines.
fn altered_lines(request: &ScoreRequest) -> Option<AlteredByPath<'_>> {
    if request.files.iter().all(|file| file.altered_lines.is_none()) {
        return None;
    }
    let every = |count: usize| (1..=i64::try_from(count).unwrap_or(i64::MAX)).collect();
    Some(
        request
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.altered_lines.as_ref().map_or_else(|| every(file.line_count()), |given| given.iter().copied().collect())))
            .collect(),
    )
}

/// The per-file path rules: unsupported extension, vendored path, generated path.
fn skip_reason(name: &str, settings: &Settings) -> Option<&'static str> {
    if language_for(name).is_none() {
        return Some("unsupported_extension");
    }
    if settings.vendored.matches(name) {
        return Some("vendored_path");
    }
    settings.generated.matches(name).then_some("generated_path")
}

struct Sorted {
    skipped: Vec<SkippedFile>,
    markers: Vec<String>,
    unchecked: Vec<Unchecked>,
    analyzed: Vec<Analyzed>,
}

/// `(settings, script)`: the request's settings with Python's thresholds in force, and the same with JavaScript and TypeScript's.
fn run(request: &ScoreRequest, prepared: Vec<crate::analysis::Prepared>, (settings, script): (&Settings, &Settings)) -> Result<EngineResult, ScoreError> {
    let altered = altered_lines(request);
    let mut order: Vec<usize> = (0..request.files.len()).collect();
    order.sort_by(|&a, &b| request.files[a].path.cmp(&request.files[b].path));
    let mut slots: Vec<Option<crate::analysis::Prepared>> = prepared.into_iter().map(Some).collect();
    let mut sorted = Sorted { skipped: Vec::new(), markers: Vec::new(), unchecked: Vec::new(), analyzed: Vec::new() };
    for number in order {
        let Some(tree) = slots[number].take() else { return Err(ScoreError::internal()) };
        let file = &request.files[number];
        let lines: Altered = altered.as_ref().map(|all| all.get(file.path.as_str()).cloned().unwrap_or_default());
        let own = if file.language.name() == "python" { settings } else { script };
        place(file, tree, &lines, own, &mut sorted)?;
    }
    Ok(finish(request, sorted, settings))
}

fn place(
    file: &request::ScoreFile,
    prepared: crate::analysis::Prepared,
    altered: &Altered,
    settings: &Settings,
    sorted: &mut Sorted,
) -> Result<(), ScoreError> {
    let name = file.path.as_str();
    let skip = skip_reason(name, settings).or_else(|| file.flags.vendored.filter(|_| settings.detect_vendored_content).map(request::Vendored::reason));
    if let Some(reason) = skip {
        sorted.skipped.push(SkippedFile { filename: name.to_string(), reason: reason.to_string() });
        return Ok(());
    }
    if file.flags.generated_marker {
        sorted.markers.push(name.to_string());
    }
    let loaded = Loaded { file, prepared, shapes: file.shapes(), cr: file.cr.iter().copied().collect() };
    match analyze_file(name, loaded, altered, settings)? {
        Outcome::Unchecked(items) => sorted.unchecked.extend(items),
        Outcome::Analyzed(item) => sorted.analyzed.push(*item),
    }
    Ok(())
}

fn finish(request: &ScoreRequest, mut sorted: Sorted, settings: &Settings) -> EngineResult {
    let imports: HashMap<String, Vec<Vec<String>>> = request.files.iter().map(|file| (file.path.clone(), file.imports.clone())).collect();
    let frequency: HashMap<String, f64> = request.files.iter().filter_map(|file| file.change_frequency.map(|value| (file.path.clone(), value))).collect();
    let linked = link::link(&mut sorted.analyzed, &imports, (!frequency.is_empty()).then_some(&frequency), settings);
    let findings: Vec<FileFinding> = sorted.analyzed.iter().map(|item| item.finding.clone()).collect();
    let fragmented = fragmentation(&findings, &linked.edges, settings);
    let score = purity_score(&findings, fragmented.triggered, settings);
    let ranked = ranked_hints(&sorted.analyzed, &findings, &linked.partners, settings);
    let mut result = EngineResult {
        purity_score: score,
        threshold: settings.active_threshold(),
        thresholds: ["python", "javascript", "typescript", "tsx"]
            .into_iter()
            .map(|language| (language.to_string(), settings.threshold_for(language)))
            .collect(),
        check_conclusion: conclusion(score, settings),
        rating_mode: settings.rating_mode(),
        flagged_file_count: findings.iter().filter(|finding| finding.flagged).count(),
        skipped_file_count: sorted.skipped.len(),
        skipped_files: sorted.skipped,
        hints: ranked.0,
        hint_regions: ranked.1,
        progress: std::collections::BTreeMap::new(),
        errors: build_errors(&sorted.unchecked, sorted.analyzed.len(), settings),
        ignored_generated_markers: sorted.markers,
        fragmentation_flagged: fragmented.triggered,
        fragmentation_cluster: fragmented.cluster,
        summary_markdown: String::new(),
        findings,
    };
    let worst: HashMap<&str, &str> = sorted.analyzed.iter().map(|item| (item.finding.filename.as_str(), item.worst.as_str())).collect();
    result.summary_markdown = summary::build(&result, settings, &worst);
    result
}

type Ranked = (Vec<(String, String)>, Vec<result::Region>);

/// The `hints` and `hint_regions` maps, heaviest hint first; a key that repeats keeps its first place and its last value.
fn ranked_hints(analyzed: &[Analyzed], findings: &[FileFinding], partners: &coupling::Partners, settings: &Settings) -> Ranked {
    let mut found: Vec<Hint> = analyzed.iter().flat_map(|item| item.hints.iter().cloned()).collect();
    found.extend(hints::file_hints(findings, partners, settings));
    found.sort_by(|a, b| b.rating.total_cmp(&a.rating));
    let mut texts: Vec<(String, String)> = Vec::new();
    let mut regions: Vec<result::Region> = Vec::new();
    for hint in found {
        upsert(&mut texts, &hint.key, hint.text.clone());
        if let Some(region) = hint.region {
            upsert(&mut regions, &hint.key, region.into());
        }
    }
    (texts, regions)
}

fn upsert<T>(pairs: &mut Vec<(String, T)>, key: &str, value: T) {
    match pairs.iter_mut().find(|(existing, _)| existing == key) {
        Some(slot) => slot.1 = value,
        None => pairs.push((key.to_string(), value)),
    }
}
