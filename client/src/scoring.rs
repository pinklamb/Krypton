//! Scoring on this machine: the request the client built goes straight to the Krypton engine (the `krypton-engine` crate in `engine/`)
//! in this process. Nothing is sent anywhere. The answer has the shape the rest of the client reads: `{ "usage": {...}, "result": {...} }`.

use std::time::Instant;

use krypton_engine::{answer_order, parse_score_request, score, shape_result, ScoreError};
use serde_json::{json, Value};

use crate::Failure;

/// What a refusal of the engine becomes: a request it will not score (too large, unknown version) is [`Failure::Refused`]; anything else
/// is Krypton's own failure, [`Failure::Server`].
fn failure(error: &ScoreError) -> Failure {
    let message = format!("the scoring engine stopped: {error}");
    if error.status < 500 {
        Failure::Refused(message)
    } else {
        Failure::Server(message)
    }
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Score one request body (the trees of the files, as `krypton_client::Builder::request` writes them).
///
/// # Errors
///
/// [`Failure::Refused`] for a request the engine will not score, [`Failure::Server`] when the engine itself fails.
pub fn score_body(body: &[u8]) -> Result<Value, Failure> {
    let started = Instant::now();
    let request = parse_score_request(body).map_err(|error| failure(&error))?;
    let detail = request.options.detail;
    let scored = score(request).map_err(|error| failure(&error))?;
    let result = shape_result(&scored.result, detail).map_err(|error| Failure::Server(format!("cannot shape the result: {error}")))?;
    let nodes = i64::try_from(scored.nodes).unwrap_or(i64::MAX);
    Ok(json!({ "usage": { "files": scored.files, "nodes": nodes, "ms": millis(started) }, "result": result }))
}

/// Decide a file order from the files, their token counts and the history (the body `krypton order` builds).
///
/// # Errors
///
/// As [`score_body`].
pub fn order_body(body: &[u8]) -> Result<Value, Failure> {
    let started = Instant::now();
    let (result, files) = answer_order(body).map_err(|error| failure(&error))?;
    Ok(json!({ "usage": { "files": files, "ms": millis(started) }, "result": result }))
}
