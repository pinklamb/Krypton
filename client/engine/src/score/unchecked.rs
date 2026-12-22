//! Files too big to analyze safely: reported as not checked, with the setting that would check them. Mirrors `engine/unchecked.py`.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

use super::settings::Settings;

const SECONDS_PER_MB: f64 = 2.0;
const MEGABYTES_PER_MB: f64 = 55.0;
const LISTED_FILES: usize = 5;

pub const FILE_TOO_LARGE: &str = "E_FILE_TOO_LARGE";
pub const LINE_TOO_LONG: &str = "E_LINE_TOO_LONG";
pub const NODE_TOO_WIDE: &str = "E_NODE_TOO_WIDE";
const NOTHING_CHECKED: &str = "E_NOTHING_CHECKED";

/// One file the engine refused to analyze: its error code and the limits it passed.
#[derive(Debug, Clone)]
pub struct Unchecked {
    pub filename: String,
    pub code: &'static str,
    pub size: usize,
    pub longest_line: usize,
}

/// `1234567` -> `1,234,567`.
fn commas(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `{error code: explanation}` for every kind of refusal, in the order the codes first appear, plus one if nothing was checked.
#[must_use]
pub fn build_errors(items: &[Unchecked], checked: usize, settings: &Settings) -> Vec<(String, String)> {
    let mut codes: Vec<&'static str> = Vec::new();
    for item in items {
        if !codes.contains(&item.code) {
            codes.push(item.code);
        }
    }
    let mut errors: Vec<(String, String)> =
        codes.into_iter().map(|code| (code.to_string(), explain(code, &items.iter().filter(|item| item.code == code).collect::<Vec<_>>(), settings))).collect();
    if !items.is_empty() && checked == 0 {
        errors.push((NOTHING_CHECKED.to_string(), "No file was checked, so the purity score means nothing.".to_string()));
    }
    errors
}

fn explain(code: &str, items: &[&Unchecked], settings: &Settings) -> String {
    let (limit, fix) = limit_and_fix(code, items, settings);
    format!("{} not checked and left out of the score: {limit}. Fix: set {fix} in a --config file ({}).", names(items), cost(items))
}

fn names(items: &[&Unchecked]) -> String {
    let shown: Vec<&str> = items.iter().take(LISTED_FILES).map(|item| item.filename.as_str()).collect();
    match items.len().checked_sub(LISTED_FILES) {
        Some(more) if more > 0 => format!("{} and {more} more", shown.join(", ")),
        _ => shown.join(", "),
    }
}

fn limit_and_fix(code: &str, items: &[&Unchecked], settings: &Settings) -> (String, String) {
    if code == FILE_TOO_LARGE {
        let biggest = items.iter().map(|item| item.size).max().unwrap_or(0);
        let limit = format!("over max_file_bytes ({}); the largest is {} bytes", commas(settings.max_file_bytes), commas(biggest));
        return (limit, format!("max_file_bytes = {}", biggest.div_ceil(1_000_000) * 1_000_000));
    }
    if code == LINE_TOO_LONG {
        let longest = items.iter().map(|item| item.longest_line).max().unwrap_or(0);
        let limit = format!(
            "a line over max_line_chars ({}); the longest is {} characters (minified code belongs in generated_path_globs)",
            commas(settings.max_line_chars),
            commas(longest)
        );
        return (limit, format!("max_line_chars = {}", longest.div_ceil(1000) * 1000));
    }
    let children = settings.walk.raw.max_children;
    let limit = format!(
        "a node with over max_children ({}) children whose depth rules need them read together (such as one case body or branch with that many statements)",
        commas(children)
    );
    (limit, format!("max_children = {}", children * 2))
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a file size in megabytes is a small positive number")]
fn cost(items: &[&Unchecked]) -> String {
    let largest = items.iter().map(|item| item.size).max().unwrap_or(0) as f64 / 1e6;
    format!(
        "about {} s and {} MB for the largest, measured on Python",
        (largest * SECONDS_PER_MB).ceil() as u64,
        largest.mul_add(MEGABYTES_PER_MB, 30.0).ceil() as u64
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Thousands are separated.
    #[test]
    fn test_thousands() {
        assert_eq!((commas(5000).as_str(), commas(1_000_000).as_str(), commas(999).as_str()), ("5,000", "1,000,000", "999"));
    }
}
