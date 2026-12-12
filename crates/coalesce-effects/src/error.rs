use thiserror::Error;

#[derive(Debug, Error)]
pub enum EffectsError {
    #[error("vcs: {0}")]
    Vcs(String),
    #[error("ci: {0}")]
    Ci(String),
    #[error("notify: {0}")]
    Notify(String),
}
