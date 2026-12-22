//! The analysis rules, run over a received tree (the flat arrays of the wire format). Stage 1: decisions, nesting, scopes, outputs
//! and async boundaries. Each module mirrors one Python module of the engine and is pinned to it by `analysis_parity.py`.

mod branches;
mod collectors;
mod config;
mod error;
mod input;
mod nesting;
mod scopes;
mod validate;
mod walk;

pub use branches::Branch;
pub use config::{Config, ConfigIn};
pub use error::AnalysisError;
pub use input::{FileIn, Meta, RawTree, RequestIn};
use input::{Index, Tree};
pub use validate::{validate_tree, TreeError};
pub use walk::{FileMetrics, FunctionStats};

/// Analyze one received file.
///
/// # Errors
///
/// - [`AnalysisError::Invalid`] when the tree is not well formed: the first problem and the JSON path it concerns.
/// - [`AnalysisError::TooWide`] when one node has more children than the configured limit.
/// - [`AnalysisError::MissingText`] when a rule needs the text or fingerprint of a node the client sent none for.
/// - [`AnalysisError::Internal`] when a rule breaks its own invariant. This is never expected and is reported, not hidden.
pub fn analyze(file: FileIn, cfg: &Config) -> Result<FileMetrics, AnalysisError> {
    let size = (file.lines.len(), file.text_len);
    let (path, is_python, in_test) = (file.path, file.language == "python", file.in_test);
    validate_tree(&file.tree, &file.at).map_err(|error| AnalysisError::Invalid { message: error.message, path: error.path })?;
    let index = Index::new(Tree::from_validated(file.tree));
    let mut walk = walk::Walk::new(index.root(), cfg, is_python, in_test, size);
    walk.run()?;
    Ok(walk.finish(path))
}

/// A received tree that passed validation, ready to be measured and walked.
pub struct Prepared {
    tree: Tree,
}

/// Validate a received tree and keep it.
///
/// # Errors
///
/// [`AnalysisError::Invalid`] with the first problem and the JSON path it concerns.
pub fn prepare(tree: RawTree, at: &str) -> Result<Prepared, AnalysisError> {
    validate_tree(&tree, at).map_err(|error| AnalysisError::Invalid { message: error.message, path: error.path })?;
    Ok(Prepared { tree: Tree::from_validated(tree) })
}

impl Prepared {
    /// Where the root ends: `(character offset, line)`, to check the tree fits the text it describes.
    #[must_use]
    pub fn root_end(&self) -> (usize, usize) {
        self.tree.root_end()
    }

    /// `(has_error, error_coverage)` over a text of `text_len` characters.
    #[must_use]
    pub fn error_measures(&self, text_len: usize) -> (bool, f64) {
        self.tree.error_measures(text_len)
    }

    /// Walk the tree. `size` is `(physical lines, characters)` of the text.
    ///
    /// # Errors
    ///
    /// [`AnalysisError::TooWide`], [`AnalysisError::MissingText`] or [`AnalysisError::Internal`], as [`analyze`] gives them.
    pub fn walk(self, cfg: &Config, path: String, is_python: bool, in_test: bool, size: (usize, usize)) -> Result<FileMetrics, AnalysisError> {
        let index = Index::new(self.tree);
        let mut walk = walk::Walk::new(index.root(), cfg, is_python, in_test, size);
        walk.run()?;
        Ok(walk.finish(path))
    }
}
