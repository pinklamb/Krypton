//! The decision: replay the history, try several orders on changes none of them could have seen, take the one that would have kept the most
//! of the prompt cached, and reorder only when that order has clearly beaten the caller's.

use std::collections::HashMap;

use serde::Serialize;

use super::request::OrderRequest;
use super::sums::python_sum;

const WARMUP: usize = 10;
const WINDOW: usize = 200;
const MIN_CHANGES: usize = 8;
const MIN_GAIN: f64 = 0.02;

/// The orders Krypton tries for every request; when two keep the same share, the earlier one wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strategy {
    /// Fewest changes in the window first.
    StableFirst,
    /// Big files that rarely change first: each file's tokens weighed against how likely it is to change.
    TokenWeighted,
    /// The file whose last change is oldest first.
    LeastRecent,
    Alphabetical,
    ReverseAlphabetical,
}

const STRATEGIES: [Strategy; 5] =
    [Strategy::StableFirst, Strategy::TokenWeighted, Strategy::LeastRecent, Strategy::Alphabetical, Strategy::ReverseAlphabetical];

impl Strategy {
    const fn name(self) -> &'static str {
        match self {
            Self::StableFirst => "stable-first",
            Self::TokenWeighted => "token-weighted",
            Self::LeastRecent => "least-recent-first",
            Self::Alphabetical => "alphabetical",
            Self::ReverseAlphabetical => "reverse-alphabetical",
        }
    }

    /// Whether the order comes from the history, and so is rebuilt before every replayed change.
    const fn uses_history(self) -> bool {
        matches!(self, Self::StableFirst | Self::TokenWeighted | Self::LeastRecent)
    }
}

/// How the chosen order did against the caller's over the past changes that touched at least one file of the request.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Backtest {
    pub changes: usize,
    pub differing: usize,
    pub wins: usize,
    pub losses: usize,
    pub gain: f64,
    pub baseline_kept: f64,
    pub krypton_kept: f64,
}

/// One order Krypton tried, and the mean share of the prompt it would have kept.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tried {
    pub strategy: &'static str,
    pub kept: f64,
}

/// `reorder` with the best order Krypton tried, or `keep` with the caller's, and the reason either way.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Decision {
    pub action: &'static str,
    pub reason: String,
    pub strategy: &'static str,
    pub order: Vec<String>,
    pub backtest: Backtest,
    pub tried: Vec<Tried>,
}

/// What the history says at one moment: how often each file changed in the window, when it last changed, and where the window starts.
struct Window {
    counts: Vec<u32>,
    last: Vec<Option<usize>>,
    start: usize,
    seen: usize,
}

impl Window {
    fn new(files: usize) -> Self {
        Self { counts: vec![0; files], last: vec![None; files], start: 0, seen: 0 }
    }

    fn add(&mut self, number: usize, commit: &[usize]) {
        for &file in commit {
            self.counts[file] += 1;
            self.last[file] = Some(number);
        }
    }

    fn remove(&mut self, commit: &[usize]) {
        for &file in commit {
            self.counts[file] -= 1;
        }
    }

    /// Where the window is when the commit `number` comes next.
    const fn place(&mut self, number: usize) {
        self.start = number.saturating_sub(WINDOW);
        self.seen = number - self.start;
    }

    /// When the file last changed inside the window, or -1 when it did not.
    fn recent(&self, file: usize) -> i64 {
        match self.last[file] {
            Some(at) if at >= self.start => i64::try_from(at).unwrap_or(i64::MAX),
            _ => -1,
        }
    }
}

/// The request in index form: file `i` is the `i`-th of the caller's order, and each commit is the sorted request files it touched.
struct Problem<'a> {
    names: Vec<&'a str>,
    tokens: Vec<u64>,
    total: u64,
    /// Where each file stands when the names are sorted.
    rank: Vec<usize>,
    commits: Vec<Vec<usize>>,
    in_flux: Vec<bool>,
}

