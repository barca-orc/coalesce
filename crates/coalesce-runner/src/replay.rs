//! Journal replay scoreboard (shadow-run #12).

use crate::state_store::{JournalLine, StateStore, StateStoreError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write as _;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplayScoreboard {
    pub journal_lines: usize,
    pub reconcile_plans: usize,
    pub failure_classifications: usize,
    pub batch_outcome_decisions: usize,
    pub commands_skipped_dry_run: usize,
    pub run_loop_ticks: usize,
    pub ci_retry_started: usize,
    pub ci_retry_passed: usize,
    pub ci_retry_failed: usize,
    pub failure_attribution: usize,
    pub command_shadow_skipped: usize,
    pub snapshot_saves: usize,
    pub ci_runs_started: usize,
    #[serde(default)]
    pub ci_total_runs: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_estimated_minutes: Option<f64>,
    pub tip_validation_started: usize,
    pub tip_validation_complete: usize,
    pub failure_observed: usize,
    pub decisions_applied: usize,
    pub adapter_land_deferred: usize,
    pub failure_observe_errors: usize,
    #[serde(default)]
    pub prs_rejected: usize,
    #[serde(default)]
    pub last_decision: Option<serde_json::Value>,
    #[serde(default)]
    pub queue_len_at_save: Option<usize>,
}

pub fn scoreboard_from_store(store: &StateStore) -> Result<ReplayScoreboard, StateStoreError> {
    let lines = store.read_journal()?;
    Ok(scoreboard_from_journal(&lines))
}

pub fn scoreboard_from_journal(lines: &[JournalLine]) -> ReplayScoreboard {
    let mut board = ReplayScoreboard {
        journal_lines: lines.len(),
        reconcile_plans: 0,
        failure_classifications: 0,
        batch_outcome_decisions: 0,
        commands_skipped_dry_run: 0,
        run_loop_ticks: 0,
        ci_retry_started: 0,
        ci_retry_passed: 0,
        ci_retry_failed: 0,
        failure_attribution: 0,
        command_shadow_skipped: 0,
        snapshot_saves: 0,
        ci_runs_started: 0,
        ci_total_runs: 0,
        ci_estimated_minutes: None,
        tip_validation_started: 0,
        tip_validation_complete: 0,
        failure_observed: 0,
        decisions_applied: 0,
        adapter_land_deferred: 0,
        failure_observe_errors: 0,
        prs_rejected: 0,
        last_decision: None,
        queue_len_at_save: None,
    };
    let mut run_ids = HashSet::new();
    for line in lines {
        tally_line(&mut board, line);
        if matches!(
            line.kind.as_str(),
            "ci_run_started"
                | "scoped_probe_started"
                | "ci_retry_started"
                | "tip_run_started"
                | "ordered_tip_run_started"
                | "target_health_started"
        ) && line.detail["run"]
            .as_str()
            .filter(|id| !id.is_empty())
            .is_none_or(|id| run_ids.insert(id))
        {
            board.ci_total_runs += 1;
        }
    }
    board
}

fn tally_line(board: &mut ReplayScoreboard, line: &JournalLine) {
    match line.kind.as_str() {
        "reconcile_plan" => board.reconcile_plans += 1,
        "failure_classified" => board.failure_classifications += 1,
        "batch_outcome_decision" => {
            board.batch_outcome_decisions += 1;
            board.last_decision = Some(line.detail.clone());
        }
        "command_skipped_dry_run" => board.commands_skipped_dry_run += 1,
        "run_loop_tick" => board.run_loop_ticks += 1,
        "ci_retry_started" => board.ci_retry_started += 1,
        "ci_retry_passed" => board.ci_retry_passed += 1,
        "ci_retry_failed" => board.ci_retry_failed += 1,
        "failure_attribution" => board.failure_attribution += 1,
        "command_shadow_skipped" => board.command_shadow_skipped += 1,
        "snapshot_saved" => {
            board.snapshot_saves += 1;
            board.queue_len_at_save = line
                .detail
                .get("queue_len")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
        }
        "ci_run_started" => board.ci_runs_started += 1,
        "tip_validation_started" => board.tip_validation_started += 1,
        "tip_validation_complete" => board.tip_validation_complete += 1,
        "failure_observed" => board.failure_observed += 1,
        "decision_applied" => board.decisions_applied += 1,
        "pr_evicted" => board.prs_rejected += 1,
        "adapter_deferred_land_before_tree" => board.adapter_land_deferred += 1,
        "failure_observe_error" => board.failure_observe_errors += 1,
        _ => {}
    }
}

/// Human-readable summary for shadow week comparisons (C15).
pub fn format_scoreboard_markdown(board: &ReplayScoreboard) -> String {
    let mut out = String::new();
    writeln!(out, "## Coalesce shadow scoreboard").unwrap();
    writeln!(out, "| Metric | Count |").unwrap();
    writeln!(out, "|--------|------:|").unwrap();
    writeln!(out, "| Journal lines | {} |", board.journal_lines).unwrap();
    writeln!(
        out,
        "| CI runs including retries and target checks | {} |",
        board.ci_total_runs
    )
    .unwrap();
    if let Some(minutes) = board.ci_estimated_minutes {
        writeln!(out, "| Estimated CI minutes | {minutes:.2} |").unwrap();
    }
    writeln!(out, "| Run loop ticks | {} |", board.run_loop_ticks).unwrap();
    writeln!(out, "| Reconcile plans | {} |", board.reconcile_plans).unwrap();
    writeln!(
        out,
        "| Failure classify / decide | {} / {} |",
        board.failure_classifications, board.batch_outcome_decisions
    )
    .unwrap();
    writeln!(
        out,
        "| CI runs / tip validation | {} / {}→{} |",
        board.ci_runs_started, board.tip_validation_started, board.tip_validation_complete
    )
    .unwrap();
    writeln!(
        out,
        "| CI retries (start/pass/fail) | {} / {} / {} |",
        board.ci_retry_started, board.ci_retry_passed, board.ci_retry_failed
    )
    .unwrap();
    writeln!(
        out,
        "| Dry-run skips / shadow skips | {} / {} |",
        board.commands_skipped_dry_run, board.command_shadow_skipped
    )
    .unwrap();
    writeln!(
        out,
        "| Failure attribution / observed | {} / {} |",
        board.failure_attribution, board.failure_observed
    )
    .unwrap();
    writeln!(
        out,
        "| Decisions applied / PRs rejected / land deferred | {} / {} / {} |",
        board.decisions_applied, board.prs_rejected, board.adapter_land_deferred
    )
    .unwrap();
    if board.failure_observe_errors > 0 {
        writeln!(
            out,
            "| Failure observe errors | {} |",
            board.failure_observe_errors
        )
        .unwrap();
    }
    if let Some(q) = board.queue_len_at_save {
        writeln!(out, "| Queue len at last save | {} |", q).unwrap();
    }
    if let Some(d) = &board.last_decision {
        writeln!(out, "\n**Last batch outcome:** `{d}`").unwrap();
    }
    out
}

/// Delta between two scoreboards (e.g. artifact from Monday vs Friday).
pub fn format_scoreboard_delta(before: &ReplayScoreboard, after: &ReplayScoreboard) -> String {
    fn d(name: &str, a: usize, b: usize, out: &mut String) {
        if a != b {
            let sign = if b >= a { "+" } else { "" };
            let _ = writeln!(out, "- {name}: {a} → {b} ({sign}{})", b as i64 - a as i64);
        }
    }
    let mut out = String::from("## Scoreboard delta\n\n");
    d(
        "run_loop_ticks",
        before.run_loop_ticks,
        after.run_loop_ticks,
        &mut out,
    );
    d(
        "batch_outcome_decisions",
        before.batch_outcome_decisions,
        after.batch_outcome_decisions,
        &mut out,
    );
    d(
        "ci_runs_started",
        before.ci_runs_started,
        after.ci_runs_started,
        &mut out,
    );
    d(
        "ci_total_runs",
        before.ci_total_runs,
        after.ci_total_runs,
        &mut out,
    );
    d(
        "failure_attribution",
        before.failure_attribution,
        after.failure_attribution,
        &mut out,
    );
    d(
        "decisions_applied",
        before.decisions_applied,
        after.decisions_applied,
        &mut out,
    );
    if out.lines().count() <= 2 {
        out.push_str("No material counter changes.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_store::JournalLine;

    #[test]
    fn total_ci_counts_retries_and_deduplicates_shared_target_runs() {
        let lines = [
            ("ci_run_started", "batch"),
            ("ci_retry_started", "retry"),
            ("tip_validation_started", "intent"),
            ("tip_run_started", "target"),
            ("target_health_started", "target"),
            ("tip_run_joined", "target"),
            ("target_health_started", "next-target"),
        ]
        .map(|(kind, run)| JournalLine {
            kind: kind.into(),
            detail: serde_json::json!({"run": run}),
        });
        assert_eq!(scoreboard_from_journal(&lines).ci_total_runs, 4);
    }

    #[test]
    fn markdown_includes_retry_and_tip_counts() {
        let lines = vec![
            JournalLine {
                kind: "ci_retry_started".into(),
                detail: serde_json::json!({}),
            },
            JournalLine {
                kind: "tip_validation_complete".into(),
                detail: serde_json::json!({}),
            },
        ];
        let board = scoreboard_from_journal(&lines);
        let md = format_scoreboard_markdown(&board);
        assert!(md.contains("CI retries"));
        assert!(md.contains("tip validation"));
    }
}
