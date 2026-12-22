//! Every tunable value of the engine and the path-glob matcher the rules share. The numbers live here, on the server, and a client may
//! change only the file-selection settings in `OVERRIDABLE`; thresholds, weights and caps are never in a request.

use regex::Regex;
use serde_json::{Map, Value};

use crate::analysis::{Config, ConfigIn};

/// The only settings a client may send: file selection and conventions.
pub const OVERRIDABLE: [&str; 11] = [
    "allow_waivers",
    "detect_vendored_content",
    "vendored_path_globs",
    "generated_path_globs",
    "vendored_path_globs_extra",
    "generated_path_globs_extra",
    "generated_markers",
    "test_path_globs",
    "python_source_roots",
    "ts_path_aliases",
    "ts_base_url",
];

const TEST_GLOBS: [&str; 7] = ["**/test_*.py", "**/*_test.py", "**/conftest.py", "**/tests/**", "**/__tests__/**", "**/*.test.*", "**/*.spec.*"];
/// The vendored-folder patterns the engine starts from.
pub const VENDORED_GLOBS: [&str; 27] = [
    "**/node_modules/**",
    "**/dist/**",
    "**/build/**",
    "**/.next/**",
    "**/coverage/**",
    "**/vendor/**",
    "**/vendors/**",
    "**/vendored/**",
    "**/_vendor/**",
    "**/third_party/**",
    "**/third-party/**",
    "**/bower_components/**",
    "**/jspm_packages/**",
    "**/site-packages/**",
    "**/.venv/**",
    "**/venv/**",
    "**/.tox/**",
    "**/__pypackages__/**",
    "**/.nuxt/**",
    "**/.output/**",
    "**/.svelte-kit/**",
    "**/.angular/**",
    "**/storybook-static/**",
    "**/wwwroot/lib/**",
    "**/static/**/vendor*/**",
    "**/public/**/vendor*/**",
    "**/assets/**/vendor*/**",
];
/// The generated-file patterns the engine starts from.
pub const GENERATED_GLOBS: [&str; 11] = [
    "**/*.d.ts",
    "**/__generated__/**",
    "**/*_pb2.py",
    "**/*_pb2_grpc.py",
    "**/*.generated.*",
    "**/*.min.js",
    "**/*.min.mjs",
    "**/*.min.cjs",
    "**/*-min.js",
    "**/*.bundle.js",
    "**/*.chunk.js",
];

/// One compiled list of path globs.
#[derive(Debug)]
pub struct Globs(Vec<Regex>);

impl Globs {
    /// Compile the globs; a glob that cannot be compiled is an error for the caller to report.
    ///
    /// # Errors
    ///
    /// The message names the glob that is not valid.
    pub fn new(globs: &[String]) -> Result<Self, String> {
        globs.iter().map(|glob| compile(glob)).collect::<Result<Vec<_>, _>>().map(Globs)
    }

    /// True when the POSIX path matches any glob in the list.
    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        self.0.iter().any(|regex| regex.is_match(path))
    }
}

/// `**/` also matches zero folders, `*` and `?` never cross `/`: the same three replacements, in the same order, as the Python matcher.
fn compile(glob: &str) -> Result<Regex, String> {
    let pattern =
        regex::escape(glob).replace(r"\*\*/", "(?:.*/)?").replace(r"/\*\*", "(?:/.*)?").replace(r"\*\*", ".*").replace(r"\*", "[^/]*").replace(r"\?", "[^/]");
    Regex::new(&format!("^(?:{pattern})$")).map_err(|error| format!("{glob:?} is not a valid path pattern ({error})"))
}

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

/// One language family's flag thresholds, for each rating mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Family {
    pub master: f64,
    pub nesting: f64,
    /// The coupling limit (not scaled by the strictness level).
    pub coupling: i64,
}

/// The flag thresholds of both language families: Python, and JavaScript with TypeScript.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub python: Family,
    pub script: Family,
}

impl Limits {
    /// The family a wire language belongs to: `python`, or anything else (`javascript`, `typescript`, `tsx`).
    #[must_use]
    pub fn family(&self, language: &str) -> Family {
        if language == "python" {
            self.python
        } else {
            self.script
        }
    }
}

