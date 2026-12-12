//! In-process merge-queue simulator for property tests (enqueue → effects → CI → land).
//! Models adapter rule A14: at most one `LandTestedRevision` in flight until all
//! `MergeSucceeded` events for that land are applied; branch truth updates only on merge.

use crate::{
    BatchId, BatchStatus, CiFailureKind, Engine, EngineCommand, EngineConfig, EngineEvent,
    EngineSnapshot, PullRequestId, QueueItemStatus, Revision,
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
        if n == 0 {
            return 0;
        }
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, pct: usize) -> bool {
        self.below(100) < pct
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FuzzProfile {
    Core,
    Extended,
}

#[derive(Clone, Debug)]
enum Todo {
    Enq(u64),
    Rev(u32),
    Ci(u32),
    Merged(u64),
    Flush,
    Dequeue(u64),
    Reorder { pr: u64, before: u64 },
    TargetAdv,
    ForcePush,
    TargetHealth(bool),
    CiAvail(bool),
    LandFreeze(bool),
    Resume,
    Timeout(u32),
    Tip(u32),
}

#[derive(Clone, Debug)]
struct FuzzParams {
    n: u64,
    cfg: EngineConfig,
    bad: BTreeSet<u64>,
    enqueue_opts: BTreeMap<u64, (u32, Vec<PullRequestId>)>,
    profile: FuzzProfile,
}

fn land_in_flight(land_pending: &BTreeSet<u64>) -> bool {
    !land_pending.is_empty()
}

/// While merge acks are pending (A14), adapters may still flush formation/land for other batches.
fn todo_allowed_during_land(t: &Todo) -> bool {
    matches!(
        t,
        Todo::Merged(_)
            | Todo::Rev(_)
            | Todo::Ci(_)
            | Todo::Tip(_)
            | Todo::Flush
            | Todo::Resume
            | Todo::LandFreeze(false)
            | Todo::CiAvail(true)
            | Todo::TargetHealth(false)
    )
}

fn has_pending_enqueue(todo: &[Todo], snap: &crate::EngineSnapshot) -> bool {
    todo.iter().any(|t| {
        let Todo::Enq(p) = t else {
            return false;
        };
        !snap.queue.iter().any(|q| q.pr.0 == *p)
    })
}

fn todo_drain_priority(t: &Todo) -> u8 {
    match t {
        Todo::Merged(_) => 0,
        Todo::Resume
        | Todo::LandFreeze(false)
        | Todo::TargetHealth(false)
        | Todo::CiAvail(true) => 1,
        Todo::Ci(_) | Todo::Tip(_) => 2,
        Todo::Rev(_) => 3,
        Todo::Flush => 4,
        Todo::CiAvail(false) | Todo::LandFreeze(true) | Todo::TargetHealth(true) => 20,
        Todo::Timeout(_) => 21,
        Todo::Dequeue(_) | Todo::Reorder { .. } => 15,
        Todo::ForcePush | Todo::TargetAdv => 18,
        _ => 15,
    }
}

/// Control-plane todos interleaved in `FuzzProfile::Extended` (shadow-run backlog #3).
fn build_extra_todos(rng: &mut Rng, n: u64) -> Vec<Todo> {
    let mut extra = Vec::new();
    let count = 4 + rng.below(6);
    for _ in 0..count {
        match rng.below(10) {
            0 => {
                extra.push(Todo::TargetHealth(true));
                extra.push(Todo::TargetHealth(false));
            }
            1 => {
                if rng.chance(30) {
                    extra.push(Todo::ForcePush);
                } else {
                    extra.push(Todo::TargetAdv);
                }
            }
            2 => {
                extra.push(Todo::CiAvail(false));
                extra.push(Todo::CiAvail(true));
            }
            3 => {
                extra.push(Todo::LandFreeze(true));
                extra.push(Todo::LandFreeze(false));
            }
            4 => extra.push(Todo::Resume),
            5 => extra.push(Todo::Flush),
            6 if n > 0 => extra.push(Todo::Dequeue(1 + rng.below(n as usize) as u64)),
            7 if n >= 2 => {
                let pr = 2 + rng.below((n.saturating_sub(1)) as usize) as u64;
                let before = 1 + rng.below((pr - 1) as usize) as u64;
                extra.push(Todo::Reorder { pr, before });
            }
            8 => extra.push(Todo::Timeout(rng.below(20) as u32)),
            _ => extra.push(Todo::Flush),
        }
    }
    extra
}

fn params_from_seed(seed: u64, nbad_pct: usize, profile: FuzzProfile) -> (FuzzParams, Rng) {
    let mut rng = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    let n = 2 + rng.below(5) as u64;
    let mut cfg = EngineConfig::default();
    cfg.solo_unknown_tip_validation = false;
    cfg.max_batch_size = 1 + rng.below(3);
    cfg.max_parallel_batches = 1 + rng.below(3);
    if profile == FuzzProfile::Extended && rng.chance(40) {
        cfg.pending_failure_depth = 1;
    }
    if profile == FuzzProfile::Extended && rng.chance(30) {
        cfg.max_ci_attempts = 2;
    }
    let bad: BTreeSet<u64> = (1..=n).filter(|_| rng.below(100) < nbad_pct).collect();
    let enqueue_opts: BTreeMap<u64, (u32, Vec<PullRequestId>)> = (1..=n)
        .map(|pr| {
            let priority = if profile == FuzzProfile::Extended && rng.chance(25) {
                1
            } else {
                0
            };
            let depends_on = if profile == FuzzProfile::Extended && pr > 1 && rng.chance(20) {
                vec![PullRequestId(pr - 1)]
            } else {
                vec![]
            };
            (pr, (priority, depends_on))
        })
        .collect();
    let params = FuzzParams {
        n,
        cfg,
        bad,
        enqueue_opts,
        profile,
    };
    (params, rng)
}

fn enqueue_event(pr: u64, priority: u32, depends_on: Vec<PullRequestId>) -> EngineEvent {
    EngineEvent::Enqueue {
        pr: PullRequestId(pr),
        priority,
        integration_deferred: false,
        prerequisites_met: true,
        depends_on,
        lane: String::new(),
        arm_generation: 0,
        max_batch_size_override: None,
    }
}

fn todo_to_event(
    t: &Todo,
    tree: &BTreeMap<u32, BTreeSet<u64>>,
    bad: &BTreeSet<u64>,
    enqueue_opts: &BTreeMap<u64, (u32, Vec<PullRequestId>)>,
) -> EngineEvent {
    match t {
        Todo::Enq(p) => {
            let (priority, depends_on) = enqueue_opts.get(p).cloned().unwrap_or((0, vec![]));
            enqueue_event(*p, priority, depends_on)
        }
        Todo::Rev(b) => EngineEvent::BatchRevisionReady {
            batch: BatchId(*b),
            revision: Revision(format!("r{b}")),
        },
        Todo::Ci(b) => {
            if tree
                .get(b)
                .into_iter()
                .any(|t| t.iter().any(|p| bad.contains(p)))
            {
                EngineEvent::BatchCiFailed {
                    batch: BatchId(*b),
                    reason: "red".into(),
                    kind: CiFailureKind::Unknown,
                    culprit_belief: None,
                    failure_evidence: None,
                }
            } else {
                EngineEvent::BatchCiPassed { batch: BatchId(*b) }
            }
        }
        Todo::Timeout(b) => EngineEvent::BatchCiTimedOut {
            batch: BatchId(*b),
            reason: "timeout".into(),
        },
        Todo::Merged(p) => EngineEvent::MergeSucceeded {
            pr: PullRequestId(*p),
        },
        Todo::Flush => EngineEvent::FormationDeadlineElapsed {
            force_partial: true,
        },
        Todo::Dequeue(p) => EngineEvent::Dequeue {
            pr: PullRequestId(*p),
            reason: "fuzz".into(),
        },
        Todo::Reorder { pr, before } => EngineEvent::ReorderQueue {
            pr: PullRequestId(*pr),
            before: PullRequestId(*before),
        },
        Todo::TargetAdv => EngineEvent::TargetBranchAdvanced {
            revision: Revision("new-tip".into()),
            force: false,
        },
        Todo::ForcePush => EngineEvent::TargetBranchAdvanced {
            revision: Revision("force-tip".into()),
            force: true,
        },
        Todo::TargetHealth(red) => EngineEvent::TargetBranchHealth { red: *red },
        Todo::CiAvail(available) => EngineEvent::SetCiAvailable {
            available: *available,
        },
        Todo::LandFreeze(frozen) => EngineEvent::SetLandFreeze {
            frozen: *frozen,
            merge_priority_gte: None,
            land_without_retest: false,
        },
        Todo::Resume => EngineEvent::ResumeQueue,
        Todo::Tip(b) => EngineEvent::TipValidationComplete {
            batch: BatchId(*b),
            batch_failed: Vec::new(),
            tip_failed: Vec::new(),
        },
    }
}

struct FuzzRun {
    params: FuzzParams,
    rng: Rng,
    engine: Engine,
    todo: Vec<Todo>,
    tree: BTreeMap<u32, BTreeSet<u64>>,
    started: BTreeSet<u32>,
    ci_run: BTreeSet<u32>,
    ci_finished: BTreeSet<u32>,
    landed_batches: BTreeSet<u32>,
    merged: BTreeSet<u64>,
    land_cmd: BTreeSet<u64>,
    land_pending: BTreeSet<u64>,
    violations: Vec<String>,
    steps: usize,
    flushes: usize,
    max_steps: usize,
    max_flushes: usize,
    event_log: Vec<EngineEvent>,
    /// Force-push / red-base style events that can evict non-bad PRs in extended runs.
    innocents_may_evict: bool,
    /// PRs removed via `Dequeue` in extended runs (eviction is expected).
    dequeued_prs: BTreeSet<u64>,
    /// Progress guard when the todo list has work but nothing is eligible.
    pump_no_elig_spins: usize,
    stop: FuzzStopReason,
    no_elig_hint: Option<String>,
}

/// Why a fuzz run stopped before the queue reached a terminal state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FuzzStopReason {
    RandomPhaseDone,
    PumpStepCap,
    EngineStepCap,
    NoEligibleSpinCap,
    DrainIdle,
}

