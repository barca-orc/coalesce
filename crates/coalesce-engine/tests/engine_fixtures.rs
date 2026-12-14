//! Fixture-driven engine scenarios (`tests/fixtures/engine/*`).

use coalesce_attribution::AttributionConfig;
use coalesce_engine::{
    BatchFailurePolicy, CiFailureKind, CulpritBelief, CulpritSupport, Engine, EngineConfig,
    EngineEvent, EngineSnapshot, LogOddsEvidence, PullRequestId, QueueItemStatus, Revision,
};
use std::fs;
use std::path::{Path, PathBuf};

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/engine")
}

fn discover_scenarios() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    collect_scenarios(&fixtures_root(), &mut paths);
    paths.sort();
    paths
}

fn collect_scenarios(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|_| panic!("read fixtures dir {}", dir.display()));
    for entry in entries {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_scenarios(&path, out);
        } else if path.file_name().and_then(|n| n.to_str()) == Some("scenario.toml") {
            out.push(path);
        }
    }
}

#[derive(Debug)]
struct Scenario {
    config: EngineConfig,
    steps: Vec<EngineEvent>,
    expect: Expectation,
}

#[derive(Debug)]
struct Expectation {
    pr_status: Vec<(u64, String)>,
    queue_len: Option<usize>,
    integration_deferred: Vec<(u64, bool)>,
    queue_halted: Option<bool>,
}

fn parse_policy(value: &str) -> BatchFailurePolicy {
    match value {
        "standard" => BatchFailurePolicy::Standard,
        "favor_queue_head_on_interaction" => BatchFailurePolicy::FavorQueueHeadOnInteraction,
        "bisect_on_unknown" => BatchFailurePolicy::BisectOnUnknown,
        "evict_all" => BatchFailurePolicy::EvictAll,
        other => panic!("unknown batch_failure_policy: {other}"),
    }
}

fn parse_failure_kind(value: &str) -> CiFailureKind {
    match value {
        "interaction" => CiFailureKind::Interaction,
        "transient" => CiFailureKind::Transient,
        "broken_base" | "broken-base" => CiFailureKind::BrokenBase,
        "unknown" => CiFailureKind::Unknown,
        other => panic!("unknown ci failure kind: {other}"),
    }
}

fn parse_culprit_support(value: &str) -> CulpritSupport {
    match value {
        "solo" => CulpritSupport::Solo,
        "interaction" => CulpritSupport::Interaction,
        "nway" | "n_way" => CulpritSupport::NWay,
        "unknown" => CulpritSupport::Unknown,
        other => panic!("unknown culprit support: {other}"),
    }
}

fn parse_culprit_belief(value: &toml::Value) -> CulpritBelief {
    let t = value.as_table().expect("culprit_belief table");
    let support = t
        .get("support")
        .and_then(|s| s.as_str())
        .map(parse_culprit_support)
        .unwrap_or(CulpritSupport::Solo);
    if let Some(order_v) = t.get("order").and_then(|o| o.as_array()) {
        let order: Vec<u64> = order_v
            .iter()
            .map(|v| v.as_integer().expect("culprit_belief.order id") as u64)
            .collect();
        let scores_v = t
            .get("scores")
            .and_then(|s| s.as_array())
            .expect("culprit_belief.scores array when order is set");
        let scores: Vec<f64> = scores_v
            .iter()
            .map(|v| v.as_float().expect("culprit_belief.scores float"))
            .collect();
        return CulpritBelief::with_scores(&order, &scores, support);
    }
    let scores_table = t
        .get("scores")
        .and_then(|s| s.as_table())
        .expect("culprit_belief.scores");
    let mut pairs: Vec<(u64, f64)> = scores_table
        .iter()
        .map(|(key, score_v)| {
            (
                key.parse().expect("culprit score pr id"),
                score_v.as_float().expect("culprit score float"),
            )
        })
        .collect();
    pairs.sort_by_key(|(pr, _)| *pr);
    let (order, scores): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    CulpritBelief::with_scores(&order, &scores, support)
}

fn parse_failure_evidence(value: &toml::Value) -> LogOddsEvidence {
    let t = value.as_table().expect("failure_evidence table");
    let deltas_table = t
        .get("log_odds")
        .and_then(|s| s.as_table())
        .expect("failure_evidence.log_odds");
    let mut deltas = Vec::new();
    for (key, delta_v) in deltas_table {
        let pr: u64 = key.parse().expect("log odds pr id");
        let delta = delta_v.as_float().expect("log odds float");
        deltas.push((pr, delta));
    }
    LogOddsEvidence { deltas }
}

