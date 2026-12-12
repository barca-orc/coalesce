use coalesce_engine::fuzz_harness::{fuzz_extended_final_snapshot, run_fuzz_extended};

fn main() {
    let seed: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    let pct: usize = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let v = run_fuzz_extended(seed, pct);
    eprintln!("violations ({}) {:?}", v.len(), v);
    let snap = fuzz_extended_final_snapshot(seed, pct);
    eprintln!(
        "halted={} land_frozen={} red={} ci_avail={} land_pending={:?}",
        snap.queue_halted,
        snap.land_frozen,
        snap.target_branch_red,
        snap.ci_available,
        snap.land_merge_pending,
    );
    for b in &snap.batches {
        eprintln!(
            "  batch {:?} {:?} land_dispatched={} prs={:?}",
            b.id,
            b.status,
            b.land_dispatched,
            b.pull_requests.iter().map(|p| p.0).collect::<Vec<_>>()
        );
    }
    for q in &snap.queue {
        eprintln!("  pr {} {:?}", q.pr.0, q.status);
    }
}
