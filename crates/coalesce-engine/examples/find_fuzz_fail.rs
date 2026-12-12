use coalesce_engine::fuzz_harness::{
    fuzz_core_final_snapshot, fuzz_extended_final_snapshot, run_fuzz, run_fuzz_extended,
};

fn main() {
    let extended = std::env::args().nth(1).as_deref() == Some("extended");
    let from: u64 = std::env::args()
        .nth(if extended { 2 } else { 1 })
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let to: u64 = std::env::args()
        .nth(if extended { 3 } else { 2 })
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let run = |seed: u64, pct: usize| {
        if extended {
            run_fuzz_extended(seed, pct)
        } else {
            run_fuzz(seed, pct)
        }
    };
    let mut failing = 0usize;
    let total = ((to - from + 1) as usize) * 2;
    for seed in from..=to {
        for pct in [0usize, 25] {
            let v = run(seed, pct);
            if !v.is_empty() {
                failing += 1;
                eprintln!("seed {seed} bad%={pct}: {v:?}");
                let snap = if extended {
                    fuzz_extended_final_snapshot(seed, pct)
                } else {
                    fuzz_core_final_snapshot(seed, pct)
                };
                for q in &snap.queue {
                    eprintln!("  pr {} {:?}", q.pr.0, q.status);
                }
                eprintln!(
                    "  land_merge_pending: {:?}",
                    snap.land_merge_pending
                        .iter()
                        .map(|p| p.0)
                        .collect::<Vec<_>>()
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
    if extended {
        let pass = (total - failing) as f64 / total as f64 * 100.0;
        eprintln!("extended: {pass:.1}% pass ({failing}/{total} fail)");
    }
}
