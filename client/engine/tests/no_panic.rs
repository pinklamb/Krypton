//! Malformed uploads must come back as a refusal, never as a panic. Thousands of damaged copies of a real request go through the whole engine
//! (parse, validate, score, shape); each one must either score or return a `ScoreError`, and a refusal must carry a 4xx status.

#![allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::type_complexity,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise and index its own fixtures"
)]

use std::error::Error;
use std::panic::{catch_unwind, set_hook, take_hook, AssertUnwindSafe};
use std::sync::Mutex;

use krypton_engine::{answer_order, parse_score_request, score, shape_result};
use serde_json::{json, Value};

const BODY: &str = include_str!("fixtures/body.json");
const CASES: u64 = 2500;

/// The panic hook is global to the process, so the fuzz tests take turns.
static TURN: Mutex<()> = Mutex::new(());

/// Where the last panic happened (the hook records it so a failure says which line broke).
static WHERE: Mutex<String> = Mutex::new(String::new());

/// A small deterministic generator: the same cases every run, no dependency.
struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap_or(1)).unwrap_or(0)
    }
}

/// A key (or index) and the value under it.
type Child<'a> = (String, &'a Value);

/// Every place in the document that can be damaged, as a path of keys and indexes.
fn paths(value: &Value, here: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    out.push(here.clone());
    let children: Vec<Child> = match value {
        Value::Array(items) => items.iter().enumerate().map(|(index, item)| (index.to_string(), item)).collect(),
        Value::Object(map) => map.iter().map(|(key, item)| (key.clone(), item)).collect(),
        _ => return,
    };
    for (key, child) in children {
        here.push(key);
        paths(child, here, out);
        here.pop();
    }
}

fn at<'a>(root: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    path.iter().try_fold(root, |value, key| match value {
        Value::Array(items) => items.get_mut(key.parse::<usize>().ok()?),
        Value::Object(map) => map.get_mut(key),
        _ => None,
    })
}

fn replacement(rng: &mut Rng, length: usize) -> Value {
    let options = [
        json!(0),
        json!(1),
        json!(-1),
        json!(2),
        json!(length),
        json!(length + 1),
        json!(1_000_000_000_i64),
        json!(i64::MAX),
        json!(u64::MAX),
        json!(-9_007_199_254_740_993_i64),
        json!(1.5),
        json!(1e300),
        json!(null),
        json!(true),
        json!(""),
        json!("é💥\u{0}"),
        json!("x".repeat(70_000)),
        json!([]),
        json!({}),
        json!([[1]]),
        json!({"a": 1}),
    ];
    options.get(rng.below(options.len())).cloned().unwrap_or(Value::Null)
}

fn damage(root: &mut Value, rng: &mut Rng) {
    let mut all = Vec::new();
    paths(root, &mut Vec::new(), &mut all);
    let path = all.get(rng.below(all.len())).cloned().unwrap_or_default();
    let (last, parent_path) = match path.split_last() {
        Some((last, rest)) => (last.clone(), rest.to_vec()),
        None => return,
    };
    let kind = rng.below(6);
    let replace = replacement(rng, 36);
    let Some(parent) = at(root, &parent_path) else { return };
    match (parent, kind) {
        (Value::Array(items), 0) => drop(items.pop()),
        (Value::Array(items), 1) => items.truncate(rng.below(items.len() + 1)),
        (Value::Array(items), 2) if items.len() > 1 => {
            let (a, b) = (rng.below(items.len()), rng.below(items.len()));
            items.swap(a, b);
        }
        (Value::Array(items), 3) => items.extend(items.clone()),
        (Value::Object(map), 0 | 1) => drop(map.remove(&last)),
        (Value::Array(items), _) => {
            if let Some(slot) = last.parse::<usize>().ok().and_then(|index| items.get_mut(index)) {
                *slot = replace;
            }
        }
        (Value::Object(map), _) => drop(map.insert(last, replace)),
        _ => {}
    }
}

/// Run one body through the engine. `Ok(None)` is a clean refusal, `Ok(Some(status))` is a score.
fn run(body: &[u8]) -> Result<Option<u16>, Box<dyn Error>> {
    let request = match parse_score_request(body) {
        Ok(request) => request,
        Err(refusal) => return refusal_status(refusal.status).map(|()| None),
    };
    let detail = request.options.detail;
    match score(request) {
        Ok(scored) => {
            shape_result(&scored.result, detail)?;
            Ok(Some(200))
        }
        Err(refusal) => refusal_status(refusal.status).map(|()| None),
    }
}

