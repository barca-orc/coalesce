//! Journal replay scoreboard (shadow-run #12).

use crate::state_store::{JournalLine, StateStore, StateStoreError};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct ReplayScoreboard {
    pub journal_lines: usize,
    pub reconcile_plans: usize,
    pub failure_classifications: usize,
    pub batch_outcome_decisions: usize,
    pub commands_skipped_dry_run: usize,
    pub run_loop_ticks: usize,
    pub ci_retry_started: usize,
    pub failure_attribution: usize,
    pub command_shadow_skipped: usize,
    pub snapshot_saves: usize,
    #[serde(default)]
    pub last_decision: Option<serde_json::Value>,
    #[serde(default)]
    pub queue_len_at_save: Option<usize>,
}

pub fn scoreboard_from_store(store: &StateStore) -> Result<ReplayScoreboard, StateStoreError> {
    let lines = store.read_journal()?;
    let mut board = ReplayScoreboard {
        journal_lines: lines.len(),
        reconcile_plans: 0,
        failure_classifications: 0,
        batch_outcome_decisions: 0,
        commands_skipped_dry_run: 0,
        run_loop_ticks: 0,
        ci_retry_started: 0,
        failure_attribution: 0,
        command_shadow_skipped: 0,
        snapshot_saves: 0,
        last_decision: None,
        queue_len_at_save: None,
    };
    for line in &lines {
        tally_line(&mut board, line);
    }
    Ok(board)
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
        _ => {}
    }
}