fn parse_scenario(path: &Path) -> Scenario {
    let raw = fs::read_to_string(path).expect("read scenario");
    let doc: toml::Table = raw.parse().expect("parse toml");

    let config_table = doc.get("config").expect("config").as_table().unwrap();
    let config = EngineConfig {
        max_batch_size: config_table
            .get("max_batch_size")
            .and_then(|v| v.as_integer())
            .expect("max_batch_size") as usize,
        max_parallel_batches: config_table
            .get("max_parallel_batches")
            .and_then(|v| v.as_integer())
            .expect("max_parallel_batches") as usize,
        batch_failure_policy: parse_policy(
            config_table
                .get("batch_failure_policy")
                .and_then(|v| v.as_str())
                .unwrap_or("standard"),
        ),
        max_ci_attempts: config_table
            .get("max_ci_attempts")
            .and_then(|v| v.as_integer())
            .unwrap_or(1) as u32,
        max_consecutive_batch_failures: config_table
            .get("max_consecutive_batch_failures")
            .and_then(|v| v.as_integer())
            .unwrap_or(0) as u32,
        pending_failure_depth: config_table
            .get("pending_failure_depth")
            .and_then(|v| v.as_integer())
            .unwrap_or(0) as u32,
        min_batch_size: config_table
            .get("min_batch_size")
            .and_then(|v| v.as_integer())
            .unwrap_or(1) as usize,
        max_parallel_bisect_batches: config_table
            .get("max_parallel_bisect_batches")
            .and_then(|v| v.as_integer())
            .unwrap_or(1) as usize,
        invalidate_parallel_behind_on_failure: config_table
            .get("invalidate_parallel_behind_on_failure")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        hotfix_preempts_testing: config_table
            .get("hotfix_preempts_testing")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        hotfix_priority_threshold: config_table
            .get("hotfix_priority_threshold")
            .and_then(|v| v.as_integer())
            .unwrap_or(100) as u32,
        block_reenqueue_without_new_arm: config_table
            .get("block_reenqueue_without_new_arm")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        attribution: AttributionConfig {
            evict_threshold: config_table
                .get("attribution_evict_threshold")
                .and_then(|v| v.as_float())
                .unwrap_or(0.85),
            solo_probe_margin: config_table
                .get("attribution_solo_probe_margin")
                .and_then(|v| v.as_float())
                .unwrap_or(1.75),
            max_ranked_probes: config_table
                .get("attribution_max_ranked_probes")
                .and_then(|v| v.as_integer())
                .unwrap_or(3) as u32,
        },
        solo_unknown_tip_validation: config_table
            .get("solo_unknown_tip_validation")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| EngineConfig::default().solo_unknown_tip_validation),
    };

    let mut steps = Vec::new();
    if let Some(step_values) = doc.get("step").and_then(|v| v.as_array()) {
        for step in step_values {
            steps.push(parse_step(step.as_table().expect("step table")));
        }
    }

    let expect_table = doc.get("expect").expect("expect").as_table().unwrap();
    let mut pr_status = Vec::new();
    let mut queue_len = None;
    let mut integration_deferred = Vec::new();
    for (key, value) in expect_table {
        if key == "queue_len" {
            queue_len = Some(value.as_integer().expect("queue_len") as usize);
            continue;
        }
        if key == "queue_halted" {
            continue;
        }
        if let Some(pr) = key
            .strip_prefix("pr_")
            .and_then(|rest| rest.strip_suffix("_integration_deferred"))
        {
            integration_deferred.push((
                pr.parse::<u64>().expect("pr id"),
                value.as_bool().expect("integration_deferred bool"),
            ));
            continue;
        }
        let pr = key
            .strip_prefix("pr_")
            .unwrap_or_else(|| panic!("expect key must be pr_<id>, got {key}"))
            .parse::<u64>()
            .expect("pr id");
        pr_status.push((pr, value.as_str().expect("status string").to_owned()));
    }

    let queue_halted = expect_table.get("queue_halted").and_then(|v| v.as_bool());

    Scenario {
        config,
        steps,
        expect: Expectation {
            pr_status,
            queue_len,
            integration_deferred,
            queue_halted,
        },
    }
}

