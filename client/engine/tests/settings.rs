//! What a client may change: file selection only. A repository's own `.gitattributes` patterns come as `*_extra` and add to the defaults.

#![allow(clippy::unwrap_used, reason = "a test may stop at the first surprise")]

use krypton_engine::Settings;
use serde_json::{json, Map, Value};

fn overrides(value: &Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

// Extra globs add to the defaults instead of replacing them.
#[test]
fn test_extra_globs() {
    let settings =
        Settings::from_request("standard", &overrides(&json!({ "vendored_path_globs_extra": ["legacy/**"], "generated_path_globs_extra": ["**/*.gen.py"] })))
            .unwrap();
    assert!(settings.vendored.matches("legacy/a.py") && settings.vendored.matches("node_modules/x/y.js"));
    assert!(settings.generated.matches("pkg/a.gen.py") && settings.generated.matches("pkg/a.min.js"));
    assert!(!settings.vendored.matches("src/a.py"));
}

// Thresholds are still not settable.
#[test]
fn test_locked_thresholds() {
    let refused = Settings::from_request("standard", &overrides(&json!({ "line_threshold": 5 }))).err().unwrap();
    assert!(refused.contains("line_threshold"), "{refused}");
}
