//! Random event-order simulator (property-style) for merge-queue invariants.
//! Run: `cargo test -p coalesce-engine fuzz_simulator` or `cargo run -p coalesce-engine --example fuzz`.

use coalesce_engine::fuzz_harness::{
    fuzz_event_log, fuzz_extended_event_log, fuzz_extended_event_log_with_config,
    fuzz_extended_finish_meta, replay_engine_equivalent, run_fuzz, run_fuzz_extended,
    FuzzStopReason,
};
use coalesce_engine::EngineEvent;
use std::collections::BTreeSet;

fn critical_violations(v: Vec<String>) -> Vec<String> {
    v
}

#[test]
fn fuzz_no_duplicate_pr_land_across_batches() {
    for seed in 1..=500u64 {
        for pct in [0usize, 25] {
            let v = critical_violations(run_fuzz(seed, pct));
            assert!(
                !v.iter().any(|x| x.contains("landed twice")),
                "seed {seed} bad%={pct}: {:?}",
                v.iter().take(5).collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn fuzz_regression_seeds_clean() {
    for seed in [3u64, 10, 11, 30, 118, 383, 485, 745, 2088] {
        for pct in [0usize, 25] {
            let crit = critical_violations(run_fuzz(seed, pct));
            assert!(
                crit.is_empty(),
                "seed {seed} bad%={pct}: {:?}",
                crit.iter().take(5).collect::<Vec<_>>(),
            );
        }
    }
}

#[test]
fn fuzz_smoke_sample() {
    let mut failures: Vec<(u64, usize, Vec<String>)> = Vec::new();
    for seed in 1..=200u64 {
        for pct in [0usize, 25] {
            let crit = critical_violations(run_fuzz(seed, pct));
            if !crit.is_empty() {
                failures.push((seed, pct, crit));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} critical fuzz runs in seeds 1..200; first: {:?}",
        failures.len(),
        failures
            .iter()
            .take(3)
            .map(|(s, p, v)| (s, p, v.iter().take(2).collect::<Vec<_>>()))
            .collect::<Vec<_>>()
    );
}

/// Core profile: zero failures on seeds 1..3000 at bad% 0 and 25 (shadow-run backlog #2).
#[test]
fn fuzz_hardening_gate_3000() {
    let total = 3000usize * 2;
    let mut failing = 0usize;
    let mut first: Option<(u64, usize, Vec<String>)> = None;
    for seed in 1..=3000u64 {
        for pct in [0usize, 25] {
            let crit = critical_violations(run_fuzz(seed, pct));
            if !crit.is_empty() {
                failing += 1;
                first.get_or_insert((seed, pct, crit));
            }
        }
    }
    assert!(
        failing == 0,
        "fuzz hardening {}/{} fail; first: {:?}",
        failing,
        total,
        first
            .as_ref()
            .map(|(s, p, v)| (s, p, v.iter().take(4).collect::<Vec<_>>()))
    );
}

/// Extended profile must exercise control-plane events (backlog #3).
#[test]
fn fuzz_extended_control_plane_event_coverage() {
    let mut seen = BTreeSet::new();
    for seed in 1..=120u64 {
        for pct in [0usize, 25] {
            for ev in fuzz_extended_event_log(seed, pct) {
                let tag = match ev {
                    EngineEvent::BatchCiTimedOut { .. } => "timeout",
                    EngineEvent::TargetBranchAdvanced { force, .. } => {
                        if force {
                            "target_force_push"
                        } else {
                            "target_advance"
                        }
                    }
                    EngineEvent::SetLandFreeze { frozen: true, .. } => "land_freeze",
                    EngineEvent::Dequeue { .. } => "dequeue",
                    EngineEvent::ReorderQueue { .. } => "reorder",
                    EngineEvent::TargetBranchHealth { red: true } => "red_base",
                    EngineEvent::SetCiAvailable { available: false } => "ci_unavailable",
                    _ => continue,
                };
                seen.insert(tag);
            }
        }
    }
    for need in [
        "timeout",
        "target_advance",
        "land_freeze",
        "dequeue",
        "reorder",
        "red_base",
        "ci_unavailable",
    ] {
        assert!(
            seen.contains(need),
            "extended fuzz never emitted {need}; saw {:?}",
            seen
        );
    }
}

/// Extended profile: control-plane events interleaved (gate rises toward 85% as bugs are fixed).
#[test]
fn fuzz_extended_event_gate_1000() {
    const MIN_PASS_RATE: f64 = 0.90;
    let total = 1000usize * 2;
    let mut failing = 0usize;
    for seed in 1..=1000u64 {
        for pct in [0usize, 25] {
            if !critical_violations(run_fuzz_extended(seed, pct)).is_empty() {
                failing += 1;
            }
        }
    }
    let pass_rate = (total - failing) as f64 / total as f64;
    assert!(
        pass_rate >= MIN_PASS_RATE,
        "extended fuzz {:.1}% pass ({}/{} fail); need ≥{:.0}%",
        pass_rate * 100.0,
        failing,
        total,
        MIN_PASS_RATE * 100.0
    );
}

/// Seed 745: extended hang was harness spin on a stale `Timeout` todo (queue already terminal).
#[test]
fn fuzz_extended_seed_745_does_not_spin_on_stale_timeout() {
    let meta = fuzz_extended_finish_meta(745, 0, 1_000, 400);
    assert_ne!(
        meta.stop,
        FuzzStopReason::NoEligibleSpinCap,
        "hint: {:?}",
        meta.no_elig_hint
    );
    assert!(
        meta.non_terminal_pr_status.is_empty(),
        "{:?}",
        meta.non_terminal_pr_status
    );
}

#[test]
fn fuzz_extended_seed_10_lands_after_unfreeze_drain() {
    for pct in [0usize, 25] {
        let crit = critical_violations(run_fuzz_extended(10, pct));
        assert!(
            crit.is_empty(),
            "extended seed 10 bad%={pct}: {:?}",
            crit.iter().take(5).collect::<Vec<_>>(),
        );
    }
}

#[test]
fn fuzz_extended_regression_seeds_clean() {
    for seed in [485u64, 745, 915] {
        for pct in [0usize, 25] {
            let crit = critical_violations(run_fuzz_extended(seed, pct));
            assert!(
                crit.is_empty(),
                "extended seed {seed} bad%={pct}: {:?}",
                crit.iter().take(5).collect::<Vec<_>>(),
            );
        }
    }
}

#[test]
fn fuzz_extended_checkpoint_replay_sample() {
    for seed in [10u64, 485, 745] {
        for pct in [0usize, 25] {
            let (cfg, events) = fuzz_extended_event_log_with_config(seed, pct);
            if events.len() < 2 {
                continue;
            }
            let mid = events.len() / 2;
            assert!(
                replay_engine_equivalent(&cfg, &events, mid),
                "extended replay diverged seed={seed} pct={pct} at {mid}/{}",
                events.len()
            );
        }
    }
}

/// Snapshot checkpoint + event tail replay yields the same engine state as a continuous run.
#[test]
fn fuzz_checkpoint_replay_matches_continuous() {
    for seed in [7u64, 42, 118, 485, 900] {
        for pct in [0usize, 25] {
            let (cfg, events) = fuzz_event_log(seed, pct);
            if events.is_empty() {
                continue;
            }
            for checkpoint in [1, events.len() / 2, events.len().saturating_sub(1)] {
                assert!(
                    replay_engine_equivalent(&cfg, &events, checkpoint),
                    "replay diverged seed={seed} pct={pct} at step {checkpoint}/{}",
                    events.len()
                );
            }
        }
    }
}