fn refusal_status(status: u16) -> Result<(), Box<dyn Error>> {
    if (400..500).contains(&status) {
        return Ok(());
    }
    Err(format!("a malformed upload was answered with {status}, not a 4xx").into())
}

/// Damage `original` `cases` times and run each copy through `run`; every copy must score or be refused with a 4xx, never panic.
fn fuzz(original: &Value, cases: u64, seed: u64, run: &dyn Fn(&[u8]) -> Result<Option<u16>, Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
    let _turn = TURN.lock().map_err(|error| error.to_string())?;
    let mut rng = Rng(seed);
    set_hook(Box::new(|info| {
        if let Ok(mut place) = WHERE.lock() {
            let trace = std::backtrace::Backtrace::force_capture().to_string();
            let ours: Vec<&str> = trace.lines().filter(|line| line.contains("krypton_engine::") || line.contains("src/")).take(6).collect();
            *place = format!("{info} via {}", ours.join(" <- "));
        }
    }));
    let mut failures = Vec::new();
    let (mut scored, mut refused) = (0_u32, 0_u32);
    for case in 0..cases {
        let mut body = original.clone();
        for _ in 0..=rng.below(3) {
            damage(&mut body, &mut rng);
        }
        let text = body.to_string();
        match catch_unwind(AssertUnwindSafe(|| run(text.as_bytes()))) {
            Ok(Ok(Some(_))) => scored += 1,
            Ok(Ok(None)) => refused += 1,
            Ok(Err(error)) => failures.push(format!("case {case}: {error}")),
            Err(_) => failures.push(format!("case {case} panicked at {}", WHERE.lock().map_or_else(|_poisoned| String::new(), |place| place.clone()))),
        }
    }
    drop(take_hook());
    failures.sort();
    failures.dedup_by(|a, b| a.split(" at ").nth(1) == b.split(" at ").nth(1) && a.contains("panicked") && b.contains("panicked"));
    if !failures.is_empty() {
        let first = failures.iter().take(12).cloned().collect::<Vec<_>>().join(
            "
",
        );
        return Err(format!(
            "{} kinds of failure, first ones:
{first}
({scored} scored, {refused} refused)",
            failures.len()
        )
        .into());
    }
    if scored == 0 || refused == 0 {
        return Err(format!("the fuzz must reach both outcomes ({scored} scored, {refused} refused)").into());
    }
    Ok(())
}

// Damaged requests never panic.
#[test]
fn test_score_fuzz() -> Result<(), Box<dyn Error>> {
    fuzz(&serde_json::from_str(BODY)?, CASES, 0x9E37_79B9_7F4A_7C15, &run)
}

/// An order request with real-looking history: six files, sixty commits that touch them unevenly.
fn order_original() -> Value {
    let files = ["src/a.py", "src/b.py", "src/c.py", "lib/d.ts", "lib/e.ts", "f.js"];
    let history: Vec<Value> = (0..60_usize)
        .map(|commit| json!(files.iter().enumerate().filter(|(index, _)| commit % (index + 1) == 0).map(|(_, name)| *name).collect::<Vec<_>>()))
        .collect();
    json!({ "wire_version": 1, "files": files.iter().enumerate().map(|(index, name)| json!({ "path": name, "tokens": 100 * (index + 1) })).collect::<Vec<_>>(), "history": history, "in_flux": ["f.js"] })
}

/// Run one order body: `Ok(None)` is a clean refusal, `Ok(Some(status))` is an answer.
fn run_order(body: &[u8]) -> Result<Option<u16>, Box<dyn Error>> {
    match answer_order(body) {
        Ok(_) => Ok(Some(200)),
        Err(refusal) => refusal_status(refusal.status).map(|()| None),
    }
}

// Damaged order requests never panic.
#[test]
fn test_order_fuzz() -> Result<(), Box<dyn Error>> {
    fuzz(&order_original(), 4000, 0xD1B5_4A32_D192_ED03, &run_order)
}

/// Two line lengths that add up past `usize::MAX` used to wrap to a small total, slip under the size limit and ask for an enormous buffer.
// Line lengths that overflow are refused as too large.
#[test]
fn test_overflow_lengths() -> Result<(), Box<dyn Error>> {
    let mut body: Value = serde_json::from_str(BODY)?;
    body["files"][0]["lines"] = json!([[u64::MAX, []], [3, []], [u64::MAX, []]]);
    let refusal = parse_score_request(body.to_string().as_bytes()).and_then(score).err().ok_or("the request was accepted")?;
    if (refusal.status, refusal.code) != (413, "too_large") {
        return Err(format!("expected 413 too_large, got {}: {}", refusal.status, refusal.message).into());
    }
    Ok(())
}
