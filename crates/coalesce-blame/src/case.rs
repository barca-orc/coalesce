use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
pub struct BatchBlameCase {
    pub id: String,
    pub language: String,
    #[serde(default)]
    pub summary: String,
    pub arming_order: Vec<u64>,
    pub prs: Vec<PullRequestMeta>,
    pub observed: ObservedFailures,
}

#[derive(Debug, Deserialize)]
pub struct PullRequestMeta {
    pub number: u64,
    #[serde(default)]
    pub title: String,
    pub changed_files: Vec<PathBuf>,
}

#[derive(Debug, Deserialize)]
pub struct ObservedFailures {
    #[serde(default)]
    pub develop_failed: Vec<String>,
    #[serde(default)]
    pub batch_failed: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct BatchBlameAnswer {
    #[serde(default)]
    pub failures: Vec<AnswerFailure>,
    #[serde(default)]
    pub reject: Vec<u64>,
    #[serde(default)]
    pub land: Vec<u64>,
    #[serde(default)]
    pub retry: bool,
}

#[derive(Debug, Deserialize)]
pub struct AnswerFailure {
    pub failed: String,
    #[serde(default)]
    pub cause: String,
    #[serde(default)]
    pub implicated_by_imports: Vec<u64>,
}