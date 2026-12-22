//! `krypton gate --base SHA`: the pull request gate, for CI (see `action.yml`). It scores the code at the base commit and at the commit
//! checked out now (the pull request), on the CI machine, the same way the pre-push check does, and applies the rules given as flags:
//!
//! * `--fail-on-worse true`: fail when purity went down;
//! * `--target N`: fail when the files the pull request changed score below N (the rest of the codebase is never judged).
//!
//! With neither, it only reports. `--markdown FILE` writes the scorecard (the line, the rules, the functions that got worse and any new
//! waivers) for the run summary and the pull request comment. Exit 0 passed, 1 a rule was broken, anything else: it could not be scored.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::gate::{gate_line, waiver_notes, worse_functions, NewCode, Worse};
use crate::prepush_command::{changed_code, export, score};
use crate::runlog::Run;
use crate::Failure;

/// The marker that lets the action find its own comment on the pull request and edit it instead of adding another.
pub const MARKER: &str = "<!-- krypton-gate -->";
/// The most functions listed in the scorecard; the rest are counted.
const LISTED: usize = 20;

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    base: String,
    fail_on_worse: bool,
    target: Option<i64>,
    markdown: Option<PathBuf>,
}

fn usage(message: &str) -> Failure {
    Failure::Usage(format!("{message}\nusage: krypton gate --base SHA [--fail-on-worse true|false] [--target 0-100] [--markdown FILE]"))
}

fn parse(args: &[String]) -> Result<Options, Failure> {
    let mut options = Options::default();
    let mut words = args.iter();
    while let Some(flag) = words.next() {
        let mut value = || words.next().cloned().ok_or_else(|| usage(&format!("{flag} needs a value")));
        match flag.as_str() {
            "--base" => options.base = value()?,
            "--fail-on-worse" => {
                options.fail_on_worse = match value()?.trim().to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => true,
                    "false" | "no" | "0" | "" => false,
                    other => return Err(usage(&format!("--fail-on-worse takes true or false, not {other:?}"))),
                };
            }
            "--target" => {
                let text = value()?;
                options.target = match text.trim() {
                    "" => None,
                    number => Some(
                        number
                            .parse::<i64>()
                            .ok()
                            .filter(|target| (0..=100).contains(target))
                            .ok_or_else(|| usage(&format!("--target takes 0 to 100, not {number:?}")))?,
                    ),
                };
            }
            "--markdown" => options.markdown = Some(PathBuf::from(value()?)),
            other => return Err(usage(&format!("unknown option {other}"))),
        }
    }
    if options.base.trim().is_empty() {
        return Err(usage("--base is required: the commit the pull request is compared with"));
    }
    Ok(options)
}

/// What the gate decided.
#[derive(Debug, PartialEq)]
struct Verdict {
    line: String,
    failed: bool,
    worse: Vec<Worse>,
    waivers: Vec<String>,
}

fn decide(before: &Run, after: &Run, new_code: NewCode, fail_on_worse: bool) -> Verdict {
    Verdict {
        line: gate_line(before, after, new_code),
        failed: (fail_on_worse && after.purity < before.purity) || new_code.fails(),
        worse: worse_functions(before, after),
        waivers: waiver_notes(before, after),
    }
}

/// Text safe inside a markdown table cell or code span: no backticks, pipes escaped.
fn cell(text: &str) -> String {
    text.replace('`', "'").replace('|', "\\|")
}

fn times(value: Option<f64>) -> String {
    value.map_or_else(|| "–".to_string(), |value| format!("{value:.1}×"))
}

fn rules(options: &Options) -> String {
    let mut said = Vec::new();
    if options.fail_on_worse {
        said.push("never worse".to_string());
    }
    if let Some(target) = options.target {
        said.push(format!("changed code reaches {target}%"));
    }
    if said.is_empty() {
        "none (report only)".to_string()
    } else {
        said.join(" · ")
    }
}

/// The scorecard: the verdict, the line, the rules, the functions that got worse and the waivers added.
fn scorecard(verdict: &Verdict, options: &Options) -> String {
    let mark = if verdict.failed { "❌ failed" } else { "✅ passed" };
    let mut text = format!("{MARKER}\n### Krypton gate: {mark}\n\n**{}**\n\nRule: {}\n", verdict.line, rules(options));
    if !verdict.worse.is_empty() {
        text.push_str("\n| Function that got worse | Before (× limit) | Now (× limit) |\n|---|---|---|\n");
        for (key, before, now) in verdict.worse.iter().take(LISTED) {
            let (file, function) = key.split_once("::").unwrap_or((key.as_str(), ""));
            let _written = writeln!(text, "| `{}` · `{}` | {} | {} |", cell(file), cell(function), times(*before), times(Some(*now)));
        }
        let more = verdict.worse.len().saturating_sub(LISTED);
        if more > 0 {
            let _written = writeln!(text, "\nand {more} more.");
        }
    }
    if !verdict.waivers.is_empty() {
        text.push_str("\nWaivers added:\n");
        for note in &verdict.waivers {
            let _written = writeln!(text, "- {}", cell(note));
        }
    }
    text
}