impl<'a> Problem<'a> {
    fn new(request: &'a OrderRequest) -> Self {
        let names: Vec<&str> = request.files.iter().map(|file| file.path.as_str()).collect();
        let index: HashMap<&str, usize> = names.iter().enumerate().map(|(number, name)| (*name, number)).collect();
        let mut by_name: Vec<usize> = (0..names.len()).collect();
        by_name.sort_by(|&a, &b| names[a].cmp(names[b]));
        let mut rank = vec![0; names.len()];
        for (place, &file) in by_name.iter().enumerate() {
            rank[file] = place;
        }
        let commits = request.history.iter().map(|paths| touched(paths, &index)).collect();
        let mut in_flux = vec![false; names.len()];
        request.in_flux.iter().filter_map(|path| index.get(path.as_str())).for_each(|&file| in_flux[file] = true);
        let tokens: Vec<u64> = request.files.iter().map(|file| file.tokens).collect();
        Self { total: tokens.iter().sum(), names, tokens, rank, commits, in_flux }
    }

    /// `round(count / busiest, 4)`, the way Python rounds a float (the exact value, ties to even).
    fn index_of(count: u32, busiest: u32) -> f64 {
        if busiest == 0 {
            return 0.0;
        }
        let ratio = f64::from(count) / f64::from(busiest);
        format!("{ratio:.4}").parse().unwrap_or(ratio)
    }

    fn files(&self) -> Vec<usize> {
        (0..self.names.len()).collect()
    }

    /// Fewest changes first; files in flux count as the busiest, and ties break by name.
    fn stable_first(&self, window: &Window, use_flux: bool) -> Vec<usize> {
        let busiest = window.counts.iter().copied().max().unwrap_or(0);
        let table: Vec<f64> = (0..=busiest).map(|count| Self::index_of(count, busiest)).collect();
        let key = |file: usize| if use_flux && self.in_flux[file] { 1.0 } else { table[window.counts[file] as usize] };
        let mut order = self.files();
        order.sort_by(|&a, &b| key(a).total_cmp(&key(b)).then(self.rank[a].cmp(&self.rank[b])));
        order
    }

    /// Highest `tokens * (1 - p) / p` first, where `p` is the file's smoothed chance of changing in one commit; files in flux go last.
    fn token_weighted(&self, window: &Window, use_flux: bool) -> Vec<usize> {
        let commits = window.seen as f64 + 1.0;
        let score = |file: usize| {
            if use_flux && self.in_flux[file] {
                return -1.0;
            }
            let chance = (f64::from(window.counts[file]) + 0.5) / commits;
            self.tokens[file] as f64 * (1.0 - chance) / chance
        };
        let mut order = self.files();
        order.sort_by(|&a, &b| score(b).total_cmp(&score(a)).then(self.rank[a].cmp(&self.rank[b])));
        order
    }

    /// The file whose last change is oldest first (never changed comes first); files in flux go last.
    fn least_recent(&self, window: &Window, use_flux: bool) -> Vec<usize> {
        let key = |file: usize| if use_flux && self.in_flux[file] { i64::MAX } else { window.recent(file) };
        let mut order = self.files();
        order.sort_by(|&a, &b| key(a).cmp(&key(b)).then(self.rank[a].cmp(&self.rank[b])));
        order
    }

    fn by_name(&self, reverse: bool) -> Vec<usize> {
        let mut order = self.files();
        order.sort_by(|&a, &b| if reverse { self.rank[b].cmp(&self.rank[a]) } else { self.rank[a].cmp(&self.rank[b]) });
        order
    }

    fn order_of(&self, strategy: Strategy, window: &Window, use_flux: bool) -> Vec<usize> {
        match strategy {
            Strategy::StableFirst => self.stable_first(window, use_flux),
            Strategy::TokenWeighted => self.token_weighted(window, use_flux),
            Strategy::LeastRecent => self.least_recent(window, use_flux),
            Strategy::Alphabetical => self.by_name(false),
            Strategy::ReverseAlphabetical => self.by_name(true),
        }
    }

    /// The share of the prompt kept when the files marked in `changed` changed: everything before the first of them in `order`.
    fn share(&self, order: &[usize], changed: &[bool]) -> f64 {
        let kept: u64 = order.iter().take_while(|&&file| !changed[file]).map(|&file| self.tokens[file]).sum();
        kept as f64 / self.total as f64
    }

