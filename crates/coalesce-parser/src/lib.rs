//! **Parsers** turn a workspace into a [`DependencyGraph`] used to choose tests
//! affected by a changeset. Each language ships as its own crate implementing
//! [`LanguageParser`].

mod ci_failure;
mod ci_log;
mod error;
mod graph;
mod imports;
mod language;

pub use ci_failure::{
    failure_entry_file, failure_reference_id, has_test_source_extension,
    has_vitest_source_extension, parse_failure_reference, pytest_base_id, pytest_node_ids_match,
    scan_ci_log, FailureKind, FailureReference, LogLocation,
};
pub use ci_log::{digest_ci_log, strip_ansi, strip_ci_prefix, CiLogDigest};
pub use error::ParseError;
pub use graph::{DependencyGraph, TargetId, TargetKind};
pub use imports::{normalize_path, python_module_to_file, resolve_python_relative, ImportGraph};
pub use language::{path_is_file, ChangedFiles, LanguageParser, ParserRegistry, WorkspaceRoot};