fn commit_exists(repo: &Path, sha: &str) -> bool {
    Command::new("git").arg("-C").arg(repo).args(["cat-file", "-e", &format!("{sha}^{{commit}}")]).output().is_ok_and(|done| done.status.success())
}

/// Score base and head (the checked-out commit) in `work`, then apply the rules.
fn check(repo: &Path, options: &Options, work: &Path) -> Result<Verdict, Failure> {
    if !commit_exists(repo, &options.base) {
        return Err(usage(&format!(
            "this clone does not have the base commit {}; check out with full history (actions/checkout with fetch-depth: 0)",
            options.base
        )));
    }
    let (before_dir, after_dir) = (work.join("before"), work.join("after"));
    export(repo, &options.base, &before_dir)?;
    export(repo, "HEAD", &after_dir)?;
    let before = score(&before_dir, &work.join("before.json"))?;
    let after = score(&after_dir, &work.join("after.json"))?;
    let new_code = match options.target {
        None => NewCode::Unchecked,
        Some(target) => changed_code(repo, &options.base, target, &work.join("changed.json"))?,
    };
    Ok(decide(&before, &after, new_code, options.fail_on_worse))
}

pub fn run(args: &[String]) -> Result<(), Failure> {
    let options = parse(args)?;
    let work = std::env::temp_dir().join(format!("krypton-gate-{}", std::process::id()));
    let checked = check(Path::new("."), &options, &work);
    if let Err(error) = fs::remove_dir_all(&work) {
        eprintln!("krypton: could not clear {}: {error}", work.display());
    }
    let verdict = checked?;
    println!("{}", verdict.line);
    for note in &verdict.waivers {
        println!("{note}");
    }
    if let Some(path) = &options.markdown {
        fs::write(path, scorecard(&verdict, &options)).map_err(|error| Failure::Output(format!("{}: {error}", path.display())))?;
    }
    if verdict.failed {
        return Err(Failure::Flagged);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_string).collect()
    }

    fn run_of(purity: i64, functions: &[(&str, f64)]) -> Run {
        Run {
            number: 0,
            time: 0,
            ticket: String::new(),
            purity,
            functions: functions.iter().map(|(key, value)| ((*key).to_string(), *value)).collect::<BTreeMap<_, _>>(),
            waived: BTreeMap::new(),
        }
    }

    // Flags as the action passes them: empty inputs mean off, and --base is required.
    #[test]
    fn test_parse() {
        let options = parse(&words("--base abc --fail-on-worse true --target 70 --markdown out.md")).unwrap();
        assert_eq!((options.fail_on_worse, options.target, options.markdown), (true, Some(70), Some(PathBuf::from("out.md"))), "all set");
        let mut empty = words("--base abc --fail-on-worse false --target");
        empty.push(String::new());
        assert_eq!(parse(&empty).unwrap(), Options { base: "abc".into(), ..Options::default() }, "empty target is off");
        assert!(parse(&words("--fail-on-worse true")).is_err(), "no base");
        assert!(parse(&words("--base abc --target 101")).is_err(), "target over 100");
        assert!(parse(&words("--base abc --fail-on-worse maybe")).is_err(), "not a yes or no");
    }

    // Never worse fails a drop only when asked; the target fails low changed code; with no rule it only reports.
    #[test]
    fn test_decide() {
        let (high, low) = (run_of(74, &[("a.py::f", 3.0)]), run_of(70, &[("a.py::f", 4.5), ("b.ts::g", 2.0)]));
        assert!(decide(&high, &low, NewCode::Unchecked, true).failed, "worse, rule on");
        assert!(!decide(&high, &low, NewCode::Unchecked, false).failed, "worse, report only");
        assert!(!decide(&low, &high, NewCode::Unchecked, true).failed, "better");
        assert!(decide(&high, &high, NewCode::Scored { purity: 60, target: 70 }, false).failed, "below target");
        assert!(!decide(&high, &high, NewCode::NoSourceChanged { target: 70 }, false).failed, "no source changed");
        let worse = decide(&high, &low, NewCode::Unchecked, true).worse;
        assert_eq!(worse, vec![("a.py::f".to_string(), Some(3.0), 4.5), ("b.ts::g".to_string(), None, 2.0)], "worst first");
    }

    // The scorecard carries the marker, the verdict and the rule, and keeps names from breaking the table.
    #[test]
    fn test_scorecard() {
        let options = Options { base: "abc".into(), fail_on_worse: true, target: Some(70), markdown: None };
        let verdict = decide(&run_of(74, &[]), &run_of(70, &[("a|b.py::f`x", 2.0)]), NewCode::Scored { purity: 65, target: 70 }, true);
        let text = scorecard(&verdict, &options);
        assert!(text.starts_with(MARKER) && text.contains("❌ failed"), "marker and verdict");
        assert!(text.contains("Rule: never worse · changed code reaches 70%"), "rules");
        assert!(text.contains("| `a\\|b.py` · `f'x` | – | 2.0× |"), "escaped row");
        let quiet = scorecard(&decide(&run_of(70, &[]), &run_of(72, &[]), NewCode::Unchecked, false), &Options::default());
        assert!(quiet.contains("✅ passed") && quiet.contains("none (report only)") && !quiet.contains("| Function"), "report only");
    }
}