/// The engine's settings for one request.
#[derive(Debug)]
pub struct Settings {
    pub line_threshold: i64,
    pub async_boundary_threshold: usize,
    /// The flag thresholds in force for the file being analyzed: one family's (see [`Settings::for_language`]).
    pub semantic_path_flag_threshold: f64,
    pub nesting_flag_threshold: f64,
    /// Both families' thresholds, for what spans files (the summary, the response).
    pub limits: Limits,
    pub rating_nesting: bool,
    pub fragmentation_avg_import_threshold: f64,
    pub fragmentation_min_files: usize,
    pub fragmentation_flat_penalty: f64,
    pub max_decisions_per_function: i64,
    pub max_function_score: i64,
    pub max_file_weight: i64,
    pub fragmentation_small_group_files: usize,
    pub fragmentation_small_group_imports: f64,
    pub fragmentation_small_file_lines: f64,
    pub coupling_min_lines: i64,
    pub wrapper_max_branches: i64,
    pub wrapper_max_lines: i64,
    pub wrapper_min_functions: usize,
    pub wrapper_free_density: f64,
    pub wrapper_tax_max_points: f64,
    pub namespace_min_files: usize,
    pub namespace_max_providers: usize,
    pub purity_score_fail_threshold: i64,
    pub effective_line_width: usize,
    pub max_error_coverage: f64,
    pub max_file_bytes: usize,
    pub max_line_chars: usize,
    pub allow_waivers: bool,
    pub detect_vendored_content: bool,
    pub vendored: Globs,
    pub generated: Globs,
    pub tests: Globs,
    pub walk: Config,
}

impl Settings {
    /// The server's own values at standard strictness.
    ///
    /// # Errors
    ///
    /// Never for the built-in globs; the signature is shared with [`Settings::from_request`].
    pub fn standard() -> Result<Self, String> {
        Self::from_request("standard", &Map::new())
    }

    /// The server's values with the client's allowed overrides applied, then scaled to the strictness `level`.
    ///
    /// # Errors
    ///
    /// A message for the first override that is not allowed or has the wrong type.
    pub fn from_request(level: &str, overrides: &Map<String, Value>) -> Result<Self, String> {
        let refused: Vec<&str> = overrides.keys().map(String::as_str).filter(|key| !OVERRIDABLE.contains(key)).collect();
        if !refused.is_empty() {
            return Err(format!("these config keys cannot be set on the server: {}", refused.join(", ")));
        }
        let list = |key: &str, default: &[&str]| string_list(overrides, key, default);
        // `*_extra` adds patterns (a repository's own .gitattributes) to the defaults or to a replacement list
        let with_extra = |key: &str, default: &[&str]| -> Result<Vec<String>, String> {
            Ok(list(key, default)?.into_iter().chain(string_list(overrides, &format!("{key}_extra"), &[])?).collect())
        };
        let globs = (
            Globs::new(&with_extra("vendored_path_globs", &VENDORED_GLOBS)?)?,
            Globs::new(&with_extra("generated_path_globs", &GENERATED_GLOBS)?)?,
            Globs::new(&list("test_path_globs", &TEST_GLOBS)?)?,
        );
        let mut settings = Self::defaults(level_factor(level), globs);
        settings.allow_waivers = boolean(overrides, "allow_waivers")?.unwrap_or(true);
        settings.detect_vendored_content = boolean(overrides, "detect_vendored_content")?.unwrap_or(true);
        Ok(settings)
    }

    /// The server's own values, scaled by the strictness `factor`, over the given path globs (vendored, generated, tests).
    fn defaults(factor: f64, globs: (Globs, Globs, Globs)) -> Self {
        Self {
            line_threshold: 800,
            async_boundary_threshold: 3,
            semantic_path_flag_threshold: PYTHON.master * factor,
            nesting_flag_threshold: PYTHON.nesting * factor,
            limits: Limits {
                python: Family { master: PYTHON.master * factor, nesting: PYTHON.nesting * factor, ..PYTHON },
                script: Family { master: SCRIPT.master * factor, nesting: SCRIPT.nesting * factor, ..SCRIPT },
            },
            rating_nesting: false,
            fragmentation_avg_import_threshold: 4.0,
            fragmentation_min_files: 3,
            fragmentation_flat_penalty: 25.0,
            max_decisions_per_function: 30,
            max_function_score: 100,
            max_file_weight: 600,
            fragmentation_small_group_files: 4,
            fragmentation_small_group_imports: 2.0,
            fragmentation_small_file_lines: 60.0,
            coupling_min_lines: 40,
            wrapper_max_branches: 1,
            wrapper_max_lines: 4,
            wrapper_min_functions: 6,
            wrapper_free_density: 0.6,
            wrapper_tax_max_points: 15.0,
            namespace_min_files: 2,
            namespace_max_providers: 2,
            purity_score_fail_threshold: 40,
            effective_line_width: 40,
            max_error_coverage: 0.05,
            max_file_bytes: 1_000_000,
            max_line_chars: 5000,
            allow_waivers: true,
            detect_vendored_content: true,
            vendored: globs.0,
            generated: globs.1,
            tests: globs.2,
            walk: walk_config(),
        }
    }

    /// The flag threshold for the active rating mode.
    #[must_use]
    pub const fn active_threshold(&self) -> f64 {
        if self.rating_nesting {
            self.nesting_flag_threshold
        } else {
            self.semantic_path_flag_threshold
        }
    }

