//! List extended fuzz violations for a seed range.
//!
//! `cargo run -p coalesce-engine --release --example find_fuzz_fail -- extended 1 100`

use coalesce_engine::fuzz_harness::run_fuzz_extended;
use std::collections::BTreeMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let profile = args.get(1).map(String::as_str).unwrap_or("extended");
    let start: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let end: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(50);
    if profile != "extended" {
        eprintln!("only extended profile is supported");
        std::process::exit(1);
    }
    let mut failing = 0usize;
    let mut buckets: BTreeMap<String, usize> = BTreeMap::new();
    for seed in start..=end {
        for pct in [0usize, 25] {
            let v = run_fuzz_extended(seed, pct);
            if v.is_empty() {
                continue;
            }
            failing += 1;
            let key = v
                .first()
                .cloned()
                .unwrap_or_default()
                .chars()
                .take(96)
                .collect();
            *buckets.entry(key).or_default() += 1;
            println!(
                "seed {seed} bad%={pct}: {}",
                v.first().unwrap_or(&String::new())
            );
        }
    }
    let total = ((end - start + 1) * 2) as usize;
    eprintln!(
        "fail {}/{} pass {:.2}%",
        failing,
        total,
        (total - failing) as f64 / total as f64 * 100.0
    );
    for (k, c) in buckets.iter().rev() {
        eprintln!("{c:4} {k}");
    }
}