fn parse_step(table: &toml::Table) -> EngineEvent {
    if let Some(v) = table.get("enqueue") {
        return match v {
            toml::Value::Integer(pr) => EngineEvent::Enqueue {
                pr: PullRequestId(*pr as u64),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            },
            toml::Value::Table(t) => EngineEvent::Enqueue {
                pr: PullRequestId(t.get("pr").and_then(|p| p.as_integer()).unwrap() as u64),
                priority: t.get("priority").and_then(|p| p.as_integer()).unwrap_or(0) as u32,
                integration_deferred: t
                    .get("integration_deferred")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false),
                prerequisites_met: t
                    .get("prerequisites_met")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(true),
                depends_on: t
                    .get("depends_on")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|n| PullRequestId(n.as_integer().unwrap() as u64))
                            .collect()
                    })
                    .unwrap_or_default(),
                lane: t
                    .get("lane")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned(),
                arm_generation: t
                    .get("arm_generation")
                    .and_then(|v| v.as_integer())
                    .unwrap_or(0) as u32,
                max_batch_size_override: t
                    .get("max_batch_size_override")
                    .and_then(|v| v.as_integer())
                    .map(|n| n as usize),
            },
            _ => panic!("invalid enqueue step"),
        };
    }
    if table.contains_key("flush_batch_formation") {
        return EngineEvent::FlushBatchFormation;
    }
    if let Some(v) = table.get("formation_deadline_elapsed") {
        let force = match v {
            toml::Value::Boolean(b) => *b,
            toml::Value::Table(t) => t
                .get("force_partial")
                .and_then(|b| b.as_bool())
                .unwrap_or(true),
            _ => true,
        };
        return EngineEvent::FormationDeadlineElapsed {
            force_partial: force,
        };
    }
    if let Some(v) = table.get("batch_tree_conflict") {
        let t = v.as_table().unwrap();
        return EngineEvent::BatchTreeConflict {
            batch: coalesce_engine::BatchId(
                t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32
            ),
            drop_pr: PullRequestId(t.get("drop_pr").and_then(|p| p.as_integer()).unwrap() as u64),
            reason: t
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("tree conflict")
                .to_owned(),
        };
    }
    if let Some(pr) = table.get("prerequisites_met").and_then(|v| v.as_integer()) {
        return EngineEvent::PrerequisitesMet {
            pr: PullRequestId(pr as u64),
        };
    }
    if table.contains_key("resume_queue") {
        return EngineEvent::ResumeQueue;
    }
    if let Some(v) = table.get("set_land_freeze") {
        return match v {
            toml::Value::Boolean(frozen) => EngineEvent::SetLandFreeze {
                frozen: *frozen,
                merge_priority_gte: None,
                land_without_retest: false,
            },
            toml::Value::Table(t) => EngineEvent::SetLandFreeze {
                frozen: t.get("frozen").and_then(|b| b.as_bool()).unwrap_or(true),
                merge_priority_gte: t
                    .get("merge_priority_gte")
                    .and_then(|n| n.as_integer())
                    .map(|n| n as u32),
                land_without_retest: t
                    .get("land_without_retest")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false),
            },
            _ => EngineEvent::SetLandFreeze {
                frozen: true,
                merge_priority_gte: None,
                land_without_retest: false,
            },
        };
    }
    if let Some(v) = table.get("set_ci_available") {
        return EngineEvent::SetCiAvailable {
            available: v.as_bool().unwrap_or(true),
        };
    }
    if let Some(v) = table.get("dequeue") {
        let t = v.as_table().unwrap();
        return EngineEvent::Dequeue {
            pr: PullRequestId(t.get("pr").and_then(|p| p.as_integer()).unwrap() as u64),
            reason: t.get("reason").and_then(|r| r.as_str()).unwrap().to_owned(),
        };
    }
    if let Some(v) = table.get("batch_revision_ready") {
        let t = v.as_table().unwrap();
        return EngineEvent::BatchRevisionReady {
            batch: coalesce_engine::BatchId(
                t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32
            ),
            revision: Revision(
                t.get("revision")
                    .and_then(|r| r.as_str())
                    .unwrap()
                    .to_owned(),
            ),
        };
    }
    if let Some(v) = table.get("batch_ci_failed") {
        let t = v.as_table().unwrap();
        return EngineEvent::BatchCiFailed {
            batch: coalesce_engine::BatchId(
                t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32
            ),
            reason: t.get("reason").and_then(|r| r.as_str()).unwrap().to_owned(),
            kind: t
                .get("kind")
                .and_then(|k| k.as_str())
                .map(parse_failure_kind)
                .unwrap_or(CiFailureKind::Unknown),
            culprit_belief: t.get("culprit_belief").map(parse_culprit_belief),
            failure_evidence: t.get("failure_evidence").map(parse_failure_evidence),
        };
    }
    if let Some(v) = table.get("tip_validation_complete") {
        let t = v.as_table().unwrap();
        let batch_failed = t
            .get("batch_failed")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let tip_failed = t
            .get("tip_failed")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        return EngineEvent::TipValidationComplete {
            batch: coalesce_engine::BatchId(
                t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32
            ),
            batch_failed,
            tip_failed,
        };
    }
    if let Some(v) = table.get("batch_ci_passed") {
        let batch = match v {
            toml::Value::Integer(batch) => *batch as u32,
            toml::Value::Table(t) => t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32,
            _ => panic!("invalid batch_ci_passed step"),
        };
        return EngineEvent::BatchCiPassed {
            batch: coalesce_engine::BatchId(batch),
        };
    }
    if let Some(pr) = table.get("merge_succeeded").and_then(|v| v.as_integer()) {
        return EngineEvent::MergeSucceeded {
            pr: PullRequestId(pr as u64),
        };
    }
    if let Some(v) = table.get("merge_failed") {
        let t = v.as_table().unwrap();
        return EngineEvent::MergeFailed {
            pr: PullRequestId(t.get("pr").and_then(|p| p.as_integer()).unwrap() as u64),
            reason: t.get("reason").and_then(|r| r.as_str()).unwrap().to_owned(),
        };
    }
    if let Some(v) = table.get("batch_revision_empty") {
        let t = v.as_table().unwrap();
        return EngineEvent::BatchRevisionEmpty {
            batch: coalesce_engine::BatchId(
                t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32
            ),
            drop_pr: PullRequestId(t.get("drop_pr").and_then(|p| p.as_integer()).unwrap() as u64),
            reason: t
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("duplicate change")
                .to_owned(),
        };
    }
    if let Some(v) = table.get("batch_ci_timed_out") {
        let t = v.as_table().unwrap();
        return EngineEvent::BatchCiTimedOut {
            batch: coalesce_engine::BatchId(
                t.get("batch").and_then(|b| b.as_integer()).unwrap() as u32
            ),
            reason: t.get("reason").and_then(|r| r.as_str()).unwrap().to_owned(),
        };
    }
    if let Some(v) = table.get("reorder_queue") {
        let t = v.as_table().unwrap();
        return EngineEvent::ReorderQueue {
            pr: PullRequestId(t.get("pr").and_then(|p| p.as_integer()).unwrap() as u64),
            before: PullRequestId(t.get("before").and_then(|p| p.as_integer()).unwrap() as u64),
        };
    }
    if let Some(v) = table.get("target_branch_health") {
        let red = match v {
            toml::Value::Boolean(b) => *b,
            toml::Value::Table(t) => t.get("red").and_then(|b| b.as_bool()).unwrap_or(true),
            _ => true,
        };
        return EngineEvent::TargetBranchHealth { red };
    }
    if let Some(v) = table.get("resume_queue") {
        let _ = v;
        return EngineEvent::ResumeQueue;
    }
    if let Some(v) = table.get("target_branch_advanced") {
        let t = v.as_table();
        let revision = t
            .and_then(|tbl| tbl.get("revision"))
            .and_then(|r| r.as_str())
            .unwrap_or("unknown")
            .to_owned();
        let force = t
            .and_then(|tbl| tbl.get("force"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        return EngineEvent::TargetBranchAdvanced {
            revision: Revision(revision),
            force,
        };
    }
    panic!("unsupported step: {table:?}");
}

fn status_name(status: &QueueItemStatus) -> &'static str {
    match status {
        QueueItemStatus::Pending | QueueItemStatus::BisectHeld => "pending",
        QueueItemStatus::WaitingForPrerequisites => "waiting_for_prerequisites",
        QueueItemStatus::WaitingForDependencies => "waiting_for_dependencies",
        QueueItemStatus::PendingFailure { .. } => "pending_failure",
        QueueItemStatus::InBatch { .. } => "in_batch",
        QueueItemStatus::ReadyToMerge | QueueItemStatus::ReadyToLand { .. } => "ready_to_merge",
        QueueItemStatus::Merged => "merged",
        QueueItemStatus::Evicted { .. } => "evicted",
    }
}