#[derive(Clone, Debug)]
pub struct FuzzFinishMeta {
    pub stop: FuzzStopReason,
    pub steps: usize,
    pub todo_remaining: usize,
    pub non_terminal_pr_status: Vec<(u64, String)>,
    pub no_elig_hint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FuzzPerfectDrainMeta {
    pub steps: usize,
    pub all_terminal: bool,
    pub non_terminal_pr_status: Vec<(u64, String)>,
}

impl FuzzRun {
    fn new(seed: u64, nbad_pct: usize, profile: FuzzProfile) -> Self {
        let (params, mut rng) = params_from_seed(seed, nbad_pct, profile);
        let mut todo: Vec<Todo> = (1..=params.n).map(Todo::Enq).collect();
        if profile == FuzzProfile::Extended {
            todo.extend(build_extra_todos(&mut rng, params.n));
        }
        let (max_steps, max_flushes) = if profile == FuzzProfile::Extended {
            (6_000, 50)
        } else {
            (4_000, 20)
        };
        Self {
            engine: Engine::new(params.cfg.clone()),
            params,
            rng,
            todo,
            tree: BTreeMap::new(),
            started: BTreeSet::new(),
            ci_run: BTreeSet::new(),
            ci_finished: BTreeSet::new(),
            landed_batches: BTreeSet::new(),
            merged: BTreeSet::new(),
            land_cmd: BTreeSet::new(),
            land_pending: BTreeSet::new(),
            violations: Vec::new(),
            steps: 0,
            flushes: 0,
            max_steps,
            max_flushes,
            event_log: Vec::new(),
            innocents_may_evict: false,
            dequeued_prs: BTreeSet::new(),
            pump_no_elig_spins: 0,
            stop: FuzzStopReason::RandomPhaseDone,
            no_elig_hint: None,
        }
    }

