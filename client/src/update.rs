//! The update check and the update itself. At most once a day, and only for a person at a terminal, Krypton asks GitHub which release is the
//! latest; if it is newer than this one, it asks "Update now?". A yes, or `krypton update` at any time, downloads the new program for this
//! computer from the release, checks it against the release's `SHA256SUMS`, and puts it in place of this one. Nothing is changed unless the
//! download is complete and its checksum matches.
//!
//! It is built never to get in the way: one anonymous GET of the latest release (nothing about you or your code), a two-second limit, and
//! no word at all when the network or GitHub is not there, since a missing update notice must never fail a scan. Never in CI, a pipe, or
//! with `KRYPTON_NO_UPDATE_CHECK`; a "no" is remembered for that version, so it does not ask again until the next one.

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::Failure;

/// The largest program a release may hold; a bigger download is refused rather than written.
const MOST_BYTES: u64 = 200 * 1024 * 1024;
/// Where to ask; `KRYPTON_UPDATE_URL` points it elsewhere (a mirror, or a test).
const LATEST: &str = "https://api.github.com/repos/pinklamb/Krypton/releases/latest";
const DAY: u64 = 86_400;
const STATE: &str = "update-check.json";

/// `3.1.0` or `v3.1.0` as numbers to compare.
#[must_use]
pub fn version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches('v').split('.').map(|part| part.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Whether `latest` is a newer release than `current`.
#[must_use]
pub fn newer(latest: &str, current: &str) -> bool {
    matches!((version(latest), version(current)), (Some(latest), Some(current)) if latest > current)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Only a person at a terminal is asked, and not in CI or when switched off.
fn wanted() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal() && env::var_os("CI").is_none() && env::var_os("KRYPTON_NO_UPDATE_CHECK").is_none()
}

/// Where the check remembers what it saw: `$KRYPTON_HOME`, else `~/.krypton`.
fn state_path() -> Option<PathBuf> {
    let home = env::var_os("KRYPTON_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(|dir| PathBuf::from(dir).join(".krypton")))?;
    Some(home.join(STATE))
}

/// Set one field of the state, which is always an object (anything else read from disk starts over).
fn set(state: &mut Value, key: &str, value: Value) {
    if !state.is_object() {
        *state = json!({});
    }
    if let Some(map) = state.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

fn read_state(path: &Path) -> Value {
    fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_else(|| json!({}))
}

fn write_state(path: &Path, state: &Value) {
    // a state file that cannot be written only means the next run asks GitHub again
    if let Some(dir) = path.parent() {
        if crate::runlog::ensure_ignored(dir).is_ok() {
            let _kept = fs::write(path, state.to_string()).is_ok();
        }
    }
}

fn latest_url() -> String {
    env::var("KRYPTON_UPDATE_URL").unwrap_or_else(|_| LATEST.to_string())
}

/// The latest release's version, or `None` when it cannot be learned quickly.
fn fetch_latest() -> Option<String> {
    let reply = ureq::get(&latest_url()).set("User-Agent", "krypton-cli").timeout(Duration::from_secs(2)).call().ok()?;
    let body: Value = serde_json::from_str(&reply.into_string().ok()?).ok()?;
    body.get("tag_name").and_then(Value::as_str).map(|tag| tag.trim_start_matches('v').to_string())
}

/// What to do with what is known: the version to offer, if any. Asks GitHub only when the last check is a day old.
fn offer_for(state: &mut Value, current: &str, at: u64, fetch: impl FnOnce() -> Option<String>) -> Option<String> {
    let checked = state.get("checked").and_then(Value::as_u64).unwrap_or(0);
    if at.saturating_sub(checked) >= DAY {
        if let Some(latest) = fetch() {
            set(state, "latest", json!(latest));
        }
        set(state, "checked", json!(at));
    }
    let latest = state.get("latest").and_then(Value::as_str)?.to_string();
    let declined = state.get("declined").and_then(Value::as_str);
    (newer(&latest, current) && declined != Some(latest.as_str())).then_some(latest)
}

/// Whether the answer to "Update now? [Y/n]" is a yes; Enter alone is yes.
#[must_use]
pub fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "" | "y" | "yes")
}

fn ask(latest: &str, current: &str) -> bool {
    let mut err = io::stderr().lock();
    let asked = write!(err, "\nKrypton {latest} is out (you have {current}). Update now? [Y/n] ").and_then(|()| err.flush()).is_ok();
    drop(err);
    let mut answer = String::new();
    asked && io::stdin().lock().read_line(&mut answer).is_ok() && is_yes(&answer)
}

/// Check, and ask when there is something newer. True when the person said yes: the run should then end with [`UPDATE_EXIT`].
#[must_use]
pub fn offer() -> bool {
    if !wanted() {
        return false;
    }
    let Some(path) = state_path() else { return false };
    let mut state = read_state(&path);
    let current = env!("CARGO_PKG_VERSION");
    let latest = offer_for(&mut state, current, now(), fetch_latest);
    let yes = latest.as_deref().is_some_and(|latest| ask(latest, current));
    if let (Some(latest), false) = (&latest, yes) {
        set(&mut state, "declined", json!(latest));
    }
    write_state(&path, &state);
    if yes {
        eprintln!("Updating Krypton ...");
    }
    yes
}

/// The release file built for this computer, as the release workflow names it; `None` on a computer no release is built for.
#[must_use]
pub const fn asset_name() -> Option<&'static str> {
    match (env::consts::OS.as_bytes(), env::consts::ARCH.as_bytes()) {
        (b"linux", b"x86_64") => Some("krypton-linux-x64"),
        (b"linux", b"aarch64") => Some("krypton-linux-arm64"),
        (b"macos", b"x86_64") => Some("krypton-macos-x64"),
        (b"macos", b"aarch64") => Some("krypton-macos-arm64"),
        (b"windows", b"x86_64") => Some("krypton-windows-x64.exe"),
        _ => None,
    }
}

