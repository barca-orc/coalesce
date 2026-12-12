use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("io reading {path:?}: {message}")]
    Io { path: PathBuf, message: String },
    #[error("unsupported or unknown construct in {path:?}: {message}")]
    Syntax { path: PathBuf, message: String },
    #[error("language {language} is not registered")]
    UnknownLanguage { language: String },
}
