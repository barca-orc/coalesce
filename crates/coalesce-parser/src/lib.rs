//! **Parsers** turn a workspace into a [`DependencyGraph`] used to choose tests
//! affected by a changeset. Each language ships as its own crate implementing
//! [`LanguageParser`].

mod error;
mod graph;
mod language;

pub use error::ParseError;
pub use graph::{DependencyGraph, TargetId, TargetKind};
pub use language::{
    path_is_file, ChangedFiles, LanguageParser, ParserRegistry, WorkspaceRoot,
};