fn update_error(message: impl Into<String>) -> Failure {
    Failure::Update(message.into())
}

/// Download `url` whole, refusing anything over [`MOST_BYTES`].
fn download(url: &str) -> Result<Vec<u8>, Failure> {
    let reply = ureq::get(url)
        .set("User-Agent", "krypton-cli")
        .timeout(Duration::from_secs(300))
        .call()
        .map_err(|error| update_error(format!("cannot download {url}: {error}")))?;
    let mut bytes = Vec::new();
    reply.into_reader().take(MOST_BYTES + 1).read_to_end(&mut bytes).map_err(|error| update_error(format!("the download of {url} stopped: {error}")))?;
    if u64::try_from(bytes.len()).map_or(true, |size| size > MOST_BYTES) {
        return Err(update_error(format!("{url} is larger than any Krypton release should be; nothing was changed")));
    }
    Ok(bytes)
}

/// The checksum `SHA256SUMS` gives for `name` (lines of `<hex>  <name>`, the format `sha256sum` writes).
#[must_use]
pub fn checksum_for<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let (hex, file) = (words.next()?, words.next()?);
        (file.trim_start_matches('*') == name).then_some(hex)
    })
}

/// The download link of the release file called `name`.
fn asset_url(release: &Value, name: &str) -> Option<String> {
    release
        .get("assets")?
        .as_array()?
        .iter()
        .find(|asset| asset.get("name").and_then(Value::as_str) == Some(name))?
        .get("browser_download_url")?
        .as_str()
        .map(str::to_string)
}

