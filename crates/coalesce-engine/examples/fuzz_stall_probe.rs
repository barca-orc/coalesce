//! Diagnose extended-fuzz stalls: harness spin vs engine non-progress.
//!
//! `cargo run -p coalesce-engine --release --example fuzz_stall_probe -- 745 0`

use coalesce_engine::fuzz_harness::{
    fuzz_extended_finish_meta, fuzz_extended_perfect_drain_steps, FuzzStopReason,
};

fn main() {
    let seed: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(745);
    let pct: usize = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    for (label, pump_extra, drain) in [
        ("ci_caps", 1_000usize, 400usize),
        ("high_cap", 50_000, 5_000),
    ] {
        let meta = fuzz_extended_finish_meta(seed, pct, pump_extra, drain);
        eprintln!("--- {label} seed={seed} bad%={pct} ---");
        eprintln!("  stop: {:?}", meta.stop);
        eprintln!("  steps: {} todo_left: {}", meta.steps, meta.todo_remaining);
        eprintln!(
            "  non_terminal: {}",
            meta.non_terminal_pr_status.len()
        );
        if !meta.non_terminal_pr_status.is_empty() {
            eprintln!("    {:?}", meta.non_terminal_pr_status);
        }
        if meta.stop == FuzzStopReason::NoEligibleSpinCap {
            eprintln!("  no_elig_sample: {:?}", meta.no_elig_hint);
        }
    }

    let drained = fuzz_extended_perfect_drain_steps(seed, pct, 2_000);
    eprintln!(
        "--- perfect_drain seed={seed} bad%={pct}: {} engine steps, all_terminal={} ---",
        drained.steps, drained.all_terminal
    );
    if !drained.all_terminal {
        eprintln!("  remaining: {:?}", drained.non_terminal_pr_status);
    }
}