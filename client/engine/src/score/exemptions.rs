//! Functions the gate should not block on: a waiver comment (`krypton: ignore`) at the function's first line, or alone on the line above.
//! Mirrors `engine/exemptions.py`. The server never sees the comment, only where it is and a digest of its reason.

use std::collections::HashMap;

/// A waiver the client found: whether the line holds nothing but the comment, and the digest of its reason (if one was given).
#[derive(Debug, Clone)]
pub struct Waiver {
    pub comment_only: bool,
    pub reason: Option<String>,
}

/// The waivers of one file, by 1-based line, and how many lines the text has (a waiver beyond them is not read).
#[derive(Debug)]
pub struct Waivers<'a> {
    pub found: &'a HashMap<usize, Waiver>,
    pub lines: usize,
}

impl Waivers<'_> {
    /// The reason on a waiver at the function's first line or in a comment line just above it (`""` if none was given), else `None`.
    #[must_use]
    pub fn reason(&self, start_line: usize) -> Option<String> {
        let own = self.on(start_line, false);
        own.or_else(|| self.on(start_line.wrapping_sub(1), true))
    }

    fn on(&self, number: usize, whole_line: bool) -> Option<String> {
        if !(1..=self.lines).contains(&number) {
            return None;
        }
        let waiver = self.found.get(&number)?;
        if whole_line && !waiver.comment_only {
            return None;
        }
        Some(waiver.reason.clone().unwrap_or_default())
    }
}

/// Why the gate ignores a function, or `None`.
#[must_use]
pub fn exempt_reason(waivers: Option<&Waivers>, start_line: usize) -> Option<String> {
    let reason = waivers?.reason(start_line)?;
    Some(if reason.is_empty() { "waived (no reason given)".to_string() } else { format!("waived: {reason}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    // A waiver on the line or a comment above it counts.
    #[test]
    fn test_waiver_lines() {
        let found = HashMap::from([(3, Waiver { comment_only: true, reason: Some("abc".into()) }), (9, Waiver { comment_only: false, reason: None })]);
        let waivers = Waivers { found: &found, lines: 10 };
        assert_eq!(exempt_reason(Some(&waivers), 4).as_deref(), Some("waived: abc"));
        assert_eq!(exempt_reason(Some(&waivers), 9).as_deref(), Some("waived (no reason given)"));
        assert_eq!(exempt_reason(Some(&waivers), 10), None, "code with a trailing comment above does not waive the next line");
        assert_eq!(exempt_reason(None, 4), None);
    }
}
