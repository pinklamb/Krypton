//! A request the server refuses: the HTTP status, the contract's error code, a message and the JSON path it concerns.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoreError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
    pub path: String,
    /// What really went wrong behind a 500. For the server's log only: it is never part of the answer.
    pub cause: Option<String>,
}

impl ScoreError {
    /// A refusal with a status and a path.
    #[must_use]
    pub fn new(status: u16, code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self { status, code, message: message.into(), path: path.into(), cause: None }
    }

    /// 422 `invalid_request`: the body is JSON but not a valid request.
    #[must_use]
    pub fn request(message: impl Into<String>, path: impl Into<String>) -> Self {
        Self::new(422, "invalid_request", message, path)
    }

    /// 422 `invalid_tree`: a tree that is not well formed.
    #[must_use]
    pub fn tree(message: impl Into<String>, path: impl Into<String>) -> Self {
        Self::new(422, "invalid_tree", message, path)
    }

    /// 413 `too_large`.
    #[must_use]
    pub fn too_large(message: impl Into<String>, path: impl Into<String>) -> Self {
        Self::new(413, "too_large", message, path)
    }

    /// 500 `internal`: the client never sees more than this.
    #[must_use]
    pub fn internal() -> Self {
        Self::new(500, "internal", "the server could not score this request", "")
    }

    /// 500 `internal`, remembering the real cause for the log.
    #[must_use]
    pub fn internal_from(cause: &impl fmt::Display) -> Self {
        Self { cause: Some(cause.to_string()), ..Self::internal() }
    }
}

impl fmt::Display for ScoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ScoreError {}
