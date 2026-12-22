//! Why an analysis stopped. Errors are values; nothing is replaced by a default.

use std::fmt;

#[derive(Debug)]
pub enum AnalysisError {
    /// A rule needed the text of a node the client sent no text or digest for.
    MissingText { kind: String, index: usize },
    /// One node has more children than `max_children`: generated data, not walked.
    TooWide,
    /// The tree is not well formed: the first problem and the JSON path it concerns (as the Python validator reports them).
    Invalid { message: String, path: String },
    /// A rule broke its own invariant. Never expected; reported, not hidden.
    Internal(&'static str),
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingText { kind, index } => write!(f, "node {index} ({kind}) needs text or a digest the client did not send"),
            Self::TooWide => write!(f, "a node has more children than max_children"),
            Self::Invalid { message, .. } => write!(f, "{message}"),
            Self::Internal(what) => write!(f, "internal error: {what}"),
        }
    }
}

impl std::error::Error for AnalysisError {}

pub type Found<T> = Result<T, AnalysisError>;
