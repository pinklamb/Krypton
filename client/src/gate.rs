//! The rule a change is held to, and the one line that says how it did. `krypton setup` chooses the rule; the pre-push check
//! (`prepush_command.rs`) scores the code before and after a push and applies it:
//!
//! * **never worse**: a change fails only if it lowers the purity score, so old code never blocks anyone;
//! * **target**: the files a change touches must reach the target; the rest of the codebase is never judged.
//!
//! Only names and numbers are used here; no source text is involved.

use std::cmp::Ordering;

use crate::runlog::Run;

/// The rule setup chose. `Off` is only read from settings saved by older versions (it meant "no GitHub workflow"); the push check treats
/// it as never worse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Off,
    /// A change fails only if it lowers the purity score.
    Worse,
    /// A change fails if the files it changes score below the target.
    Target,
}

impl Gate {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Worse => "worse",
            Self::Target => "target",
        }
    }

    /// The rule as written in a flag or a settings file.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "worse" | "never-worse" => Some(Self::Worse),
            "target" => Some(Self::Target),
            _ => None,
        }
    }

    /// The rule as answered to setup's question: 1 never worse, 2 target, or the word.
    #[must_use]
    pub fn parse_answer(text: &str) -> Option<Self> {
        match text.trim() {
            "1" => Some(Self::Worse),
            "2" => Some(Self::Target),
            other => Self::parse(other).filter(|gate| *gate != Self::Off),
        }
    }
}

/// The scores as plain text: the arrow, before, after and the change.
fn headline(before: i64, after: i64) -> String {
    match after.cmp(&before) {
        Ordering::Greater => format!("▲ {before}% → {after}% (+{})", after.saturating_sub(before)),
        Ordering::Less => format!("▼ {before}% → {after}% (−{})", before.saturating_sub(after)),
        Ordering::Equal => format!("● {after}% unchanged"),
    }
}

/// How many functions a change made worse: new over the limit, or more times over than before.
fn worse_count(before: &Run, after: &Run) -> usize {
    after.functions.iter().filter(|(key, now)| before.functions.get(*key).is_none_or(|earlier| *now > earlier)).count()
}

/// One function a change made worse: its `file::function` key, how many times over the limit it was before (`None` when it was not
/// over), and how many times it is now.
pub type Worse = (String, Option<f64>, f64);

/// The functions a change made worse, the worst first.
#[must_use]
pub fn worse_functions(before: &Run, after: &Run) -> Vec<Worse> {
    let mut worse: Vec<Worse> = after
        .functions
        .iter()
        .filter(|(key, now)| before.functions.get(*key).is_none_or(|earlier| *now > earlier))
        .map(|(key, now)| (key.clone(), before.functions.get(key).copied(), *now))
        .collect();
    worse.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    worse
}

/// The longest waiver reason shown; a reason is one line of a comment, but nothing stops it being long.
const REASON_CHARS: usize = 120;

/// A reason as one short line with no backticks or control characters.
fn short_reason(reason: &str) -> String {
    let flat: String = reason.chars().map(|letter| if letter == '`' || letter.is_control() { ' ' } else { letter }).collect();
    let trimmed = flat.trim();
    if trimmed.chars().count() > REASON_CHARS {
        format!("{}…", trimmed.chars().take(REASON_CHARS).collect::<String>().trim_end())
    } else {
        trimmed.to_string()
    }
}

/// The waivers (`krypton: ignore` comments) a change added, one plain line each: the push check prints them under its line.
#[must_use]
pub fn waiver_notes(before: &Run, after: &Run) -> Vec<String> {
    let added = after.waived.iter().filter(|(key, _)| !before.waived.contains_key(*key));
    added
        .map(|(key, reason)| {
            let (file, function) = key.split_once("::").unwrap_or((key.as_str(), ""));
            reason
                .as_deref()
                .map(short_reason)
                .filter(|reason| !reason.is_empty())
                .map_or_else(|| format!("waived {file} · {function} (no reason given)"), |reason| format!("waived {file} · {function} (reason: {reason})"))
        })
        .collect()
}

/// The target rule's verdict: how the files a change touched scored against the target, when the rule is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewCode {
    /// The rule is off.
    Unchecked,
    /// The rule is on, but the change touched no source file, so there is nothing to hold to the target.
    NoSourceChanged { target: i64 },
    /// The changed files' purity and the target they must reach.
    Scored { purity: i64, target: i64 },
}