    /// These settings with `language`'s family's thresholds in force, for analyzing one file of that language.
    #[must_use]
    pub fn for_language(mut self, language: &str) -> Self {
        let family = self.limits.family(language);
        (self.semantic_path_flag_threshold, self.nesting_flag_threshold) = (family.master, family.nesting);
        self
    }

    /// The flag threshold for a file of `language` in the active rating mode.
    #[must_use]
    pub fn threshold_for(&self, language: &str) -> f64 {
        let family = self.limits.family(language);
        if self.rating_nesting {
            family.nesting
        } else {
            family.master
        }
    }

    /// The coupling limit for a file of `language`: Python's, or JavaScript and TypeScript's.
    #[must_use]
    pub fn coupling_limit(&self, language: &str) -> i64 {
        self.limits.family(language).coupling
    }

    /// `"master"` or `"nesting"`.
    #[must_use]
    pub const fn rating_mode(&self) -> &'static str {
        if self.rating_nesting {
            "nesting"
        } else {
            "master"
        }
    }
}

/// The flag thresholds: half the 95th percentile of each rating over the functions of established projects (16 Python, 12 JavaScript
/// and TypeScript; product code only; `research/calibration/fit.py`, 25 November 2026). The 95th percentile itself (Python 3,100 / 508,
/// JavaScript and TypeScript 4,455 / 714) proved too lenient as a guardrail, so since 26 November 2026 the default is what the `strict`
/// level was (about 8% of real functions over the limit). Before both: 648 and 162 from two synthetic fixtures (about 11%).
///
/// The coupling limits: the 95th percentile of coupling weight over the files of at least 40 effective lines in the same projects, each
/// scored as one request (fitted 25 November 2026, `research/calibration/fit.py coupling`), replacing 12 from the racing-game fixture,
/// which flagged 21% of real Python files and 12% of JavaScript and TypeScript ones.
const PYTHON: Family = Family { master: 1550.0, nesting: 254.0, coupling: 28 };
const SCRIPT: Family = Family { master: 2227.5, nesting: 357.0, coupling: 22 };

fn level_factor(level: &str) -> f64 {
    match level {
        "relaxed" => 3.0,
        "strict" => 0.5,
        _ => 1.0,
    }
}

fn boolean(overrides: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match overrides.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("invalid config: {key}: Input should be a valid boolean")),
    }
}

fn string_list(overrides: &Map<String, Value>, key: &str, default: &[&str]) -> Result<Vec<String>, String> {
    let Some(value) = overrides.get(key) else { return Ok(owned(default)) };
    let items = value.as_array().ok_or_else(|| format!("invalid config: {key}: Input should be a valid list"))?;
    items.iter().map(|item| item.as_str().map(ToString::to_string).ok_or_else(|| format!("invalid config: {key}: Input should be a valid string"))).collect()
}

fn walk_config() -> Config {
    Config::new(ConfigIn {
        score_cap: 1_000_000,
        lazy_children_threshold: 512,
        max_children: 50_000,
        count_optional_calls: false,
        control_flow_booleans: true,
        async_listener_methods: owned(&["on", "once", "addListener", "addEventListener", "subscribe", "consume", "process", "onSnapshot"]),
        async_constructors: owned(&["WebSocket", "WebSocketServer", "EventSource", "Worker"]),
        py_async_listener_methods: owned(&["subscribe", "consume", "basic_consume", "on", "add_listener", "add_event_handler"]),
        py_async_decorators: owned(&["task", "shared_task", "websocket", "on_event", "subscriber"]),
        py_async_constructors: owned(&["KafkaConsumer", "AIOKafkaConsumer", "Consumer", "WebSocketApp"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Globs follow the python rules.
    #[test]
    fn test_glob_rules() {
        let globs = Globs::new(&owned(&["**/node_modules/**", "**/*.min.js", "**/static/**/vendor*/**"])).unwrap();
        assert!(globs.matches("node_modules/a/b.js") && globs.matches("src/node_modules/x.js") && globs.matches("a/b.min.js"));
        assert!(globs.matches("static/x/vendor-lib/y.js") && !globs.matches("src/app.js"));
    }

    // Levels scale the threshold and overrides are limited.
    #[test]
    fn test_levels_overrides() {
        let relaxed = Settings::from_request("relaxed", &Map::new()).unwrap();
        assert!((relaxed.semantic_path_flag_threshold - 4650.0).abs() < f64::EPSILON, "Python's threshold, times 3");
        let script = Settings::from_request("standard", &Map::new()).unwrap().for_language("tsx");
        assert!((script.semantic_path_flag_threshold - 2227.5).abs() < f64::EPSILON && (script.threshold_for("python") - 1550.0).abs() < f64::EPSILON);
        assert_eq!((script.coupling_limit("python"), script.coupling_limit("javascript")), (28, 22));
        let mut bad = Map::new();
        bad.insert("score_cap".to_string(), Value::from(1));
        assert!(Settings::from_request("standard", &bad).unwrap_err().contains("score_cap"));
    }
}
