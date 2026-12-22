//! The body of `POST /v1/score` as the server reads it (wire version 1). Unknown keys are refused, so a typo in a client cannot
//! silently change a score. Mirrors `krypton_server/wire_models.py`.

use std::collections::HashMap;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::error::ScoreError;
use super::lines::LineShape;
use crate::analysis::RawTree;

pub const WIRE_VERSION: i64 = 1;

#[derive(Debug, Deserialize)]
#[serde(from = "(usize, Vec<(usize, usize)>)")]
struct LineIn(LineShape);

impl From<(usize, Vec<(usize, usize)>)> for LineIn {
    fn from((length, runs): (usize, Vec<(usize, usize)>)) -> Self {
        Self(LineShape { length, runs })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waiver {
    pub comment_only: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flags {
    #[serde(default)]
    pub generated_marker: bool,
    #[serde(default)]
    pub vendored: Option<Vendored>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub enum Vendored {
    #[serde(rename = "vendored_path")]
    Path,
    #[serde(rename = "vendored_name")]
    Name,
    #[serde(rename = "vendored_content")]
    Content,
}

impl Vendored {
    /// The reason as the result reports it.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Path => "vendored_path",
            Self::Name => "vendored_name",
            Self::Content => "vendored_content",
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Javascript,
    Typescript,
    Tsx,
    Python,
}

impl Language {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Javascript => "javascript",
            Self::Typescript => "typescript",
            Self::Tsx => "tsx",
            Self::Python => "python",
        }
    }
}

/// One source file: its tree, its line shapes, and the facts the client computed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreFile {
    pub path: String,
    pub language: Language,
    pub bytes: usize,
    pub longest_line: usize,
    lines: Vec<LineIn>,
    #[serde(default)]
    pub cr: Vec<usize>,
    #[serde(default = "yes")]
    pub final_newline: bool,
    #[serde(default)]
    pub flags: Flags,
    #[serde(default)]
    pub altered_lines: Option<Vec<i64>>,
    #[serde(default)]
    pub change_frequency: Option<f64>,
    #[serde(default)]
    pub waivers: HashMap<String, Waiver>,
    #[serde(default)]
    pub imports: Vec<Vec<String>>,
    pub tree: RawTree,
}

const fn yes() -> bool {
    true
}

impl ScoreFile {
    /// The per-line shapes the client sent.
    #[must_use]
    pub fn shapes(&self) -> Vec<LineShape> {
        self.lines.iter().map(|line| line.0.clone()).collect()
    }

    /// How many physical lines the client described.
    #[must_use]
    pub const fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub(super) fn lines(&self) -> impl Iterator<Item = &LineShape> {
        self.lines.iter().map(|line| &line.0)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Relaxed,
    #[default]
    Standard,
    Strict,
}

impl Level {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Relaxed => "relaxed",
            Self::Standard => "standard",
            Self::Strict => "strict",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    #[default]
    Summary,
    Full,
}

impl Detail {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub detail: Detail,
    #[serde(default)]
    pub config: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreRequest {
    pub wire_version: i64,
    #[allow(dead_code, reason = "who is calling is for support and logs; it never reaches a score")]
    pub client: ClientInfo,
    #[serde(default)]
    pub options: Options,
    pub files: Vec<ScoreFile>,
}

/// Parse a body.
///
/// A body that is not JSON is `invalid_json` (400); JSON that is not a valid request is `invalid_request` (422), or
/// `unsupported_wire_version` (426) when it names a wire version this server does not speak.
///
/// # Errors
///
/// The [`ScoreError`] the contract gives the problem.
pub fn parse(raw: &[u8]) -> Result<ScoreRequest, ScoreError> {
    let mut deserializer = serde_json::Deserializer::from_slice(raw);
    let request: ScoreRequest = match serde_path_to_error::deserialize(&mut deserializer) {
        Ok(request) => request,
        Err(error) => return Err(refuse(raw, &error)),
    };
    request.check()?;
    Ok(request)
}

pub fn refuse(raw: &[u8], error: &serde_path_to_error::Error<serde_json::Error>) -> ScoreError {
    use serde_json::error::Category;
    if error.inner().classify() != Category::Data {
        return ScoreError::new(400, "invalid_json", "the body is not valid JSON", "");
    }
    if let Some(other) = other_version(raw) {
        return ScoreError::new(426, "unsupported_wire_version", format!("wire_version {other} is not supported; send {WIRE_VERSION}"), "wire_version");
    }
    let message = error.inner().to_string();
    let message = message.rsplit_once(" at line ").map_or(message.as_str(), |(head, _)| head).to_string();
    ScoreError::request(message.clone(), field_path(&error.path().to_string(), &message))
}

/// A body that names a wire version we do not speak: that is the real problem, not a field it could not match.
fn other_version(raw: &[u8]) -> Option<i64> {
    let value: Value = serde_json::from_slice(raw).ok()?;
    value.get("wire_version")?.as_i64().filter(|&version| version != WIRE_VERSION)
}

/// serde reports a missing field at its parent, and an unknown field already by name; the contract names the field itself.
fn field_path(path: &str, message: &str) -> String {
    let parent = if path == "." { String::new() } else { path.to_string() };
    let named = message.strip_prefix("missing field `").and_then(|rest| rest.split('`').next());
    match named {
        Some(name) if parent.is_empty() => name.to_string(),
        Some(name) => format!("{parent}.{name}"),
        None => parent,
    }
}

impl ScoreRequest {
    /// The constraints a type cannot say: lengths, ranges and patterns.
    fn check(&self) -> Result<(), ScoreError> {
        if self.client.name.chars().count() > 64 {
            return Err(ScoreError::request("String should have at most 64 characters", "client.name"));
        }
        if self.client.version.chars().count() > 32 {
            return Err(ScoreError::request("String should have at most 32 characters", "client.version"));
        }
        if self.files.is_empty() {
            return Err(ScoreError::request("List should have at least 1 item after validation, not 0", "files"));
        }
        self.files.iter().enumerate().try_for_each(|(number, file)| file.check(&format!("files[{number}]")))
    }
}

impl ScoreFile {
    fn check(&self, at: &str) -> Result<(), ScoreError> {
        if self.path.is_empty() {
            return Err(ScoreError::request("String should have at least 1 character", format!("{at}.path")));
        }
        if self.change_frequency.is_some_and(|value| !(0.0..=1.0).contains(&value)) {
            return Err(ScoreError::request("Input should be between 0 and 1", format!("{at}.change_frequency")));
        }
        if self.tree.n < 1 {
            return Err(ScoreError::request("Input should be greater than or equal to 1", format!("{at}.tree.n")));
        }
        let hex = Regex::new("^[0-9a-f]{16}$").map_err(|error| ScoreError::internal_from(&error))?;
        for (line, waiver) in &self.waivers {
            if waiver.reason.as_deref().is_some_and(|reason| !hex.is_match(reason)) {
                return Err(ScoreError::request("String should match pattern '^[0-9a-f]{16}$'", format!("{at}.waivers.{line}.reason")));
            }
        }
        Ok(())
    }
}
