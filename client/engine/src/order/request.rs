//! The body of `POST /v1/order` (wire version 1): the files of one prompt in the caller's order with their token counts, and which files
//! each recent commit touched. Paths and numbers only: no source text, commit messages or authors. Unknown keys are refused.

use std::collections::HashSet;

use serde::Deserialize;

use crate::score::{refuse, ScoreError, MAX_FILES, WIRE_VERSION};

/// The most commits of history one request may carry (the client sends about the latest 400).
pub const MAX_COMMITS: usize = 2000;
/// The most file names in the whole history (every commit's list added up).
pub const MAX_HISTORY_PATHS: usize = 500_000;
const MAX_PATH_BYTES: usize = 4096;
/// A file's token count may not pass this (about a thousand times more than any model reads at once); it keeps every sum exact.
pub const MAX_TOKENS: u64 = 1 << 40;

/// One file of the prompt.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderFile {
    pub path: String,
    pub tokens: u64,
}

/// A whole `POST /v1/order` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderRequest {
    pub wire_version: i64,
    /// The prompt's files in the order the caller would send them.
    pub files: Vec<OrderFile>,
    /// One entry per commit, oldest first: the paths that commit touched.
    pub history: Vec<Vec<String>>,
    /// Files with uncommitted changes right now.
    #[serde(default)]
    pub in_flux: Vec<String>,
}

/// Parse and check one body.
///
/// # Errors
///
/// 400 `invalid_json`, 422 `invalid_request` with the field's path, 426 for another wire version, 413 `too_large` over the limits.
pub fn parse(raw: &[u8]) -> Result<OrderRequest, ScoreError> {
    let mut deserializer = serde_json::Deserializer::from_slice(raw);
    let request: OrderRequest = serde_path_to_error::deserialize(&mut deserializer).map_err(|error| refuse(raw, &error))?;
    request.check()?;
    Ok(request)
}

impl OrderRequest {
    fn check(&self) -> Result<(), ScoreError> {
        if self.wire_version != WIRE_VERSION {
            let message = format!("wire_version {} is not supported; send {WIRE_VERSION}", self.wire_version);
            return Err(ScoreError::new(426, "unsupported_wire_version", message, "wire_version"));
        }
        self.check_limits()?;
        self.check_files()?;
        let total: u64 = self.files.iter().map(|file| file.tokens).sum();
        if total == 0 {
            return Err(ScoreError::request("the files have no tokens between them", "files"));
        }
        Ok(())
    }

    fn check_limits(&self) -> Result<(), ScoreError> {
        if self.files.is_empty() {
            return Err(ScoreError::request("List should have at least 1 item after validation, not 0", "files"));
        }
        if self.files.len() > MAX_FILES {
            return Err(ScoreError::too_large(format!("{} files; the limit is {MAX_FILES}", self.files.len()), "files"));
        }
        let paths: usize = self.history.iter().map(Vec::len).sum::<usize>().saturating_add(self.in_flux.len());
        if self.history.len() > MAX_COMMITS || paths > MAX_HISTORY_PATHS {
            let message = format!("{} commits and {paths} paths; the limits are {MAX_COMMITS} and {MAX_HISTORY_PATHS}", self.history.len());
            return Err(ScoreError::too_large(message, "history"));
        }
        Ok(())
    }

    fn check_files(&self) -> Result<(), ScoreError> {
        for (number, file) in self.files.iter().enumerate() {
            if file.path.is_empty() || file.path.len() > MAX_PATH_BYTES {
                return Err(ScoreError::request(format!("a path must have 1 to {MAX_PATH_BYTES} bytes"), format!("files[{number}].path")));
            }
            if file.tokens > MAX_TOKENS {
                return Err(ScoreError::request(format!("Input should be less than or equal to {MAX_TOKENS}"), format!("files[{number}].tokens")));
            }
        }
        let unique: HashSet<&str> = self.files.iter().map(|file| file.path.as_str()).collect();
        if unique.len() != self.files.len() {
            return Err(ScoreError::request("the same path is sent twice", "files"));
        }
        Ok(())
    }
}
