//! Test-order receipts from CI and the bounded fallback for repositories without them.

use crate::state_store::{JournalLine, StateStore};
use coalesce_connectors::GitHubConnector;
use coalesce_effects::{EffectsError, NotifyPort};
use coalesce_engine::{BatchId, EngineEvent, EngineSnapshot, PullRequestId, Revision};
use coalesce_parser::{failure_entry_file, parse_failure_reference, strip_ansi, strip_ci_prefix};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

const MARKER: &str = "COALESCE_TEST_ORDER_V1 ";
const LEGACY_MISSING_ORDERED_WORKFLOW: &str =
    "The dependency graph cleared this PR and the active CI provider is missing `ordered_ci_workflow` (see docs/ordered-target-ci.md)";
pub(crate) const MISSING_ORDERED_WORKFLOW: &str =
    "The dependency graph cleared this PR and ordered target CI is unavailable. Install coalesce-ordered-target.yml or set ordered_ci_workflow (see docs/ordered-target-ci.md)";
const MAX_FILES: usize = 128;
const MAX_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
struct Receipt {
    revision: String,
    files: Vec<String>,
    #[serde(default)]
    tests: Vec<String>,
}

fn read_receipt(log: &str, revision: &Revision) -> Option<Receipt> {
    let cleaned = strip_ansi(log);
    let mut receipts = cleaned
        .lines()
        .map(strip_ci_prefix)
        .filter_map(|line| line.strip_prefix(MARKER));
    let raw = receipts.next()?;
    if raw.len() > MAX_BYTES || receipts.next().is_some() {
        return None;
    }
    let receipt: Receipt = serde_json::from_str(raw).ok()?;
    if receipt.revision != revision.0 || receipt.files.is_empty() || receipt.files.len() > MAX_FILES
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    receipt
        .files
        .iter()
        .all(|file| {
            let path = Path::new(file);
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("py" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "mts")
            ) && path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
                && !file.chars().any(char::is_control)
                && seen.insert(file)
        })
        .then_some(receipt)
}

pub(crate) fn order_receipt(log: &str, revision: &Revision) -> Option<Vec<String>> {
    read_receipt(log, revision).map(|receipt| receipt.files)
}

pub(crate) fn verified_order(
    log: &str,
    revision: &Revision,
    files: &[String],
    tests: &[String],
) -> bool {
    let Some(receipt) = read_receipt(log, revision) else {
        return false;
    };
    receipt.files == files
        && !tests.is_empty()
        && tests.iter().all(|test| {
            receipt.tests.iter().any(|run| {
                let (test_file, selector) = test.split_once("::").unwrap_or((test, ""));
                let (actual_file, actual_selector) = run.split_once("::").unwrap_or((run, ""));
                selector == actual_selector
                    && files.iter().any(|file| file == actual_file)
                    && Path::new(actual_file).ends_with(test_file)
            })
        })
}

/// Keep every preceding file through the last failing file. A suffix is usable only if unique.
pub(crate) fn order_prefix(mut files: Vec<String>, failures: &[String]) -> Option<Vec<String>> {
    let mut last = 0;
    for id in failures {
        let reference = parse_failure_reference(id);
        let file = failure_entry_file(&reference)?;
        let mut matches = files.iter().enumerate().filter(|(_, candidate)| {
            let candidate = Path::new(candidate);
            candidate.ends_with(file) || file.ends_with(candidate)
        });
        let (index, _) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        last = last.max(index);
    }
    if failures.is_empty() {
        return None;
    }
    files.truncate(last + 1);
    Some(files)
}

#[derive(Deserialize)]
struct HeldOrder {
    batch: u32,
    pr: u64,
    head: Revision,
    retry_at: Option<u64>,
    #[serde(default)]
    reason: String,
}

fn same_head(line: &JournalLine, pr: PullRequestId, head: &Revision) -> bool {
    line.detail["pr"].as_u64() == Some(pr.0)
        && line.detail["head"].as_str() == Some(head.0.as_str())
}