    /// One replayed change: the caller's share first, then each strategy's, in `STRATEGIES` order.
    fn row(&self, fixed: &[Option<Vec<usize>>], window: &Window, changed: &[bool]) -> Vec<f64> {
        let mut row = vec![self.share(&self.files(), changed)];
        for (strategy, kept) in STRATEGIES.iter().zip(fixed) {
            row.push(kept.as_ref().map_or_else(|| self.share(&self.order_of(*strategy, window, false), changed), |order| self.share(order, changed)));
        }
        row
    }

    /// Replay every change after the warm-up: each order is built from the history before that change only.
    fn replay(&self) -> Vec<Vec<f64>> {
        let empty = Window::new(self.names.len());
        let fixed: Vec<Option<Vec<usize>>> =
            STRATEGIES.iter().map(|&strategy| (!strategy.uses_history()).then(|| self.order_of(strategy, &empty, false))).collect();
        let (mut window, mut changed, mut rows) = (Window::new(self.names.len()), vec![false; self.names.len()], Vec::new());
        for (number, commit) in self.commits.iter().enumerate() {
            if number >= WARMUP && !commit.is_empty() {
                window.place(number);
                mark(&mut changed, commit, true);
                rows.push(self.row(&fixed, &window, &changed));
                mark(&mut changed, commit, false);
            }
            window.add(number, commit);
            if number >= WINDOW {
                window.remove(&self.commits[number - WINDOW]);
            }
        }
        rows
    }

    /// The window of the latest commits, which the order to send is built from.
    fn latest(&self) -> Window {
        let mut window = Window::new(self.names.len());
        window.place(self.commits.len());
        for (number, commit) in self.commits.iter().enumerate().skip(window.start) {
            window.add(number, commit);
        }
        window
    }

    fn names_of(&self, order: &[usize]) -> Vec<String> {
        order.iter().map(|&file| self.names[file].to_string()).collect()
    }
}

