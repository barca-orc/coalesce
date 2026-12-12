use coalesce_engine::fuzz_harness::run_fuzz;

fn main() {
    let from: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let to: u64 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    for seed in from..=to {
        for pct in [0usize, 25] {
            let v = run_fuzz(seed, pct);
            if !v.is_empty() {
                eprintln!("seed {seed} bad%={pct}: {v:?}");
                let snap = coalesce_engine::fuzz_harness::fuzz_core_final_snapshot(seed, pct);
                for q in &snap.queue {
                    eprintln!("  pr {} {:?}", q.pr.0, q.status);
                }
                eprintln!(
                    "  land_merge_pending: {:?}",
                    snap.land_merge_pending.iter().map(|p| p.0).collect::<Vec<_>>()
                );
                eprintln!(
                    "  bisect session: {:?} segs={:?} foreign={:?}",
                    snap.bisect.session.as_ref().map(|s| &s.original_prs),
                    snap.bisect_segments,
                    snap.foreign_bisect_segments
                );
                for b in &snap.batches {
                    if b.is_bisect_probe
                        && matches!(
                            b.status,
                            coalesce_engine::BatchStatus::Forming
                                | coalesce_engine::BatchStatus::Testing { .. }
                        )
                    {
                        eprintln!("  active probe batch {} {:?}", b.id.0, b.status);
                    }
                }
            }
        }
    }
}