fn pr_status(snapshot: &coalesce_engine::EngineSnapshot, pr: u64) -> Option<&QueueItemStatus> {
    snapshot
        .queue
        .iter()
        .find(|q| q.pr == PullRequestId(pr))
        .map(|q| &q.status)
}

fn run_scenario(path: &Path, scenario: Scenario) {
    let mut engine = Engine::new(scenario.config);
    for event in scenario.steps {
        engine
            .step(event)
            .unwrap_or_else(|e| panic!("{path:?} step failed: {e:?}"));
    }

    let snapshot = engine.snapshot();
    for (pr, expected) in scenario.expect.pr_status {
        let status = pr_status(snapshot, pr).unwrap_or_else(|| panic!("{path:?} missing PR {pr}"));
        if expected == "interaction_held" {
            assert_eq!(status, &QueueItemStatus::BisectHeld, "{path:?} PR {pr}");
            assert!(
                snapshot.interaction_held.contains(&PullRequestId(pr)),
                "{path:?} PR {pr} lacks an interaction hold"
            );
            continue;
        }
        assert_eq!(
            status_name(status),
            expected.as_str(),
            "{path:?} PR {pr} status mismatch (full: {status:?})"
        );
    }
    if let Some(len) = scenario.expect.queue_len {
        assert_eq!(snapshot.queue.len(), len, "{path:?} queue length mismatch");
    }
    if let Some(halted) = scenario.expect.queue_halted {
        assert_eq!(
            snapshot.queue_halted, halted,
            "{path:?} queue_halted mismatch"
        );
    }
    for (pr, expected) in scenario.expect.integration_deferred {
        let item = snapshot
            .queue
            .iter()
            .find(|q| q.pr == PullRequestId(pr))
            .unwrap_or_else(|| panic!("{path:?} missing PR {pr}"));
        assert_eq!(
            item.integration_deferred, expected,
            "{path:?} PR {pr} integration_deferred"
        );
    }
}

