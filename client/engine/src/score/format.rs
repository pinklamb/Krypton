//! Numbers written the way the Python engine writes them, so the Rust summary and hints are the same text.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "runs only on a request that passed `check` and `validate_tree` (every index, offset and count is in range and the size limits bound the numbers); `tests/no_panic.rs` feeds it damaged requests, and release builds check overflow"
)]

/// Python's `round()`: halves go to the even neighbour (46.5 -> 46, 47.5 -> 48).
#[must_use]
pub const fn round_even(value: f64) -> i64 {
    float_to_int(value.round_ties_even())
}

/// Python's `floor(value + 0.5)`: halves go up (the purity score uses this).
#[must_use]
pub fn round_half_up(value: f64) -> i64 {
    float_to_int((value + 0.5).floor())
}

#[allow(clippy::cast_possible_truncation, reason = "ratings and scores are far below i64::MAX; a larger float saturates")]
const fn float_to_int(value: f64) -> i64 {
    value as i64
}

/// `f"{value:.N}f"`.
#[must_use]
pub fn fixed(value: f64, digits: usize) -> String {
    format!("{value:.digits$}")
}

/// `f"{value:.0%}"`.
#[must_use]
pub fn percent(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

/// `f"{value:g}"`: six significant digits, no trailing zeros, no exponent for the sizes thresholds have.
#[must_use]
pub fn general(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    let exponent = scientific_exponent(value);
    if !(-4..6).contains(&exponent) {
        return scientific(value);
    }
    let decimals = usize::try_from(5 - exponent).unwrap_or(0);
    trim_zeros(&format!("{value:.decimals$}"))
}

fn scientific_exponent(value: f64) -> i32 {
    let text = format!("{value:.5e}");
    text.split_once('e').and_then(|(_, exponent)| exponent.parse().ok()).unwrap_or(0)
}

fn scientific(value: f64) -> String {
    let text = format!("{value:.5e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    format!("{}e{}{:02}", trim_zeros(mantissa), if exponent < 0 { '-' } else { '+' }, exponent.abs())
}

fn trim_zeros(text: &str) -> String {
    if !text.contains('.') {
        return text.to_string();
    }
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Halves round like python.
    #[test]
    fn test_round_halves() {
        assert_eq!((round_even(46.5), round_even(47.5), round_even(-0.5)), (46, 48, 0));
        assert_eq!((round_half_up(46.5), round_half_up(46.4)), (47, 46));
    }

    // General matches python g.
    #[test]
    fn test_general_format() {
        assert_eq!((general(648.0).as_str(), general(1944.0).as_str(), general(0.5).as_str(), general(162.5).as_str()), ("648", "1944", "0.5", "162.5"));
        assert_eq!((general(1_234_567.0).as_str(), general(0.00001).as_str()), ("1.23457e+06", "1e-05"));
    }

    // Fixed and percent.
    #[test]
    fn test_fixed_percent() {
        assert_eq!((fixed(2.25, 1).as_str(), fixed(0.5, 0).as_str(), percent(0.456).as_str()), ("2.2", "0", "46%"));
    }
}
