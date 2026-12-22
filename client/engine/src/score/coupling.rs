//! Coupling hot spots: files that many others lean on, or that lean on many others. Mirrors `engine/coupling.py`.
//!
//! Two kinds of edge, both between scanned files: import edges (resolved by the client) and namespace edges, from a shared global bag
//! such as `Racer.world = {...}` in one file and `Racer.world.create()` in another.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// For each file, the files it is linked to in either direction.
pub type Partners = BTreeMap<String, BTreeSet<String>>;

/// `(namespace, member)`, for example `("Racer", "world")`.
pub type Member = (String, String);

/// Per file, the `Namespace.member` pairs it assigns at top level (or reads).
pub type Assigned = BTreeMap<String, Vec<Member>>;

/// `(user file, providing file)` edges for shared-global members. A name is a shared namespace when at least `min_files` files assign
/// members on it at top level; a reference then points at every file that assigns that member. A member assigned by more than
/// `max_providers` files is a convention, not a provided value (`module.exports`, `exports.__esModule` in every `CommonJS` file), and links
/// nothing: counting it tied every file of such a project to every other.
#[must_use]
pub fn namespace_edges(defs: &Assigned, refs: &Assigned, min_files: usize, max_providers: usize) -> BTreeSet<(String, String)> {
    let mut providers: HashMap<&Member, BTreeSet<&str>> = HashMap::new();
    let mut per_namespace: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (file, members) in defs {
        for member in members {
            providers.entry(member).or_default().insert(file);
            per_namespace.entry(member.0.as_str()).or_default().insert(file);
        }
    }
    providers.retain(|_, files| files.len() <= max_providers);
    let shared: HashSet<&str> = per_namespace.into_iter().filter(|(_, files)| files.len() >= min_files).map(|(name, _)| name).collect();
    let mut edges = BTreeSet::new();
    for (user, members) in refs {
        let owners = members.iter().filter(|member| shared.contains(member.0.as_str())).filter_map(|member| providers.get(member)).flatten();
        edges.extend(owners.filter(|provider| **provider != user.as_str()).map(|provider| (user.clone(), (*provider).to_string())));
    }
    edges
}

/// For each file, the files it is linked to in either direction.
#[must_use]
pub fn partners(links: &BTreeSet<(String, String)>) -> Partners {
    let mut result = Partners::new();
    for (source, target) in links {
        result.entry(source.clone()).or_default().insert(target.clone());
        result.entry(target.clone()).or_default().insert(source.clone());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(namespace: &str, name: &str) -> Member {
        (namespace.to_string(), name.to_string())
    }

    // A shared global links its users to its providers.
    #[test]
    fn test_global_links() {
        let defs = BTreeMap::from([("a.js".to_string(), vec![member("Racer", "world")]), ("b.js".to_string(), vec![member("Racer", "car")])]);
        let refs = BTreeMap::from([("c.js".to_string(), vec![member("Racer", "world"), member("Other", "x")])]);
        let edges = namespace_edges(&defs, &refs, 2, 2);
        assert_eq!(edges, BTreeSet::from([("c.js".to_string(), "a.js".to_string())]));
        assert!(namespace_edges(&defs, &refs, 3, 2).is_empty(), "one file short of a shared namespace");
    }

    // `module.exports`, assigned by every CommonJS file, links nothing; a member with one provider still does.
    #[test]
    fn test_convention_links_nothing() {
        let file = |name: &str| (format!("{name}.js"), vec![member("module", "exports"), member("Racer", name)]);
        let defs: Assigned = ["a", "b", "c"].into_iter().map(file).collect();
        let refs = BTreeMap::from([("d.js".to_string(), vec![member("module", "exports"), member("Racer", "b")])]);
        assert_eq!(namespace_edges(&defs, &refs, 2, 2), BTreeSet::from([("d.js".to_string(), "b.js".to_string())]));
    }
}
