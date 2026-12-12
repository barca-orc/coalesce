//! Fixture replay: seed 383 @ 25% bad — parallel formation must not double-land a PR.

use coalesce_engine::fuzz_harness::{run_core_replay, run_fuzz, FuzzReplayStep};
use coalesce_engine::EngineConfig;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fuzz")
}

fn parse_replay_fixture(path: &PathBuf) -> (EngineConfig, u64, BTreeSet<u64>, Vec<FuzzReplayStep>) {
    let raw = fs::read_to_string(path).expect("read fixture");
    let doc: toml::Table = raw.parse().expect("parse toml");
    let cfg_table = doc.get("config").expect("config").as_table().unwrap();
    let n = cfg_table.get("n").and_then(|v| v.as_integer()).expect("n") as u64;
    let cfg = EngineConfig {
        max_batch_size: cfg_table
            .get("max_batch_size")
            .and_then(|v| v.as_integer())
            .expect("max_batch_size") as usize,
        max_parallel_batches: cfg_table
            .get("max_parallel_batches")
            .and_then(|v| v.as_integer())
            .expect("max_parallel_batches") as usize,
        ..EngineConfig::default()
    };
    let bad: BTreeSet<u64> = cfg_table
        .get("bad_prs")
        .and_then(|v| v.as_array())
        .expect("bad_prs")
        .iter()
        .map(|v| v.as_integer().expect("bad pr") as u64)
        .collect();
    let steps: Vec<FuzzReplayStep> =
        doc.get("adapter_step")
            .and_then(|v| v.as_array())
            .expect("adapter_step")
            .iter()
            .map(|row| {
                let t = row.as_table().expect("row");
                match t.get("action").and_then(|v| v.as_str()).expect("action") {
                    "enq" => FuzzReplayStep::Enq(
                        t.get("pr").and_then(|v| v.as_integer()).expect("pr") as u64,
                    ),
                    "rev" => FuzzReplayStep::Rev(
                        t.get("batch").and_then(|v| v.as_integer()).expect("batch") as u32,
                    ),
                    "ci" => FuzzReplayStep::Ci(
                        t.get("batch").and_then(|v| v.as_integer()).expect("batch") as u32,
                    ),
                    "merged" => FuzzReplayStep::Merged(
                        t.get("pr").and_then(|v| v.as_integer()).expect("pr") as u64,
                    ),
                    "flush" => FuzzReplayStep::Flush,
                    other => panic!("unknown action {other}"),
                }
            })
            .collect();
    (cfg, n, bad, steps)
}

#[test]
fn fuzz_fixture_seed_383_adapter_order_no_double_land() {
    let path = fixture_root().join("seed_383_double_land.toml");
    let (cfg, n, bad, steps) = parse_replay_fixture(&path);
    let v = run_core_replay(cfg, n, bad, &steps);
    assert!(v.is_empty(), "seed 383 fixture: {:?}", v);
}

#[test]
fn fuzz_seed_383_rng_schedule_no_double_land() {
    let v = run_fuzz(383, 25);
    assert!(
        !v.iter().any(|x| x.contains("landed twice")),
        "seed 383: {:?}",
        v
    );
}