impl NewCode {
    /// Whether this fails: the changed files scored below the target.
    #[must_use]
    pub const fn fails(self) -> bool {
        matches!(self, Self::Scored { purity, target } if purity < target)
    }

    fn tail(self) -> String {
        match self {
            Self::Unchecked => String::new(),
            Self::NoSourceChanged { .. } => " · no source changed".to_string(),
            Self::Scored { purity, target } => format!(" · changed code {purity}% (target {target})"),
        }
    }
}

/// The one line for a change: purity before and after, the change, how many functions got worse, how many waivers it added, and the
/// target rule's result when the rule is on.
#[must_use]
pub fn gate_line(before: &Run, after: &Run, new_code: NewCode) -> String {
    let worse = match worse_count(before, after) {
        0 => String::new(),
        1 => " · 1 function worse".to_string(),
        many => format!(" · {many} functions worse"),
    };
    let waived = match after.waived.keys().filter(|key| !before.waived.contains_key(*key)).count() {
        0 => String::new(),
        1 => " · 1 new waiver".to_string(),
        many => format!(" · {many} new waivers"),
    };
    format!("Purity {}{worse}{waived}{}", headline(before.purity, after.purity), new_code.tail())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn run(purity: i64, functions: &[(&str, f64)]) -> Run {
        Run {
            number: 0,
            time: 0,
            ticket: String::new(),
            purity,
            functions: functions.iter().map(|(key, value)| ((*key).to_string(), *value)).collect::<BTreeMap<_, _>>(),
            waived: BTreeMap::new(),
        }
    }

    /// A waived function's `file::function` key and its reason.
    type Given<'a> = (&'a str, Option<&'a str>);

    fn waiving(mut run: Run, waivers: &[Given<'_>]) -> Run {
        run.waived = waivers.iter().map(|(key, reason)| ((*key).to_string(), reason.map(str::to_string))).collect();
        run
    }

    // The line says before, after, the change, and how many functions got worse.
    #[test]
    fn test_line() {
        assert_eq!(gate_line(&run(71, &[]), &run(74, &[]), NewCode::Unchecked), "Purity ▲ 71% → 74% (+3)", "up, nothing worse");
        let worse = gate_line(&run(74, &[("a.py::f", 3.0)]), &run(70, &[("a.py::f", 4.5), ("b.ts::g", 2.0)]), NewCode::Unchecked);
        assert_eq!(worse, "Purity ▼ 74% → 70% (−4) · 2 functions worse", "down, with the count");
        assert_eq!(gate_line(&run(74, &[("a.py::f", 3.0)]), &run(74, &[("a.py::f", 3.0)]), NewCode::Unchecked), "Purity ● 74% unchanged", "same");
    }

    // A new waiver is counted on the line and listed with its reason; one that was already there is not.
    #[test]
    fn test_waivers() {
        let before = waiving(run(70, &[("a.py::charge", 4.0)]), &[("a.py::old", None)]);
        let after = waiving(run(74, &[]), &[("a.py::old", None), ("a.py::charge", Some("legacy retry `now` @team")), ("b.py::fmt", None)]);
        assert_eq!(gate_line(&before, &after, NewCode::Unchecked), "Purity ▲ 70% → 74% (+4) · 2 new waivers");
        assert_eq!(waiver_notes(&before, &after), ["waived a.py · charge (reason: legacy retry  now  @team)", "waived b.py · fmt (no reason given)"]);
        assert_eq!(short_reason(&"x".repeat(300)).chars().count(), REASON_CHARS + 1, "a long reason is cut with an ellipsis");
    }

    // The target rule judges only the changed files, says so on the line, and fails only below the target.
    #[test]
    fn test_target_rule() {
        let (base, head) = (run(56, &[]), run(57, &[]));
        let met = NewCode::Scored { purity: 72, target: 70 };
        assert_eq!(gate_line(&base, &head, met), "Purity ▲ 56% → 57% (+1) · changed code 72% (target 70)", "met");
        assert!(!met.fails() && NewCode::Scored { purity: 64, target: 70 }.fails(), "only below the target fails");
        assert!(!NewCode::NoSourceChanged { target: 70 }.fails(), "no source changed passes");
    }

    // Setup's answers: 1 or 2, or the word; "off" only comes from old settings.
    #[test]
    fn test_parse() {
        assert_eq!([Gate::parse_answer("1"), Gate::parse_answer("target"), Gate::parse_answer("off")], [Some(Gate::Worse), Some(Gate::Target), None]);
        assert_eq!(Gate::parse("off"), Some(Gate::Off), "old settings still read");
    }
}
