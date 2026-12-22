//! The Krypton scoring engine. It receives the syntax tree a client built (never source text) and returns the score, flags and hints.
//!
//! | Module | Responsibility |
//! |---|---|
//! | `analysis` | the analysis rules over a received tree (decisions, nesting, scopes, outputs, async boundaries) |
//! | `score` | request checks, line weights, ratings, flags, coupling, fragmentation, purity, hints, summary |
//! | `order` | file ordering for prompt caching |
//! | `digest` | the expression digest shared with the client |
//!
//! Errors are values: every refusal is a [`ScoreError`] with a status, a code, a message and a path; nothing is replaced by a default.

mod analysis;
mod digest;
mod order;
mod score;

pub use analysis::{analyze, validate_tree, AnalysisError, Config, ConfigIn, FileIn, FileMetrics, FunctionStats, Meta, RawTree, RequestIn, TreeError};
pub use digest::{collapsed, expression_digest, hex};
pub use order::{answer as answer_order, decide as decide_order, parse as parse_order_request, Backtest, Decision, OrderFile, OrderRequest};
pub use score::{
    parse as parse_score_request, score, shape_result, Detail, ScoreError, ScoreRequest, Scored, Settings, GENERATED_GLOBS, MAX_FILES, MAX_NODES_PER_FILE,
    MAX_NODES_PER_REQUEST, OVERRIDABLE, VENDORED_GLOBS, WIRE_VERSION as SCORE_WIRE_VERSION,
};
