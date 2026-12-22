//! The engine settings the walk reads, as the Python engine's config gives them (one source of truth: the caller passes the values).

use std::collections::HashSet;

use serde::Deserialize;

use crate::digest::expression_digest;

#[derive(Debug, Deserialize)]
pub struct ConfigIn {
    pub score_cap: i64,
    pub lazy_children_threshold: usize,
    pub max_children: usize,
    pub count_optional_calls: bool,
    pub control_flow_booleans: bool,
    pub async_listener_methods: Vec<String>,
    pub async_constructors: Vec<String>,
    pub py_async_listener_methods: Vec<String>,
    pub py_async_decorators: Vec<String>,
    pub py_async_constructors: Vec<String>,
}

/// The settings plus the name lists as digests: a received tree carries digests of names, never the names.
#[derive(Debug)]
pub struct Config {
    pub raw: ConfigIn,
    pub js_listeners: HashSet<String>,
    pub js_constructors: HashSet<String>,
    pub py_listeners: HashSet<String>,
    pub py_decorators: HashSet<String>,
    pub py_constructors: HashSet<String>,
    pub onmessage: HashSet<String>,
}

fn digests(names: &[String]) -> HashSet<String> {
    names.iter().map(|name| expression_digest(name)).collect()
}

impl Config {
    #[must_use]
    pub fn new(raw: ConfigIn) -> Self {
        Self {
            js_listeners: digests(&raw.async_listener_methods),
            js_constructors: digests(&raw.async_constructors),
            py_listeners: digests(&raw.py_async_listener_methods),
            py_decorators: digests(&raw.py_async_decorators),
            py_constructors: digests(&raw.py_async_constructors),
            onmessage: digests(&["onmessage".to_string()]),
            raw,
        }
    }
}