/// Put `bytes` in place of the program at `exe`. The new program is written beside it first, so a failed write leaves the old one working.
/// Windows will not overwrite a running program but lets it be renamed, so there the old one is moved aside to `krypton.old.exe` first.
fn replace(exe: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let fresh = exe.with_extension("new");
    fs::write(&fresh, bytes).map_err(|error| update_error(format!("cannot write {}: {error}", fresh.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fresh, fs::Permissions::from_mode(0o755))
            .map_err(|error| update_error(format!("cannot make {} runnable: {error}", fresh.display())))?;
    }
    if cfg!(windows) {
        let old = exe.with_extension("old.exe");
        // a krypton.old.exe left by the last update is no longer running, so it can go
        let _gone = fs::remove_file(&old).is_ok();
        fs::rename(exe, &old).map_err(|error| update_error(format!("cannot move {} aside: {error}", exe.display())))?;
    }
    fs::rename(&fresh, exe).map_err(|error| update_error(format!("cannot put the new program at {}: {error}", exe.display())))
}

/// `krypton update`: download the latest release's program for this computer, check it against the release's `SHA256SUMS`, and put it in
/// place of this one. Says so and changes nothing when this is already the latest.
pub fn install_latest() -> Result<(), Failure> {
    let name = asset_name().ok_or_else(|| update_error(format!("no Krypton release is built for {} on {}", env::consts::OS, env::consts::ARCH)))?;
    let url = latest_url();
    let reply = ureq::get(&url)
        .set("User-Agent", "krypton-cli")
        .timeout(Duration::from_secs(30))
        .call()
        .map_err(|error| update_error(format!("cannot ask GitHub for the latest release: {error}")))?;
    let release: Value = serde_json::from_str(&reply.into_string().map_err(|error| update_error(error.to_string()))?)
        .map_err(|error| update_error(format!("GitHub's answer could not be read: {error}")))?;
    let tag = release.get("tag_name").and_then(Value::as_str).unwrap_or_default().trim_start_matches('v').to_string();
    let current = env!("CARGO_PKG_VERSION");
    if !newer(&tag, current) {
        eprintln!("Krypton {current} is the latest release.");
        return Ok(());
    }
    let (program, sums) = (asset_url(&release, name), asset_url(&release, "SHA256SUMS"));
    let (Some(program), Some(sums)) = (program, sums) else {
        return Err(update_error(format!("release {tag} has no {name} or no SHA256SUMS; nothing was changed")));
    };
    eprintln!("Downloading Krypton {tag} ...");
    let sums = String::from_utf8(download(&sums)?).map_err(|_bad| update_error("SHA256SUMS is not text; nothing was changed"))?;
    let expected = checksum_for(&sums, name).ok_or_else(|| update_error(format!("SHA256SUMS does not list {name}; nothing was changed")))?.to_ascii_lowercase();
    let bytes = download(&program)?;
    if krypton_client::hex(&Sha256::digest(&bytes)) != expected {
        return Err(update_error(format!("the download of {name} does not match its checksum; nothing was changed")));
    }
    let exe = env::current_exe().map_err(|error| update_error(format!("cannot tell where this program is: {error}")))?;
    replace(&exe, &bytes)?;
    eprintln!("Updated Krypton {current} → {tag}.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Versions compare as numbers, with or without the v.
    #[test]
    fn test_newer() {
        assert!(newer("v3.1.0", "3.0.9") && newer("3.0.10", "3.0.9") && newer("4.0.0", "3.9.9"), "newer");
        assert!(!newer("3.0.0", "3.0.0") && !newer("2.9.0", "3.0.0") && !newer("garbage", "3.0.0"), "not newer");
    }

    // GitHub is asked at most once a day; a newer release is offered until it is declined.
    #[test]
    fn test_offer_for() {
        let mut state = json!({});
        assert_eq!(offer_for(&mut state, "3.0.0", DAY, || Some("3.1.0".to_string())), Some("3.1.0".to_string()), "first check finds it");
        assert_eq!(offer_for(&mut state, "3.0.0", DAY + 60, || panic!("asked twice in a day")), Some("3.1.0".to_string()), "remembered, not asked again");
        set(&mut state, "declined", json!("3.1.0"));
        assert_eq!(offer_for(&mut state, "3.0.0", DAY + 120, || None), None, "a no is kept for that version");
        assert_eq!(offer_for(&mut state, "3.0.0", 3 * DAY, || Some("3.2.0".to_string())), Some("3.2.0".to_string()), "the next release is offered");
        assert_eq!(offer_for(&mut json!({}), "3.0.0", DAY, || None), None, "no network: nothing to offer, no error");
    }

    // Each release file is found by its exact name in SHA256SUMS.
    #[test]
    fn test_checksum_for() {
        let sums = "aa11  krypton-linux-x64\nbb22 *krypton-windows-x64.exe\n";
        assert_eq!(checksum_for(sums, "krypton-linux-x64"), Some("aa11"), "text mode");
        assert_eq!(checksum_for(sums, "krypton-windows-x64.exe"), Some("bb22"), "binary mode star");
        assert_eq!(checksum_for(sums, "krypton-linux"), None, "a prefix is not a match");
    }

    // Enter alone means yes.
    #[test]
    fn test_is_yes() {
        assert!(is_yes("\n") && is_yes("Y") && is_yes("yes ") && !is_yes("n") && !is_yes("no"), "yes and no");
    }
}
