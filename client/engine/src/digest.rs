//! The expression digest: the same 16 hex characters the client computes for equal text. The client and the engine each carry this small
//! function (it is the wire contract, written in `policy.json`), and `tests/digest.rs` pins both to the same known values.

use sha2::{Digest, Sha256};

/// Python's `str.isspace`: Rust's `White_Space` plus the four information separators U+001C to U+001F.
const fn is_py_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// The text with every run of whitespace turned into one space and the ends trimmed.
#[must_use]
pub fn collapsed(text: &str) -> String {
    text.split(is_py_space).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// sha256 of the whitespace-collapsed text, first 16 hex characters.
#[must_use]
pub fn expression_digest(text: &str) -> String {
    let hash = Sha256::digest(collapsed(text).as_bytes());
    hex(hash.get(..8).unwrap_or_default())
}

/// Bytes as lowercase hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|byte| [byte >> 4, byte & 0xf]).filter_map(|nibble| char::from_digit(u32::from(nibble), 16)).collect()
}
