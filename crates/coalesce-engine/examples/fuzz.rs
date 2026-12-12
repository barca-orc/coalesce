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
fn run(seed: u64, nbad_pct: usize, verbose: bool) -> Vec<String> {
    let mut rng = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    let n = 2 + rng.below(5) as u64;
    let cfg = EngineConfig {
        max_batch_size: 1 + rng.below(3),
        max_parallel_batches: 1 + rng.below(3),
        ..EngineConfig::default()
    };
    let hdr = format!(
        "seed={seed} n={n} size={} par={}",
        cfg.max_batch_size, cfg.max_parallel_batches
    );
    let mut e = Engine::new(cfg);
    let bad: BTreeSet<u64> = (1..=n).filter(|_| rng.below(100) < nbad_pct).collect();
    let mut todo: Vec<Todo> = (1..=n).map(Todo::Enq).collect();
    let mut tree: BTreeMap<u32, BTreeSet<u64>> = BTreeMap::new();
    let mut started: BTreeSet<u32> = BTreeSet::new();
    let mut ci_run: BTreeSet<u32> = BTreeSet::new();
    let mut landed_batches: BTreeSet<u32> = BTreeSet::new();
    let mut merged: BTreeSet<u64> = BTreeSet::new(); // host truth: on the branch
    let mut land_cmd: BTreeSet<u64> = BTreeSet::new();
    let mut v: Vec<String> = vec![];
    let mut log: Vec<String> = vec![];
    let mut steps = 0;
    let mut flushes = 0;
    loop {
        if todo.is_empty() {
            let open = e.snapshot().queue.iter().any(|q| {
                !matches!(
                    q.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                )
            });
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
        // enqueue order is kept: only the first Enq is eligible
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
            Err(x) => log.push(format!("{t:?} -> ERR {x:?}")),
            Ok(r) => {
                log.push(format!("{t:?} -> {:?}", r.commands));
                for c in r.commands {
                    match c {
                        EngineCommand::StartBatch {
                            batch,
                            pull_requests,
                            base_revision: _,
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
    if !v.is_empty() && verbose {
        println!("--- {hdr} bad={bad:?}");
        for l in &log {
            println!("  {l}");
        }
        for x in &v {
            println!("  !! {x}");
        }
    }
    v
}
fn main() {
    for pct in [0usize, 25] {
        let mut kinds: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut failing = 0;
        for seed in 1..=3000u64 {
            let v = run(seed, pct, false);
            if !v.is_empty() {
                failing += 1;
            }
            for x in v {
                let k: String = x
                    .chars()
                    .map(|c| if c.is_ascii_digit() { '#' } else { c })
                    .collect();
                let k = k
                    .split(" (")
                    .next()
                    .unwrap()
                    .split(" {")
                    .next()
                    .unwrap()
                    .to_string();
                let ent = kinds.entry(k).or_insert((0, seed));
                ent.0 += 1;
            }
        }
        println!("== bad%={pct}: {failing}/3000 seeds violate");
        for (k, (c, s)) in &kinds {
            println!("   {c:5}  {k}   (first seed {s})");
        }
    }
    if let Some(s) = std::env::args().nth(1) {
        let s: u64 = s.parse().unwrap();
        let p: usize = std::env::args().nth(2).unwrap().parse().unwrap();
        run(s, p, true);
    }
}