fn record(store: &StateStore, kind: &str, detail: serde_json::Value) -> Result<(), EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: kind.into(),
            detail,
        })
        .map_err(|error| EffectsError::Ci(error.to_string()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn hold_for_order(
    store: &StateStore,
    github: &GitHubConnector,
    writes_comments: bool,
    batch: BatchId,
    pr: PullRequestId,
    head: &Revision,
    now: u64,
    delay: u64,
    reason: &str,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    let tried = journal
        .iter()
        .any(|line| line.kind == "order_hold_retried" && same_head(line, pr, head));
    let retry_at = (!tried).then(|| now.saturating_add(delay));
    record(
        store,
        "order_validation_held",
        serde_json::json!({
            "batch": batch.0, "pr": pr.0, "head": head.0, "retry_at": retry_at, "reason": reason,
        }),
    )?;
    if writes_comments
        && !journal
            .iter()
            .any(|line| line.kind == "order_hold_comment_attempted" && same_head(line, pr, head))
    {
        record(
            store,
            "order_hold_comment_attempted",
            serde_json::json!({ "pr": pr.0, "head": head.0 }),
        )?;
        let next_step = if tried {
            "Further validation requires a new commit or manual review.".to_owned()
        } else {
            format!("The queue will run ordinary CI once more after {delay} seconds. A repeat failure needs test-order evidence or manual review.")
        };
        let message = format!("Held for test-order validation. {reason}. {next_step}");
        if let Err(error) = github.queue_message(pr, &message).await {
            tracing::warn!(pr = pr.0, %error, "could not confirm test-order hold comment");
        }
    }
    Ok(vec![EngineEvent::OrderValidationHeld { batch }])
}

pub(crate) fn release_due_orders(
    store: &StateStore,
    snapshot: &EngineSnapshot,
    now: u64,
    ordered_workflow_configured: bool,
) -> Result<Vec<EngineEvent>, EffectsError> {
    if snapshot.target_branch_red {
        return Ok(vec![]);
    }
    let journal = store
        .read_journal()
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    let latest: BTreeMap<_, _> = journal
        .iter()
        .filter(|line| line.kind == "order_validation_held")
        .filter_map(|line| {
            let held: HeldOrder = serde_json::from_value(line.detail.clone()).ok()?;
            Some((PullRequestId(held.pr), held))
        })
        .collect();
    let mut events = Vec::new();
    for (&pr, held) in &latest {
        if snapshot.awaiting_target_run.contains(&pr)
            && snapshot
                .batches
                .iter()
                .rev()
                .find(|row| row.pull_requests.contains(&pr))
                .is_some_and(|row| row.id.0 == held.batch)
        {
            events.push(EngineEvent::OrderValidationHeld {
                batch: BatchId(held.batch),
            });
        }
    }
    for pr in &snapshot.order_held {
        if let Some(held) = latest.get(pr).filter(|held| {
            ordered_workflow_configured
                && held.retry_at.is_none()
                && matches!(
                    held.reason.as_str(),
                    MISSING_ORDERED_WORKFLOW | LEGACY_MISSING_ORDERED_WORKFLOW
                )
        }) {
            let previous = journal.iter().find(|line| {
                line.kind == "order_hold_workflow_retry" && same_head(line, *pr, &held.head)
            });
            if previous.is_none() {
                record(
                    store,
                    "order_hold_workflow_retry",
                    serde_json::json!({ "pr": pr.0, "head": held.head.0, "batch": held.batch }),
                )?;
            }
            if previous
                .is_none_or(|line| line.detail["batch"].as_u64() == Some(u64::from(held.batch)))
            {
                events.push(EngineEvent::RetryAfterOrderHold { pr: *pr });
            }
        }
        if let Some(held) = latest
            .get(pr)
            .filter(|held| held.retry_at.is_some_and(|retry_at| retry_at <= now))
        {
            // This event is safe to replay if the process exited after recording the retry.
            if !journal
                .iter()
                .any(|line| line.kind == "order_hold_retried" && same_head(line, *pr, &held.head))
            {
                record(
                    store,
                    "order_hold_retried",
                    serde_json::json!({ "pr": pr.0, "head": held.head.0 }),
                )?;
            }
            events.push(EngineEvent::RetryAfterOrderHold { pr: *pr });
        }
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_the_ordered_workflow_releases_a_configuration_hold_once() {
        let directory = tempfile::tempdir().unwrap();
        let store = StateStore::new(directory.path());
        store.ensure_dir().unwrap();
        let pr = PullRequestId(1);
        let mut snapshot = EngineSnapshot::default();
        snapshot.order_held.insert(pr);
        let record_hold = |batch| {
            record(
                &store,
                "order_validation_held",
                serde_json::json!({
                    "batch": batch, "pr": pr.0, "head": "tested", "retry_at": null,
                    "reason": MISSING_ORDERED_WORKFLOW,
                }),
            )
            .unwrap()
        };
        record_hold(1);
        assert!(release_due_orders(&store, &snapshot, 100, false)
            .unwrap()
            .is_empty());
        assert_eq!(
            release_due_orders(&store, &snapshot, 100, true).unwrap(),
            vec![EngineEvent::RetryAfterOrderHold { pr }]
        );
        record_hold(2);
        assert!(release_due_orders(&store, &snapshot, 101, true)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn an_order_hold_schedules_one_retry_at_the_default_interval() {
        let directory = tempfile::tempdir().unwrap();
        let store = StateStore::new(directory.path());
        store.ensure_dir().unwrap();
        let pr = PullRequestId(1);
        let mut snapshot = EngineSnapshot::default();
        snapshot.order_held.insert(pr);
        let held_at = 10;
        let retry_at = held_at + 15 * 60;
        record(
            &store,
            "order_validation_held",
            serde_json::json!({ "batch": 1, "pr": pr.0, "head": "tested", "retry_at": retry_at }),
        )
        .unwrap();
        assert!(release_due_orders(&store, &snapshot, retry_at - 1, false)
            .unwrap()
            .is_empty());
        for _ in 0..2 {
            assert!(matches!(
                &release_due_orders(&store, &snapshot, retry_at, false).unwrap()[..],
                [EngineEvent::RetryAfterOrderHold { pr: retry_pr }] if *retry_pr == pr
            ));
        }
        assert_eq!(
            store
                .read_journal()
                .unwrap()
                .iter()
                .filter(|line| line.kind == "order_hold_retried")
                .count(),
            1
        );
    }

    #[test]
    fn only_real_order_receipts_at_the_requested_revision_supply_a_prefix() {
        let revision = Revision("tested".into());
        let log = r#"2026-12-14T05:00:00Z COALESCE_TEST_ORDER_V1 {"revision":"tested","files":["tests/a.py","app/tests/b.py","tests/c.py"]}"#;
        let files = order_receipt(log, &revision).unwrap();
        assert_eq!(
            order_prefix(files, &["tests/b.py::test_order[one]".into()]).unwrap(),
            ["tests/a.py", "app/tests/b.py"],
        );
        assert!(order_receipt(log, &Revision("other".into())).is_none());
        assert!(order_receipt(&format!("{log}\n{log}"), &revision).is_none());
        assert!(order_receipt(&log.replace("tests/a.py", "../a.py"), &revision).is_none());
    }
}
