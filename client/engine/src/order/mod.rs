//! File ordering for prompt caching: given a prompt's files, their token counts and the recent history of which files changed together,
//! decide whether Krypton's order (most stable first) would have kept more of the prompt cached than the caller's order, and answer
//! `reorder` with that order or `keep` with the caller's. Mirrors `krypton/ordering.py` and `krypton/engine/volatility.py`; the parity
//! script `order_parity.py` pins it to them, number for number.

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_precision_loss,
    reason = "token counts are capped at 2^40 and the files at 2000, so every sum and count is exact in an f64; every index points into arrays sized from the same validated request, counts are bounded by the request limits, and `tests/no_panic.rs` feeds it damaged requests"
)]

mod decide;
mod request;
mod sums;

pub use decide::{decide, Backtest, Decision};
pub use request::{parse, OrderFile, OrderRequest};

use serde_json::Value;

use crate::score::ScoreError;

/// Parse, check and decide one `POST /v1/order` body; the `result` object of the answer.
///
/// # Errors
///
/// The [`ScoreError`] the contract gives a body it refuses.
pub fn answer(raw: &[u8]) -> Result<(Value, usize), ScoreError> {
    let request = parse(raw)?;
    let files = request.files.len();
    let decision = decide(&request);
    let result = serde_json::to_value(&decision).map_err(|error| ScoreError::internal_from(&error))?;
    Ok((result, files))
}
