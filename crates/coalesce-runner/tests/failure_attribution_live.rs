//! Live attribution path: import graph + log digest → non-uniform belief.

use coalesce_blame::{materialize_batch_tree, BatchBlameCase};
use coalesce_connectors::{MemoryConnector, ObservedCiFailure};
use coalesce_engine::{Batch, BatchId, BatchStatus, EngineSnapshot, Revision};
use coalesce_parser::ChangedFiles;
use coalesce_runner::failure_attribution::attribution_bundle_for_batch;
use std::path::PathBuf;

#[tokio::test]
async fn attribution_skews_belief_from_fixture_tree() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/batch-blame-cases/cases/01-signature-change");
    if !fixture.is_dir() {
        return;
    }
    let case_json = std::fs::read_to_string(fixture.join("case.json")).expect("case.json");
    let case: BatchBlameCase = serde_json::from_str(&case_json).expect("parse case");
    let tmp = tempfile::tempdir().expect("tmp");
    materialize_batch_tree(&fixture, &case, tmp.path()).expect("materialize");

    let mut mem = MemoryConnector::new();
    for pr in &case.prs {
        mem = mem.with_changed_files(
            coalesce_engine::PullRequestId(pr.number),
            ChangedFiles {
                paths: pr.changed_files.clone(),
            },
        );
    }

    let mut snap = EngineSnapshot::default();
    snap.batches.push(Batch {
        id: BatchId(0),
        pull_requests: case
            .arming_order
            .iter()
            .map(|n| coalesce_engine::PullRequestId(*n))
            .collect(),
        status: BatchStatus::Testing {
            revision: Revision("t".into()),
        },
        speculative_base: vec![],
        formation_closed: false,
        is_bisect_probe: false,
        start_dispatched: false,
        land_dispatched: false,
        tested_base_revision: None,
    });

    let observed = ObservedCiFailure {
        batch_failed: case.observed.batch_failed.clone(),
        ..ObservedCiFailure::default()
    };
    let log =
        "FAILED tests/test_close_once.py::test_close - TypeError\nshop/orders.py:4: in close\n";

    let bundle = attribution_bundle_for_batch(
        &mem,
        &snap,
        BatchId(0),
        &observed,
        &case.observed.develop_failed,
        log,
        tmp.path(),
    )
    .await
    .expect("attribution")
    .expect("multi-pr batch");

    assert!(
        bundle
            .belief
            .scores
            .iter()
            .any(|s| (*s - 1.0 / 3.0).abs() > 0.05),
        "expected non-uniform posterior, got {:?}",
        bundle.belief.scores
    );
}
