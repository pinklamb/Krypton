//! The GitHub Actions workflow `krypton setup` can write: `.github/workflows/krypton.yml`, the pull request gate (`action.yml`, which runs
//! `krypton gate`) with the rule setup chose. It is an ordinary file in the repository: commit and push it to turn the gate on. Running
//! setup again with another rule or target rewrites a workflow setup wrote, so old rules never linger; a workflow without setup's
//! [`OURS`] line is yours and is never touched. Turning the gate off never deletes the file; setup says it is still there.

use std::fs;
use std::path::{Path, PathBuf};

use crate::gate::Gate;
use crate::Failure;

/// The line that marks a workflow as setup's own, to rewrite when the rule changes. Removing it keeps a hand-edited workflow as it is.
pub const OURS: &str = "# Written by `krypton setup`";

/// Where the workflow goes, relative to the repository.
pub const WORKFLOW: &str = ".github/workflows/krypton.yml";

/// The Action's major version, `v2` for Krypton 2.x: the release workflow moves that tag to every 2.x release.
fn major() -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!("v{}", version.split('.').next().unwrap_or(version))
}

/// The workflow for a rule: never worse, or the target for the files a pull request changes.
#[must_use]
pub fn yaml(gate: Gate, target: i64) -> String {
    let rule = match gate {
        Gate::Off | Gate::Worse => "          fail-on-worse: \"true\"   # fail when the pull request lowers the purity score\n".to_string(),
        Gate::Target => {
            format!("          fail-on-worse: \"false\"\n          target: \"{target}\"   # fail when the files the pull request changes score below this\n")
        }
    };
    format!(
        "# The Krypton gate: every pull request is scored against its base on GitHub's machine, and the check fails when it breaks your rule.
# Written by `krypton setup`, which rewrites it when you change the rule. To keep your own edits, delete this line. Commit it to turn the gate on.
name: Krypton
on: pull_request
permissions:
  contents: read         # read the code
  pull-requests: write   # keep one Krypton comment on the pull request up to date
jobs:
  krypton:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0   # the gate needs the base commit
      - uses: pinklamb/Krypton@{}
        with:
{rule}          # comment: \"false\"   # no pull request comment, only the run summary
",
        major()
    )
}

/// What happened to the workflow file.
#[derive(Debug, PartialEq, Eq)]
pub enum Written {
    /// Written for the first time.
    Wrote(PathBuf),
    /// Setup's workflow had another rule or target, and was rewritten.
    Updated(PathBuf),
    /// Setup's workflow already has exactly this rule.
    Unchanged(PathBuf),
    /// A workflow of your own (without setup's line) is there, so nothing was written.
    Kept(PathBuf),
    /// The gate is off, but setup's workflow from an earlier run is still there and still checks pull requests.
    StillOn(PathBuf),
    /// The gate is off and there is no workflow of setup's.
    Off,
}

/// Write the workflow into `repo` when `on`: the first time, or again when setup's own workflow has another rule. A workflow without
/// setup's line is never touched, and turning the gate off never deletes anything.
///
/// # Errors
///
/// [`Failure::Read`] or [`Failure::Log`] when the file cannot be read or written.
pub fn write(repo: &Path, on: bool, gate: Gate, target: i64) -> Result<Written, Failure> {
    let path = repo.join(WORKFLOW);
    let existing = if path.exists() { Some(fs::read_to_string(&path).map_err(|error| Failure::Read(path.display().to_string(), error))?) } else { None };
    let ours = existing.as_deref().is_some_and(|text| text.contains(OURS));
    if !on {
        return Ok(if ours { Written::StillOn(path) } else { Written::Off });
    }
    let text = yaml(gate, target);
    let written = match existing {
        Some(_) if !ours => return Ok(Written::Kept(path)),
        Some(old) if old == text => return Ok(Written::Unchanged(path)),
        Some(_) => Written::Updated(path.clone()),
        None => Written::Wrote(path.clone()),
    };
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|error| Failure::Log(format!("cannot create {}: {error}", folder.display())))?;
    }
    fs::write(&path, text).map_err(|error| Failure::Log(format!("cannot write {}: {error}", path.display())))?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("krypton-workflow-{name}-{}", std::process::id()));
        let _fresh = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    // The rule decides the Action's inputs, and the Action is pinned to this major version.
    #[test]
    fn test_yaml() {
        let worse = yaml(Gate::Worse, 70);
        assert!(worse.contains("fail-on-worse: \"true\"") && !worse.contains("target: \"70\""), "never worse");
        let target = yaml(Gate::Target, 70);
        assert!(target.contains("fail-on-worse: \"false\"") && target.contains("target: \"70\""), "target");
        assert!(worse.contains(&format!("pinklamb/Krypton@{}", major())) && worse.contains(OURS) && worse.contains("fetch-depth: 0"), "pinned, ours, history");
        assert_eq!(yaml(Gate::Off, 70), worse, "an old 'off' rule reads as never worse");
    }

    // Written once, left alone when the rule is the same, and rewritten when it changes.
    #[test]
    fn test_write() {
        let repo = scratch("write");
        let path = repo.join(WORKFLOW);
        assert_eq!(write(&repo, true, Gate::Worse, 70).unwrap(), Written::Wrote(path.clone()), "first time");
        assert_eq!(write(&repo, true, Gate::Worse, 70).unwrap(), Written::Unchanged(path.clone()), "same rule");
        assert_eq!(write(&repo, true, Gate::Target, 75).unwrap(), Written::Updated(path.clone()), "new rule");
        assert!(fs::read_to_string(&path).unwrap().contains("target: \"75\""), "rewritten with the target");
        fs::remove_dir_all(&repo).unwrap();
    }

    // Off never deletes the file, and a workflow of your own is never touched.
    #[test]
    fn test_off_and_yours() {
        let repo = scratch("off");
        let path = repo.join(WORKFLOW);
        assert_eq!(write(&repo, false, Gate::Worse, 70).unwrap(), Written::Off, "off, nothing there");
        write(&repo, true, Gate::Worse, 70).unwrap();
        assert_eq!(write(&repo, false, Gate::Worse, 70).unwrap(), Written::StillOn(path.clone()), "off keeps setup's file");
        fs::write(&path, "name: mine\n").unwrap();
        assert_eq!(write(&repo, true, Gate::Worse, 70).unwrap(), Written::Kept(path.clone()), "yours");
        assert_eq!(fs::read_to_string(&path).unwrap(), "name: mine\n", "untouched");
        fs::remove_dir_all(&repo).unwrap();
    }
}