    fn non_terminal_prs(&self) -> Vec<(u64, String)> {
        self.engine
            .snapshot()
            .queue
            .iter()
            .filter(|q| {
                !matches!(
                    q.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                )
            })
            .map(|q| (q.pr.0, format!("{:?}", q.status)))
            .collect()
    }

    fn finish_meta(&self) -> FuzzFinishMeta {
        FuzzFinishMeta {
            stop: self.stop,
            steps: self.steps,
            todo_remaining: self.todo.len(),
            non_terminal_pr_status: self.non_terminal_prs(),
            no_elig_hint: self.no_elig_hint.clone(),
        }
    }

    /// Orphan timeouts / impossible adapter work must not spin `pump` forever.
    fn drop_stale_todos(&mut self) {
        let snap = self.engine.snapshot();
        self.todo.retain(|t| match t {
            Todo::Enq(p) => !snap.queue.iter().any(|q| q.pr.0 == *p),
            Todo::Timeout(b) => self.ci_run.contains(b) && !self.ci_finished.contains(b),
            Todo::Rev(b) => self
                .engine
                .snapshot()
                .batches
                .iter()
                .any(|row| row.id.0 == *b),
            Todo::Ci(b) | Todo::Tip(b) => self.ci_run.contains(b) && !self.ci_finished.contains(b),
            _ => true,
        });
    }

    fn record_no_elig_hint(&mut self) {
        let snap = self.engine.snapshot();
        let enroll_gate = has_pending_enqueue(&self.todo, snap);
        let land = land_in_flight(&self.land_pending);
        let kinds: Vec<&str> = self
            .todo
            .iter()
            .map(|t| match t {
                Todo::Enq(_) => "Enq",
                Todo::Rev(_) => "Rev",
                Todo::Ci(_) => "Ci",
                Todo::Tip(_) => "Tip",
                Todo::Merged(_) => "Merged",
                Todo::Flush => "Flush",
                Todo::Dequeue(_) => "Dequeue",
                Todo::Reorder { .. } => "Reorder",
                Todo::TargetAdv => "TargetAdv",
                Todo::ForcePush => "ForcePush",
                Todo::TargetHealth(_) => "TargetHealth",
                Todo::CiAvail(_) => "CiAvail",
                Todo::LandFreeze(_) => "LandFreeze",
                Todo::Resume => "Resume",
                Todo::Timeout(_) => "Timeout",
            })
            .collect();
        self.no_elig_hint = Some(format!(
            "enroll_gate={enroll_gate} land={land} todo={kinds:?}"
        ));
    }

    fn finalize_violations(mut self) -> Vec<String> {
        let snap = self.engine.snapshot();
        for q in &snap.queue {
            match q.status {
                QueueItemStatus::Merged => {
                    if !self.merged.contains(&q.pr.0) {
                        self.violations
                            .push(format!("PR {} Merged but never landed", q.pr.0));
                    }
                }
                QueueItemStatus::Evicted { ref reason } => {
                    if reason.starts_with("depends on evicted") {
                        continue;
                    }
                    if !self.params.bad.contains(&q.pr.0)
                        && !(self.params.profile == FuzzProfile::Extended
                            && (self.innocents_may_evict || self.dequeued_prs.contains(&q.pr.0)))
                    {
                        self.violations.push(format!("good PR {} evicted", q.pr.0));
                    }
                    if self.merged.contains(&q.pr.0) {
                        self.violations
                            .push(format!("PR {} landed AND evicted", q.pr.0));
                    }
                }
                _ => self.violations.push(format!(
                    "PR {} stuck in {:?} (halted={})",
                    q.pr.0, q.status, snap.queue_halted
                )),
            }
        }
        if !self.land_pending.is_empty() {
            self.violations
                .push(format!("land still pending {:?}", self.land_pending));
        }
        if self.params.profile == FuzzProfile::Extended
            && self.stop != FuzzStopReason::RandomPhaseDone
            && !self.non_terminal_prs().is_empty()
        {
            self.violations.push(format!(
                "harness stopped before quiescence: {:?}",
                self.stop
            ));
        }
        self.violations
    }