/// The request files one commit touched, sorted and without repeats.
fn touched(paths: &[String], index: &HashMap<&str, usize>) -> Vec<usize> {
    let mut files: Vec<usize> = paths.iter().filter_map(|path| index.get(path.as_str()).copied()).collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// Set or clear the flag of each of these files.
fn mark(flags: &mut [bool], files: &[usize], value: bool) {
    for &file in files {
        flags[file] = value;
    }
}

/// The mean of each column (the caller's order, then each strategy); all zero when nothing was replayed.
fn column_means(rows: &[Vec<f64>]) -> Vec<f64> {
    (0..=STRATEGIES.len())
        .map(|column| if rows.is_empty() { 0.0 } else { python_sum(&rows.iter().map(|row| row[column]).collect::<Vec<_>>()) / rows.len() as f64 })
        .collect()
}

/// The strategy that kept the most on average; the first of equals.
fn best(means: &[f64]) -> usize {
    let mut chosen = 0;
    for (number, &kept) in means.iter().enumerate().skip(1).take(STRATEGIES.len()) {
        if kept > means[chosen + 1] {
            chosen = number - 1;
        }
    }
    chosen
}

/// The chosen strategy's column against the caller's: wins, losses and the mean shares.
fn compare(rows: &[Vec<f64>], column: usize, means: &[f64]) -> Backtest {
    let wins = rows.iter().filter(|row| row[column] > row[0]).count();
    let losses = rows.iter().filter(|row| row[column] < row[0]).count();
    let (baseline_kept, krypton_kept) = (means[0], means[column]);
    Backtest { changes: rows.len(), differing: wins + losses, wins, losses, gain: krypton_kept - baseline_kept, baseline_kept, krypton_kept }
}

/// `f"{value:+.1%}"`.
fn signed_percent(value: f64) -> String {
    format!("{:+.1}%", value * 100.0)
}

/// Why NOT to reorder, or `None` when the best order Krypton tried has earned it.
fn refusal(result: &Backtest, name: &str, same_order: bool) -> Option<String> {
    if result.changes < MIN_CHANGES {
        return Some(format!("only {} past changes touched these files (need {MIN_CHANGES}): too little history", result.changes));
    }
    if same_order {
        return Some(format!("the best order Krypton tried ({name}) is the same as yours"));
    }
    if result.gain < MIN_GAIN {
        return Some(format!("the best order Krypton tried ({name}) would have kept {} of the prompt (need +2%)", signed_percent(result.gain)));
    }
    if result.wins <= result.losses {
        return Some(format!(
            "the best order Krypton tried ({name}) was ahead in {} of {} differing changes (need more wins than losses)",
            result.wins, result.differing
        ));
    }
    None
}

/// Try every strategy on the history, keep the best, and reorder only when it shows a clear gain over the caller's order.
#[must_use]
pub fn decide(request: &OrderRequest) -> Decision {
    let problem = Problem::new(request);
    let rows = problem.replay();
    let means = column_means(&rows);
    let chosen = best(&means);
    let (strategy, backtest) = (STRATEGIES[chosen], compare(&rows, chosen + 1, &means));
    let tried = STRATEGIES.iter().zip(means.iter().skip(1)).map(|(strategy, &kept)| Tried { strategy: strategy.name(), kept }).collect();
    let ours = problem.order_of(strategy, &problem.latest(), true);
    let baseline = problem.files();
    if let Some(reason) = refusal(&backtest, strategy.name(), ours == baseline) {
        return Decision { action: "keep", reason, strategy: strategy.name(), order: problem.names_of(&baseline), backtest, tried };
    }
    let reason = format!(
        "the {} order would have kept {} more of the prompt than yours, ahead in {} of {} differing changes (best of {} orders tried)",
        strategy.name(),
        signed_percent(backtest.gain),
        backtest.wins,
        backtest.differing,
        STRATEGIES.len()
    );
    Decision { action: "reorder", reason, strategy: strategy.name(), order: problem.names_of(&ours), backtest, tried }
}

#[cfg(test)]
mod tests {
    use super::{best, decide, STRATEGIES};
    use crate::order::request::{OrderFile, OrderRequest};

    fn request(files: &[(&str, u64)], history: &[&[&str]]) -> OrderRequest {
        OrderRequest {
            wire_version: 1,
            files: files.iter().map(|&(path, tokens)| OrderFile { path: path.to_string(), tokens }).collect(),
            history: history.iter().map(|commit| commit.iter().map(|path| (*path).to_string()).collect()).collect(),
            in_flux: Vec::new(),
        }
    }

    // The first of equal means wins.
    #[test]
    fn test_best_tie() {
        assert_eq!(best(&[0.1, 0.5, 0.5, 0.2, 0.0, 0.5]), 0, "a tie goes to the earlier strategy");
        assert_eq!(best(&[0.1, 0.2, 0.6, 0.2, 0.0, 0.5]), 1, "the highest mean wins");
    }

    // Every strategy is reported.
    #[test]
    fn test_all_tried() {
        let history: Vec<&[&str]> = vec![&["a"]; 30];
        let decision = decide(&request(&[("a", 5), ("b", 5)], &history));
        assert_eq!(decision.tried.len(), STRATEGIES.len(), "each strategy has a row");
    }

    // A big file goes before a small one that changes about as often.
    #[test]
    fn test_token_weighted() {
        // `small` changes every 10th commit and `big` every 7th: by counts `small` leads, but `big` carries 500 times the tokens
        let history: Vec<Vec<&str>> = (0..120_usize)
            .map(|number| {
                let mut commit = vec!["hot"];
                commit.extend((number % 10 == 3).then_some("small"));
                commit.extend((number % 7 == 5).then_some("big"));
                commit
            })
            .collect();
        let slices: Vec<&[&str]> = history.iter().map(Vec::as_slice).collect();
        let decision = decide(&request(&[("hot", 10), ("small", 10), ("big", 5000)], &slices));
        let kept = |name: &str| decision.tried.iter().find(|tried| tried.strategy == name).map_or(0.0, |tried| tried.kept);
        assert!(kept("token-weighted") > kept("stable-first"), "{:?}", decision.tried);
        assert_eq!(decision.order.first().map(String::as_str), Some("big"), "{}", decision.reason);
    }
}
