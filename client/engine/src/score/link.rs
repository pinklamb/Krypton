//! Cross-file facts: import counts, change frequency, coupling weights; the import edges and each file's link partners.
//! Mirrors `_link_files` and `_with_coupling` in `engine/run.py`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::coupling::{namespace_edges, partners, Member, Partners};
use super::file::Analyzed;
use super::rules::{coupling_hotspot, coupling_weights, links};
use super::settings::Settings;

pub type Edges = BTreeSet<(String, String)>;

/// Each file's imports as candidate paths: the first one that was scanned is the one reached.
pub type Imports = HashMap<String, Vec<Vec<String>>>;

/// What linking found beyond the findings themselves.
pub struct Linked {
    pub edges: Edges,
    pub partners: Partners,
}

/// Distinct scanned files these imports reach: the first candidate of each import that is scanned; never itself.
fn resolve_choices(importer: &str, choices: &[Vec<String>], scanned: &BTreeSet<String>) -> BTreeSet<String> {
    let mut reached: BTreeSet<String> =
        choices.iter().filter_map(|candidates| candidates.iter().find(|candidate| scanned.contains(*candidate))).cloned().collect();
    reached.remove(importer);
    reached
}

fn members(pairs: &[(String, String)]) -> Vec<Member> {
    pairs.to_vec()
}

/// Fill in each finding's import count, change frequency and coupling weight, and flag coupling hot spots no other rule flagged.
pub fn link(analyzed: &mut [Analyzed], imports: &Imports, change_frequency: Option<&HashMap<String, f64>>, settings: &Settings) -> Linked {
    let scanned: BTreeSet<String> = analyzed.iter().map(|item| item.finding.filename.clone()).collect();
    let mut edges = Edges::new();
    for item in analyzed.iter_mut() {
        let targets = match (&item.metrics, imports.get(&item.finding.filename)) {
            (Some(_), Some(choices)) => resolve_choices(&item.finding.filename, choices, &scanned),
            _ => BTreeSet::new(),
        };
        edges.extend(targets.iter().map(|target| (item.finding.filename.clone(), target.clone())));
        item.finding.relative_import_count = targets.len();
        if let Some(found) = change_frequency {
            item.finding.change_frequency = found.get(&item.finding.filename).copied();
        }
    }
    let (defs, refs) = namespaces(analyzed);
    let shared = namespace_edges(&defs, &refs, settings.namespace_min_files, settings.namespace_max_providers);
    let all = links(&scanned, &[&edges, &shared]);
    let weights = coupling_weights(&scanned, &all);
    for item in analyzed.iter_mut() {
        item.finding.coupling_weight = weights.get(&item.finding.filename).copied().unwrap_or(0);
        if !item.finding.flagged && coupling_hotspot(&item.finding, settings) {
            item.finding.flagged = true;
            item.finding.flag_reason = Some("coupling_hotspot");
        }
    }
    Linked { edges, partners: partners(&all) }
}

type Namespaces = BTreeMap<String, Vec<Member>>;

fn namespaces(analyzed: &[Analyzed]) -> (Namespaces, Namespaces) {
    let live = analyzed.iter().filter_map(|item| item.metrics.as_ref().map(|metrics| (item.finding.filename.clone(), metrics)));
    let mut defs = Namespaces::new();
    let mut refs = Namespaces::new();
    for (name, metrics) in live {
        defs.insert(name.clone(), members(&metrics.namespace_defs));
        refs.insert(name, members(&metrics.namespace_refs));
    }
    (defs, refs)
}