    fn pump(&mut self) -> bool {
        if self.todo.is_empty() {
            let open = self.engine.snapshot().queue.iter().any(|q| {
                !matches!(
                    q.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                )
            });
            if open && self.flushes < self.max_flushes && !land_in_flight(&self.land_pending) {
                self.flushes += 1;
                self.todo.push(Todo::Flush);
            } else {
                return false;
            }
        }
        if self.steps > self.max_steps {
            self.stop = FuzzStopReason::EngineStepCap;
            return false;
        }
        self.steps += 1;
        let first_enq = self.todo.iter().position(|t| matches!(t, Todo::Enq(_)));
        let first_merge = self.todo.iter().position(|t| matches!(t, Todo::Merged(_)));
        let snap = self.engine.snapshot();
        let enroll_gate = has_pending_enqueue(&self.todo, snap);
        let elig: Vec<usize> = (0..self.todo.len())
            .filter(|i| {
                let t = &self.todo[*i];
                if enroll_gate && !matches!(t, Todo::Enq(_)) {
                    return false;
                }
                if land_in_flight(&self.land_pending) && !todo_allowed_during_land(t) {
                    return false;
                }
                match t {
                    Todo::Enq(_) => Some(*i) == first_enq,
                    Todo::Merged(_) => Some(*i) == first_merge,
                    Todo::Timeout(b) => self.ci_run.contains(b),
                    _ => true,
                }
            })
            .collect();
        if elig.is_empty() {
            self.pump_no_elig_spins += 1;
            const MAX_NO_ELIG_SPINS: usize = 256;
            if self.pump_no_elig_spins > MAX_NO_ELIG_SPINS {
                self.record_no_elig_hint();
                self.stop = FuzzStopReason::NoEligibleSpinCap;
                return false;
            }
            if land_in_flight(&self.land_pending) {
                let pending: Vec<u64> = self.land_pending.iter().copied().collect();
                for p in pending {
                    self.push_todo_unique(Todo::Merged(p));
                }
                return !self.todo.is_empty();
            }
            if self.params.profile == FuzzProfile::Extended {
                self.drop_stale_todos();
                self.schedule_adapter_drain();
                return !self.todo.is_empty();
            }
            self.drop_stale_todos();
            return false;
        }
        self.pump_no_elig_spins = 0;
        let t = self.todo.remove(elig[self.rng.below(elig.len())]);
        self.apply_todo(t)
    }

    fn pump_deterministic(&mut self) -> bool {
        if self.todo.is_empty() {
            return false;
        }
        if self.steps > self.max_steps + 2_000 {
            return false;
        }
        self.steps += 1;
        self.drop_stale_todos();
        let snap = self.engine.snapshot();
        let enroll_gate = has_pending_enqueue(&self.todo, snap);
        let first_merge = self.todo.iter().position(|t| matches!(t, Todo::Merged(_)));
        let elig: Vec<usize> = (0..self.todo.len())
            .filter(|i| {
                let t = &self.todo[*i];
                if enroll_gate && !matches!(t, Todo::Enq(_)) {
                    return false;
                }
                if land_in_flight(&self.land_pending) && !todo_allowed_during_land(t) {
                    return false;
                }
                match t {
                    Todo::Merged(_) => Some(*i) == first_merge,
                    Todo::Timeout(b) => self.ci_run.contains(b),
                    _ => true,
                }
            })
            .collect();
        if elig.is_empty() {
            self.schedule_adapter_drain();
            return !self.todo.is_empty();
        }
        let idx = *elig
            .iter()
            .min_by_key(|i| (todo_drain_priority(&self.todo[**i]), **i))
            .unwrap();
        let t = self.todo.remove(idx);
        self.apply_todo(t)
    }

    fn queue_has_pending_failure(&self) -> bool {
        self.engine
            .snapshot()
            .queue
            .iter()
            .any(|q| matches!(q.status, QueueItemStatus::PendingFailure { .. }))
    }

