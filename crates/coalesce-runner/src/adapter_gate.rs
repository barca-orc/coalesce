//! A14 land-before-tree enforcement at the runner effects boundary.

use crate::state_store::{JournalLine, StateStore, StateStoreError};
use coalesce_engine::{
    adapter_may_execute, AdapterContractViolation, Engine, EngineCommand, EngineSnapshot,
};

pub fn defer_speculative_tree_if_needed(
    store: &StateStore,
    engine: &Engine,
    cmd: &EngineCommand,
) -> Result<bool, StateStoreError> {
    if !cmd.starts_speculative_tree() {
        return Ok(false);
    }
    if adapter_may_execute(cmd, engine.snapshot()).is_ok() {
        return Ok(false);
    }
    store.append_journal(&JournalLine {
        kind: "adapter_deferred_land_before_tree".into(),
        detail: serde_json::json!({
            "cmd": format!("{:?}", cmd),
            "land_merge_pending": engine.snapshot().land_merge_pending,
        }),
    })?;
    Ok(true)
}

#[must_use]
pub fn try_release_deferred(
    deferred: &mut Option<EngineCommand>,
    engine: &Engine,
) -> Option<EngineCommand> {
    let cmd = deferred.take()?;
    match adapter_may_execute(&cmd, engine.snapshot()) {
        Ok(()) => Some(cmd),
        Err(AdapterContractViolation::LandBeforeTree) => {
            *deferred = Some(cmd);
            None
        }
    }
}

pub fn land_blocks_speculative_tree(snap: &EngineSnapshot) -> bool {
    snap.land_blocks_speculative_tree()
}
