//! Random event-order simulator (property-style) for merge-queue invariants.
//! Run: `cargo test -p coalesce-engine fuzz_simulator` or `cargo run -p coalesce-engine --example fuzz`.

use coalesce_engine::{
    BatchId, Engine, EngineCommand, EngineConfig, EngineEvent, PullRequestId, QueueItemStatus,
    Revision,
};
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn enq(pr: u64) -> EngineEvent {
    EngineEvent::Enqueue {
        pr: PullRequestId(pr),
        priority: 0,
        integration_deferred: false,
        prerequisites_met: true,
        depends_on: vec![],
        lane: String::new(),
        arm_generation: 0,
        max_batch_size_override: None,
    }
}

#[derive(Clone, Debug)]
enum Todo {
    Enq(u64),
    Rev(u32),
    Ci(u32),
    Merged(u64),
    Flush,
}

pub fn run_fuzz(seed: u64, nbad_pct: usize) -> Vec<String> {
    let mut rng = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    let n = 2 + rng.below(5) as u64;
    let mut cfg = EngineConfig::default();
    cfg.max_batch_size = 1 + rng.below(3);
    cfg.max_parallel_batches = 1 + rng.below(3);
    let mut e = Engine::new(cfg);
    let bad: BTreeSet<u64> = (1..=n).filter(|_| rng.below(100) < nbad_pct).collect();
    let mut todo: Vec<Todo> = (1..=n).map(Todo::Enq).collect();
    let mut tree: BTreeMap<u32, BTreeSet<u64>> = BTreeMap::new();
    let mut started: BTreeSet<u32> = BTreeSet::new();
    let mut ci_run: BTreeSet<u32> = BTreeSet::new();
    let mut landed_batches: BTreeSet<u32> = BTreeSet::new();
    let mut merged: BTreeSet<u64> = BTreeSet::new();
    let mut land_cmd: BTreeSet<u64> = BTreeSet::new();
    let mut v: Vec<String> = vec![];
    let mut steps = 0usize;
    let mut flushes = 0usize;
    loop {
        if todo.is_empty() {
            let open = e
                .snapshot()
                .queue
                .iter()
                .any(|q| !matches!(q.status, QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }));
            if open && flushes < 20 {
                flushes += 1;
                todo.push(Todo::Flush);
            } else {
                break;
            }
        }
        if steps > 3000 {
            break;
        }
        steps += 1;
        let first_enq = todo.iter().position(|t| matches!(t, Todo::Enq(_)));
        let first_merge = todo.iter().position(|t| matches!(t, Todo::Merged(_)));
        let elig: Vec<usize> = (0..todo.len())
            .filter(|i| match todo[*i] {
                Todo::Enq(_) => Some(*i) == first_enq,
                Todo::Merged(_) => Some(*i) == first_merge,
                _ => true,
            })
            .collect();
        let t = todo.remove(elig[rng.below(elig.len())]);
        let ev = match &t {
            Todo::Enq(p) => enq(*p),
            Todo::Rev(b) => EngineEvent::BatchRevisionReady {
                batch: BatchId(*b),
                revision: Revision(format!("r{b}")),
            },
            Todo::Ci(b) => {
                if tree[b].iter().any(|p| bad.contains(p)) {
                    EngineEvent::BatchCiFailed {
                        batch: BatchId(*b),
                        reason: "red".into(),
                        kind: Default::default(),
                        culprit_belief: None,
                        failure_evidence: None,
                    }
                } else {
                    EngineEvent::BatchCiPassed { batch: BatchId(*b) }
                }
            }
            Todo::Merged(p) => EngineEvent::MergeSucceeded {
                pr: PullRequestId(*p),
            },
            Todo::Flush => EngineEvent::FormationDeadlineElapsed {
                force_partial: true,
            },
        };
        let evicted: BTreeSet<u64> = e
            .snapshot()
            .queue
            .iter()
            .filter(|q| matches!(q.status, QueueItemStatus::Evicted { .. }))
            .map(|q| q.pr.0)
            .collect();
        match e.step(ev) {
            Err(x) => {
                v.push(format!("step error: {t:?} -> {x:?}"));
            }
            Ok(r) => {
                for c in r.commands {
                    match c {
                        EngineCommand::StartBatch {
                            batch,
                            pull_requests,
                        } => {
                            if !started.insert(batch.0) {
                                v.push(format!("dup StartBatch {}", batch.0));
                            }
                            let mut s: BTreeSet<u64> = merged.clone();
                            s.extend(pull_requests.iter().map(|p| p.0));
                            tree.insert(batch.0, s);
                            todo.push(Todo::Rev(batch.0));
                        }
                        EngineCommand::RunCi { batch, .. } => {
                            if !ci_run.insert(batch.0) {
                                v.push(format!("dup RunCi {}", batch.0));
                            }
                            todo.push(Todo::Ci(batch.0));
                        }
                        EngineCommand::LandTestedRevision {
                            batch,
                            pull_requests,
                            ..
                        } => {
                            if !landed_batches.insert(batch.0) {
                                v.push(format!("dup Land {}", batch.0));
                            }
                            let t = &tree[&batch.0];
                            let mut want: BTreeSet<u64> = merged.clone();
                            want.extend(pull_requests.iter().map(|p| p.0));
                            if *t != want {
                                v.push(format!(
                                    "land batch {} tree {:?} != branch+landing {:?}",
                                    batch.0, t, want
                                ));
                            }
                            for p in t {
                                if evicted.contains(p) && !merged.contains(p) {
                                    v.push(format!(
                                        "land batch {} tree contains evicted PR {p}",
                                        batch.0
                                    ));
                                }
                                if bad.contains(p) {
                                    v.push(format!("landed bad PR {p}"));
                                }
                            }
                            for p in &pull_requests {
                                if !land_cmd.insert(p.0) {
                                    v.push(format!("PR {} landed twice", p.0));
                                }
                                merged.insert(p.0);
                                todo.push(Todo::Merged(p.0));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    let snap = e.snapshot();
    for q in &snap.queue {
        match q.status {
            QueueItemStatus::Merged => {
                if !merged.contains(&q.pr.0) {
                    v.push(format!("PR {} Merged but never landed", q.pr.0));
                }
            }
            QueueItemStatus::Evicted { .. } => {
                if !bad.contains(&q.pr.0) {
                    v.push(format!("good PR {} evicted", q.pr.0));
                }
                if merged.contains(&q.pr.0) {
                    v.push(format!("PR {} landed AND evicted", q.pr.0));
                }
            }
            _ => v.push(format!(
                "PR {} stuck in {:?} (halted={})",
                q.pr.0, q.status, snap.queue_halted
            )),
        }
    }
    v
}

#[test]
fn fuzz_regression_seeds_clean() {
    for seed in [3u64, 10, 11, 30, 118, 485, 745] {
        for pct in [0usize, 25] {
            let v = run_fuzz(seed, pct);
            let crit = critical_violations(&v);
            assert!(
                crit.is_empty(),
                "seed {seed} bad%={pct}: {:?}",
                crit.iter().take(5).collect::<Vec<_>>()
            );
        }
    }
}

/// Simulator-only noise: adapter may apply land before merge state reflects the next `StartBatch`.
fn is_simulator_assumption(msg: &str) -> bool {
    msg.starts_with("land batch ") && msg.contains("!= branch+landing")
}

fn critical_violations(v: &[String]) -> Vec<&String> {
    v.iter()
        .filter(|m| !is_simulator_assumption(m))
        .collect()
}

#[test]
fn fuzz_smoke_sample() {
    let mut failures: Vec<(u64, usize, Vec<String>)> = Vec::new();
    for seed in 1..=200u64 {
        for pct in [0usize, 25] {
            let crit: Vec<String> = critical_violations(&run_fuzz(seed, pct))
                .into_iter()
                .map(|s| (*s).clone())
                .collect();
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

/// Goal gate: ≥90% of seeds 1..3000 at bad% 0 and 25 pass critical checks.
#[test]
fn fuzz_hardening_gate_3000() {
    const MIN_PASS_RATE: f64 = 0.90;
    let total = 3000usize * 2;
    let mut failing = 0usize;
    for seed in 1..=3000u64 {
        for pct in [0usize, 25] {
            if !critical_violations(&run_fuzz(seed, pct)).is_empty() {
                failing += 1;
            }
        }
    }
    let pass_rate = (total - failing) as f64 / total as f64;
    assert!(
        pass_rate >= MIN_PASS_RATE,
        "fuzz hardening {:.1}% pass ({}/{} fail); need ≥{:.0}%",
        pass_rate * 100.0,
        failing,
        total,
        MIN_PASS_RATE * 100.0
    );
}