    fn schedule_adapter_drain(&mut self) {
        let snap = self.engine.snapshot().clone();
        if self.params.profile == FuzzProfile::Extended {
            for (child_idx, q) in snap.queue.iter().enumerate() {
                if !matches!(
                    q.status,
                    QueueItemStatus::WaitingForDependencies
                        | QueueItemStatus::WaitingForPrerequisites
                ) {
                    continue;
                }
                for dep in &q.depends_on {
                    let Some(dep_idx) = snap.queue.iter().position(|x| x.pr == *dep) else {
                        continue;
                    };
                    let dep_item = &snap.queue[dep_idx];
                    if matches!(
                        dep_item.status,
                        QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                    ) {
                        continue;
                    }
                    if dep_idx > child_idx {
                        self.push_todo_front(Todo::Reorder {
                            pr: dep.0,
                            before: q.pr.0,
                        });
                    }
                }
            }
            for q in &snap.queue {
                if !matches!(q.status, QueueItemStatus::Pending) {
                    continue;
                }
                for dep in &q.depends_on {
                    let Some(dep_idx) = snap.queue.iter().position(|x| x.pr == *dep) else {
                        continue;
                    };
                    let child_idx = snap.queue.iter().position(|x| x.pr == q.pr).unwrap();
                    if dep_idx > child_idx {
                        self.push_todo_front(Todo::Reorder {
                            pr: dep.0,
                            before: q.pr.0,
                        });
                    }
                }
            }
        }
        if self.queue_has_pending_failure() {
            if snap.queue_halted {
                self.push_todo_front(Todo::Resume);
            }
            if snap.land_frozen {
                self.push_todo_front(Todo::LandFreeze(false));
            }
            if !snap.ci_available {
                self.push_todo_front(Todo::CiAvail(true));
            }
            self.push_todo_front(Todo::Flush);
        }
        if snap.queue_halted {
            self.push_todo_unique(Todo::Resume);
        }
        if snap.land_frozen {
            self.push_todo_unique(Todo::LandFreeze(false));
        }
        if snap.target_branch_red {
            self.push_todo_unique(Todo::TargetHealth(false));
        }
        if !snap.ci_available {
            self.push_todo_unique(Todo::CiAvail(true));
        }
        let land_wait: Vec<u64> = self.land_pending.iter().copied().collect();
        for p in land_wait {
            self.push_todo_unique(Todo::Merged(p));
        }
        for batch in &snap.batches {
            let id = batch.id.0;
            match &batch.status {
                BatchStatus::Forming => {
                    self.push_todo_unique(Todo::Flush);
                    if self.started.contains(&id) {
                        self.push_todo_unique(Todo::Rev(id));
                    }
                }
                BatchStatus::Testing { .. } => {
                    if self.ci_run.contains(&id) && !self.ci_finished.contains(&id) {
                        self.push_todo_unique(Todo::Ci(id));
                    } else if self.started.contains(&id) && !self.ci_run.contains(&id) {
                        self.push_todo_unique(Todo::Rev(id));
                    }
                }
                BatchStatus::Passed { .. } => {
                    if !batch.land_dispatched {
                        let waiting_land = batch.pull_requests.iter().any(|pr| {
                            snap.queue.iter().any(|q| {
                                q.pr == *pr
                                    && matches!(
                                        q.status,
                                        QueueItemStatus::ReadyToLand { batch: bid }
                                            if bid == batch.id
                                    )
                            })
                        });
                        if waiting_land {
                            if snap.land_frozen {
                                self.push_todo_unique(Todo::LandFreeze(false));
                            } else if !snap.ci_available {
                                self.push_todo_unique(Todo::CiAvail(true));
                            } else if snap.queue_halted {
                                self.push_todo_unique(Todo::Resume);
                            } else {
                                self.push_todo_unique(Todo::Flush);
                            }
                        }
                    } else if batch.land_dispatched {
                        for pr in &batch.pull_requests {
                            let Some(item) = snap.queue.iter().find(|q| q.pr == *pr) else {
                                continue;
                            };
                            if matches!(
                                item.status,
                                QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                            ) {
                                continue;
                            }
                            if self.land_pending.contains(&pr.0)
                                || matches!(item.status, QueueItemStatus::ReadyToLand { .. })
                            {
                                self.push_todo_unique(Todo::Merged(pr.0));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for q in &snap.queue {
            if let QueueItemStatus::ReadyToLand { batch } = &q.status {
                let dispatched = snap
                    .batches
                    .iter()
                    .find(|b| b.id == *batch)
                    .is_some_and(|b| b.land_dispatched);
                if dispatched {
                    if !self
                        .todo
                        .iter()
                        .any(|t| matches!(t, Todo::Merged(p) if *p == q.pr.0))
                    {
                        self.push_todo_unique(Todo::Merged(q.pr.0));
                    }
                } else if snap.land_frozen {
                    self.push_todo_unique(Todo::LandFreeze(false));
                } else if !snap.ci_available {
                    self.push_todo_unique(Todo::CiAvail(true));
                } else if snap.queue_halted {
                    self.push_todo_unique(Todo::Resume);
                } else {
                    self.push_todo_unique(Todo::Flush);
                }
            }
        }
        let open = snap.queue.iter().any(|q| {
            matches!(
                q.status,
                QueueItemStatus::Pending
                    | QueueItemStatus::ReadyToMerge
                    | QueueItemStatus::InBatch { .. }
                    | QueueItemStatus::ReadyToLand { .. }
                    | QueueItemStatus::PendingFailure { .. }
            )
        });
        if snap.bisect.session.is_some() {
            self.push_todo_unique(Todo::Flush);
        }
        let ready_to_land = snap
            .queue
            .iter()
            .any(|q| matches!(q.status, QueueItemStatus::ReadyToLand { .. }));
        if open
            && self.flushes < self.max_flushes
            && (!land_in_flight(&self.land_pending)
                || ready_to_land
                || self.queue_has_pending_failure())
        {
            self.push_todo_unique(Todo::Flush);
        }
    }

    fn apply_todo(&mut self, t: Todo) -> bool {
        if matches!(
            t,
            Todo::ForcePush | Todo::TargetHealth(true) | Todo::TargetAdv | Todo::Timeout(_)
        ) {
            self.innocents_may_evict = true;
        }
        if let Todo::Dequeue(p) = &t {
            if !self.params.bad.contains(p) {
                self.dequeued_prs.insert(*p);
            }
        }
        if let Todo::Merged(p) = &t {
            if !self.land_pending.contains(p) && self.merged.contains(p) {
                return true;
            }
        }
        let ev = todo_to_event(&t, &self.tree, &self.params.bad, &self.params.enqueue_opts);
        self.event_log.push(ev.clone());
        let evicted: BTreeSet<u64> = self
            .engine
            .snapshot()
            .queue
            .iter()
            .filter(|q| matches!(q.status, QueueItemStatus::Evicted { .. }))
            .map(|q| q.pr.0)
            .collect();
        match self.engine.step(ev) {
            Err(_) => {}
            Ok(r) => {
                if let Todo::Rev(b) = &t {
                    self.refresh_tree_for_batch(*b);
                }
                if let Todo::Ci(b) = &t {
                    self.ci_finished.insert(*b);
                }
                if let Todo::Merged(p) = &t {
                    self.land_pending.remove(p);
                    let _ = self.merged.insert(*p);
                }
                let commands = r.commands;
                let (lands, rest): (Vec<_>, Vec<_>) = commands
                    .into_iter()
                    .partition(|c| matches!(c, EngineCommand::LandTestedRevision { .. }));
                for c in lands {
                    self.handle_command(c, &evicted);
                }
                for c in rest {
                    self.handle_command(c, &evicted);
                }
            }
        }
        true
    }

    fn push_todo_unique(&mut self, t: Todo) {
        let dup = self.todo.iter().any(|x| match (&t, x) {
            (Todo::Ci(a), Todo::Ci(b)) => a == b,
            (Todo::Rev(a), Todo::Rev(b)) => a == b,
            (Todo::Merged(a), Todo::Merged(b)) => a == b,
            (Todo::Flush, Todo::Flush) => true,
            _ => false,
        });
        if !dup {
            self.todo.push(t);
        }
    }

    fn push_todo_front(&mut self, t: Todo) {
        let dup = self.todo.iter().any(|x| match (&t, x) {
            (Todo::Ci(a), Todo::Ci(b)) => a == b,
            (Todo::Rev(a), Todo::Rev(b)) => a == b,
            (Todo::Merged(a), Todo::Merged(b)) => a == b,
            (Todo::Flush, Todo::Flush) => true,
            _ => false,
        });
        if !dup {
            self.todo.insert(0, t);
        }
    }

    fn refresh_tree_for_batch(&mut self, batch: u32) {
        let snap = self.engine.snapshot();
        let Some(batch_row) = snap.batches.iter().find(|b| b.id.0 == batch) else {
            return;
        };
        let s: BTreeSet<u64> = batch_row.pull_requests.iter().map(|p| p.0).collect();
        self.tree.insert(batch, s);
    }

    fn handle_command(&mut self, c: EngineCommand, evicted: &BTreeSet<u64>) {
        match c {
            EngineCommand::StartBatch {
                batch,
                pull_requests,
                base_revision: _,
            } => {
                if !self.started.insert(batch.0) {
                    self.violations.push(format!("dup StartBatch {}", batch.0));
                }
                let s: BTreeSet<u64> = pull_requests.iter().map(|p| p.0).collect();
                self.tree.insert(batch.0, s);
                self.todo.push(Todo::Rev(batch.0));
            }
            EngineCommand::RunTipChecks { batch, .. } => {
                self.push_todo_unique(Todo::Tip(batch.0));
            }
            EngineCommand::RunCi { batch, .. } => {
                let first_ci = self.ci_run.insert(batch.0);
                if !first_ci {
                    if self.ci_finished.contains(&batch.0) {
                        self.violations.push(format!("dup RunCi {}", batch.0));
                    }
                }
                self.push_todo_unique(Todo::Ci(batch.0));
                if self.params.profile == FuzzProfile::Extended && first_ci && self.rng.chance(15) {
                    self.push_todo_unique(Todo::Timeout(batch.0));
                }
            }
            EngineCommand::LandTestedRevision {
                batch,
                pull_requests,
                ..
            } => {
                if !self.landed_batches.insert(batch.0) {
                    self.violations.push(format!("dup Land {}", batch.0));
                }
                let tested = self.tree.get(&batch.0).cloned().unwrap_or_default();
                let landing: BTreeSet<u64> = pull_requests.iter().map(|p| p.0).collect();
                if tested != landing {
                    self.violations.push(format!(
                        "land batch {} tested {:?} != landing {:?}",
                        batch.0, tested, landing
                    ));
                }
                for p in &tested {
                    if evicted.contains(p) && !self.merged.contains(p) {
                        self.violations.push(format!(
                            "land batch {} tree contains evicted PR {p}",
                            batch.0
                        ));
                    }
                    if self.params.bad.contains(p) {
                        self.violations.push(format!("landed bad PR {p}"));
                    }
                }
                for p in &pull_requests {
                    if !self.land_cmd.insert(p.0) {
                        self.violations.push(format!("PR {} landed twice", p.0));
                    }
                    if self.land_pending.contains(&p.0) {
                        continue;
                    }
                    self.land_pending.insert(p.0);
                    self.todo.push(Todo::Merged(p.0));
                }
            }
            _ => {}
        }
    }

    fn drain_to_quiescent(&mut self, max_rounds: usize) -> bool {
        self.drop_stale_todos();
        self.schedule_adapter_drain();
        self.flushes = 0;
        self.max_flushes = self.max_flushes.max(40);
        let mut idle = 0usize;
        let mut made_progress = false;
        for _ in 0..max_rounds {
            self.schedule_adapter_drain();
            if self.pump_deterministic() {
                made_progress = true;
                idle = 0;
                continue;
            }
            if self.todo.is_empty() {
                idle += 1;
                if idle >= 3 {
                    if !self.non_terminal_prs().is_empty() {
                        self.stop = FuzzStopReason::DrainIdle;
                    }
                    return made_progress;
                }
                self.schedule_adapter_drain();
            } else {
                idle = 0;
            }
        }
        if !self.non_terminal_prs().is_empty() {
            self.stop = FuzzStopReason::DrainIdle;
        }
        made_progress
    }

    fn finish_run_with_limits(&mut self, pump_extra: usize, drain_rounds: usize) {
        let pump_cap = self.max_steps.saturating_add(pump_extra);
        while self.pump() {
            if self.steps >= pump_cap {
                self.stop = FuzzStopReason::PumpStepCap;
                break;
            }
        }
        if self.stop == FuzzStopReason::RandomPhaseDone {
            self.drain_to_quiescent(drain_rounds);
        }
    }

    fn finish_run(&mut self) {
        let (pump_extra, drain) = if self.params.profile == FuzzProfile::Extended {
            let extra_drain = if self.queue_has_pending_failure() {
                400
            } else {
                0
            };
            (1_000, 800 + extra_drain)
        } else {
            (1_000, 2_000)
        };
        self.finish_run_with_limits(pump_extra, drain);
    }

    fn run_random_phase_only(&mut self, pump_extra: usize) {
        let pump_cap = self.max_steps.saturating_add(pump_extra);
        while self.pump() {
            if self.steps >= pump_cap {
                self.stop = FuzzStopReason::PumpStepCap;
                break;
            }
        }
    }

    fn perfect_drain_from_here(&mut self, max_steps: usize) -> FuzzPerfectDrainMeta {
        let start = self.steps;
        let mut idle = 0usize;
        while self.steps.saturating_sub(start) < max_steps {
            let before = serde_json::to_string(self.engine.snapshot()).ok();
            self.schedule_adapter_drain();
            if self.pump_deterministic() {
                idle = 0;
                continue;
            }
            if self.todo.is_empty() && self.non_terminal_prs().is_empty() {
                break;
            }
            let after = serde_json::to_string(self.engine.snapshot()).ok();
            if self.todo.is_empty() && before == after {
                idle += 1;
                if idle >= 2 {
                    break;
                }
            } else {
                idle = 0;
            }
        }
        let left = self.non_terminal_prs();
        FuzzPerfectDrainMeta {
            steps: self.steps.saturating_sub(start),
            all_terminal: left.is_empty(),
            non_terminal_pr_status: left,
        }
    }

    fn run_to_end(mut self) -> Vec<String> {
        self.finish_run();
        self.finalize_violations()
    }

    fn into_snapshot(mut self) -> EngineSnapshot {
        self.finish_run();
        self.engine.snapshot().clone()
    }
}

/// Deterministic adapter-event order (independent of fuzz RNG); used for seed-383-style regressions.
#[derive(Clone, Debug)]
pub enum FuzzReplayStep {
    Enq(u64),
    Rev(u32),
    Ci(u32),
    Merged(u64),
    Flush,
}

impl From<FuzzReplayStep> for Todo {
    fn from(s: FuzzReplayStep) -> Self {
        match s {
            FuzzReplayStep::Enq(p) => Todo::Enq(p),
            FuzzReplayStep::Rev(b) => Todo::Rev(b),
            FuzzReplayStep::Ci(b) => Todo::Ci(b),
            FuzzReplayStep::Merged(p) => Todo::Merged(p),
            FuzzReplayStep::Flush => Todo::Flush,
        }
    }
}

impl FuzzRun {
    fn from_replay(cfg: EngineConfig, n: u64, bad: BTreeSet<u64>, todo: Vec<Todo>) -> Self {
        Self {
            engine: Engine::new(cfg.clone()),
            params: FuzzParams {
                n,
                cfg,
                bad,
                enqueue_opts: BTreeMap::new(),
                profile: FuzzProfile::Core,
            },
            rng: Rng(0),
            todo,
            tree: BTreeMap::new(),
            started: BTreeSet::new(),
            ci_run: BTreeSet::new(),
            ci_finished: BTreeSet::new(),
            landed_batches: BTreeSet::new(),
            merged: BTreeSet::new(),
            land_cmd: BTreeSet::new(),
            land_pending: BTreeSet::new(),
            violations: Vec::new(),
            steps: 0,
            flushes: 0,
            max_steps: 4_000,
            max_flushes: 20,
            event_log: Vec::new(),
            innocents_may_evict: false,
            dequeued_prs: BTreeSet::new(),
            pump_no_elig_spins: 0,
            stop: FuzzStopReason::RandomPhaseDone,
            no_elig_hint: None,
        }
    }
}

pub fn run_core_replay(
    cfg: EngineConfig,
    n: u64,
    bad: BTreeSet<u64>,
    steps: &[FuzzReplayStep],
) -> Vec<String> {
    let todo: Vec<Todo> = steps.iter().cloned().map(Todo::from).collect();
    FuzzRun::from_replay(cfg, n, bad, todo).run_to_end()
}

pub fn run_fuzz_profile(seed: u64, nbad_pct: usize, profile: FuzzProfile) -> Vec<String> {
    FuzzRun::new(seed, nbad_pct, profile).run_to_end()
}

pub fn run_fuzz(seed: u64, nbad_pct: usize) -> Vec<String> {
    run_fuzz_profile(seed, nbad_pct, FuzzProfile::Core)
}

/// Final engine snapshot after a core fuzz run (debugging stalled lands).
pub fn fuzz_core_final_snapshot(seed: u64, nbad_pct: usize) -> EngineSnapshot {
    FuzzRun::new(seed, nbad_pct, FuzzProfile::Core).into_snapshot()
}

pub fn fuzz_extended_final_snapshot(seed: u64, nbad_pct: usize) -> EngineSnapshot {
    FuzzRun::new(seed, nbad_pct, FuzzProfile::Extended).into_snapshot()
}

/// How an extended run ended (harness limits vs drain), without scoring violations.
pub fn fuzz_extended_finish_meta(
    seed: u64,
    nbad_pct: usize,
    pump_extra: usize,
    drain_rounds: usize,
) -> FuzzFinishMeta {
    let mut run = FuzzRun::new(seed, nbad_pct, FuzzProfile::Extended);
    run.finish_run_with_limits(pump_extra, drain_rounds);
    run.finish_meta()
}

/// After the random event order, drive only deterministic adapter reactions.
pub fn fuzz_extended_perfect_drain_steps(
    seed: u64,
    nbad_pct: usize,
    drain_cap: usize,
) -> FuzzPerfectDrainMeta {
    let mut run = FuzzRun::new(seed, nbad_pct, FuzzProfile::Extended);
    run.run_random_phase_only(1_000);
    run.perfect_drain_from_here(drain_cap)
}

pub fn run_fuzz_extended(seed: u64, nbad_pct: usize) -> Vec<String> {
    run_fuzz_profile(seed, nbad_pct, FuzzProfile::Extended)
}

/// Engine events applied in an extended fuzz run (for coverage / replay tests).
pub fn fuzz_extended_event_log(seed: u64, nbad_pct: usize) -> Vec<EngineEvent> {
    let mut run = FuzzRun::new(seed, nbad_pct, FuzzProfile::Extended);
    run.finish_run();
    run.event_log
}

/// Extended profile event log + config for durability replay tests.
pub fn fuzz_extended_event_log_with_config(
    seed: u64,
    nbad_pct: usize,
) -> (EngineConfig, Vec<EngineEvent>) {
    let mut run = FuzzRun::new(seed, nbad_pct, FuzzProfile::Extended);
    run.finish_run();
    (run.params.cfg.clone(), run.event_log)
}

/// Recorded events for durability replay tests.
pub fn fuzz_event_log(seed: u64, nbad_pct: usize) -> (EngineConfig, Vec<EngineEvent>) {
    let mut run = FuzzRun::new(seed, nbad_pct, FuzzProfile::Core);
    while run.pump() {}
    let cfg = run.params.cfg.clone();
    let log = run.event_log;
    (cfg, log)
}

pub fn replay_engine_equivalent(
    cfg: &EngineConfig,
    events: &[EngineEvent],
    checkpoint: usize,
) -> bool {
    let mut continuous = Engine::new(cfg.clone());
    for e in events {
        let _ = continuous.step(e.clone());
    }
    let mut replay = Engine::new(cfg.clone());
    for e in events.iter().take(checkpoint) {
        let _ = replay.step(e.clone());
    }
    let snap = replay.snapshot().clone();
    let json = serde_json::to_string(&snap).expect("serialize");
    let restored: crate::EngineSnapshot = serde_json::from_str(&json).expect("deserialize");
    replay = Engine::from_snapshot(restored);
    for e in events.iter().skip(checkpoint) {
        let _ = replay.step(e.clone());
    }
    serde_json::to_string(continuous.snapshot()).ok()
        == serde_json::to_string(replay.snapshot()).ok()
}