#[test]
fn all_engine_fixtures() {
    for path in discover_scenarios() {
        eprintln!("fixture: {}", path.display());
        run_scenario(&path, parse_scenario(&path));
    }
}

fn snapshot_round_trip(snap: &EngineSnapshot) -> EngineSnapshot {
    let json = serde_json::to_string(snap).expect("serialize snapshot");
    serde_json::from_str(&json).expect("deserialize snapshot")
}

fn assert_snapshots_equivalent(path: &Path, left: &EngineSnapshot, right: &EngineSnapshot) {
    assert_eq!(
        serde_json::to_value(left).expect("json left"),
        serde_json::to_value(right).expect("json right"),
        "snapshot mismatch after JSON replay — {path:?}"
    );
}

fn run_scenario_replay_from_midpoint(path: &Path, scenario: &Scenario) {
    if scenario.steps.is_empty() {
        return;
    }
    let checkpoint = scenario.steps.len() / 2;
    let mut continuous = Engine::new(scenario.config.clone());
    let mut from_checkpoint = Engine::new(scenario.config.clone());
    for (idx, event) in scenario.steps.iter().enumerate() {
        continuous
            .step(event.clone())
            .unwrap_or_else(|e| panic!("{path:?} continuous step {idx} failed: {e:?}"));
        if idx == checkpoint {
            from_checkpoint = Engine::from_snapshot(snapshot_round_trip(continuous.snapshot()));
        }
        if idx > checkpoint {
            from_checkpoint
                .step(event.clone())
                .unwrap_or_else(|e| panic!("{path:?} replay step {idx} failed: {e:?}"));
        }
    }
    assert_snapshots_equivalent(path, continuous.snapshot(), from_checkpoint.snapshot());
}

/// Durability: mid-scenario snapshot + remainder of event log == continuous run.
#[test]
fn all_engine_fixtures_replay_from_midpoint() {
    for path in discover_scenarios() {
        let scenario = parse_scenario(&path);
        run_scenario_replay_from_midpoint(&path, &scenario);
    }
}
