//! What one run produces. The field names and meanings are those of the Python `EngineResult` (`krypton/schemas.py`).

use std::collections::BTreeMap;

use serde::Serialize;

/// A hint's key and the first and last line of the block it names.
pub type Region = (String, [usize; 2]);

/// One function's measurements and both ratings.
#[derive(Debug, Clone, Serialize)]
pub struct FunctionFinding {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub score: i64,
    pub branches: i64,
    pub max_depth: i64,
    pub effective_lines: usize,
    pub effective_lines_altered: usize,
    pub determinate_outputs: usize,
    pub outputs_effective: usize,
    pub rating_master: f64,
    pub rating_nesting: f64,
    pub nested: bool,
    pub saturated: bool,
    pub exempt_reason: Option<String>,
    /// How many times over the limit it is (1.0 at the limit), by the higher of its two ratings against its file's language's thresholds.
    /// Worked out here and never sent: the response says it rounded, as `times_over_limit`.
    #[serde(skip_serializing)]
    pub limit_ratio: f64,
}

/// One file's measurements, flag and functions.
#[derive(Debug, Clone, Serialize)]
pub struct FileFinding {
    pub filename: String,
    pub line_count: usize,
    pub async_boundary_count: usize,
    pub cyclomatic_branches: i64,
    pub lines_altered: usize,
    pub determinate_outputs: usize,
    pub relative_import_count: usize,
    pub logic_complexity_rating: f64,
    pub flagged: bool,
    pub flag_reason: Option<&'static str>,
    pub language: String,
    pub effective_lines: usize,
    pub effective_lines_altered: usize,
    pub nesting_score: i64,
    pub max_depth: i64,
    pub parse_error: bool,
    pub error_coverage: f64,
    pub functions: Vec<FunctionFinding>,
    pub trivial_wrapper_count: usize,
    pub overhead_tax: f64,
    pub coupling_weight: usize,
    pub change_frequency: Option<f64>,
    /// Effective altered lines of the functions (and top-level code) over the threshold or a floor: the flagged code of the file. This and
    /// the two below are the purity formula's own inputs, so they are never in a response (and `log10` may differ in the last bit between
    /// the Rust and Python engines, which only the rounded purity hides).
    #[serde(skip_serializing)]
    pub heavy_lines_altered: usize,
    /// Those functions' overshoot points, each times its effective altered lines.
    #[serde(skip_serializing)]
    pub heavy_overshoot: f64,
    /// The file rating's overshoot points, for a file counted as a whole.
    #[serde(skip_serializing)]
    pub overshoot_points: f64,
}

/// A file that was not analyzed, and why.
#[derive(Debug, Clone, Serialize)]
pub struct SkippedFile {
    pub filename: String,
    pub reason: String,
}

/// Everything one run produces. `hints` keeps its heaviest-first order, so it is a list of pairs when it is serialized by hand.
#[derive(Debug, Serialize)]
pub struct EngineResult {
    pub purity_score: i64,
    /// Python's threshold in the active mode (kept for readers of the single number); `thresholds` has every language's.
    pub threshold: f64,
    pub thresholds: BTreeMap<String, f64>,
    pub check_conclusion: &'static str,
    pub rating_mode: &'static str,
    pub findings: Vec<FileFinding>,
    pub flagged_file_count: usize,
    pub skipped_file_count: usize,
    pub skipped_files: Vec<SkippedFile>,
    #[serde(serialize_with = "ordered_map")]
    pub hints: Vec<(String, String)>,
    #[serde(serialize_with = "ordered_regions")]
    pub hint_regions: Vec<Region>,
    pub progress: BTreeMap<String, String>,
    #[serde(serialize_with = "ordered_map")]
    pub errors: Vec<(String, String)>,
    pub ignored_generated_markers: Vec<String>,
    pub fragmentation_flagged: bool,
    pub fragmentation_cluster: Vec<String>,
    pub summary_markdown: String,
}

fn ordered_map<S: serde::Serializer>(pairs: &[(String, String)], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(pairs.iter().map(|(key, text)| (key, text)))
}

fn ordered_regions<S: serde::Serializer>(pairs: &[Region], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(pairs.iter().map(|(key, region)| (key, region)))
}
