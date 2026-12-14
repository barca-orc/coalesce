//! CLI entrypoint. Production deployments will run this (or embed the engine) behind
//! a webhook receiver.

use clap::{Parser, Subcommand};
use coalesce_connectors::GitHubConnector;
use coalesce_effects::EffectsError;
use coalesce_engine::{Engine, EngineConfig, EngineEvent, PullRequestId};
use coalesce_parser::WorkspaceRoot;
use coalesce_runner::parser_registry::default_registry;
use coalesce_runner::run_budget::{run_single_tick, run_until_budget, RunBudgetConfig};
use coalesce_runner::write_mode::RunWriteMode;
use coalesce_runner::{host_sync, replay, run_loop, state_store};
use host_sync::sync_host as sync_host_view;
use replay::{format_scoreboard_delta, format_scoreboard_markdown, scoreboard_from_store};
use run_loop::{HostObserve, HostRuntime, RunOptions};
use state_store::{load_host_file, StateStore};
use std::path::PathBuf;

const ORDERED_TARGET_WORKFLOW: &str = "coalesce-ordered-target.yml";

async fn discover_ordered_workflow(
    github: &GitHubConnector,
    workflow_directory: &str,
    configured: Option<String>,
) -> Result<Option<String>, EffectsError> {
    if configured
        .as_ref()
        .is_some_and(|name| !name.trim().is_empty())
    {
        return Ok(configured);
    }
    let path = format!("{workflow_directory}/{ORDERED_TARGET_WORKFLOW}");
    Ok(github
        .file_exists_on_target(&path)
        .await?
        .then(|| ORDERED_TARGET_WORKFLOW.into()))
}

#[derive(Parser)]
#[command(name = "coalesce", about = "Open-source merge queue engine", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show workspace info and which language parsers would activate.
    Doctor {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Dry-run: enqueue a PR id and print the engine snapshot (no effects).
    SimulateEnqueue {
        #[arg(long)]
        pr: u64,
    },
    /// One reconcile tick against a host view file; persists snapshot + journal under --state-dir.
    Run {
        #[arg(long, default_value = ".coalesce")]
        state_dir: PathBuf,
        /// Host reconcile view (`sync-host` writes `state_dir/host.json`).
        #[arg(long)]
        host: Option<PathBuf>,
        #[arg(long)]
        github_config: Option<PathBuf>,
        #[arg(long)]
        depot_config: Option<PathBuf>,
        #[arg(long)]
        failure_fixture: Option<PathBuf>,
        #[arg(long)]
        failure_workspace: Option<PathBuf>,
        #[arg(long)]
        sync_host: bool,
        #[arg(long, default_value_t = true)]
        dry_run: bool,
        /// Disable dry-run (required for live writer mode; `--shadow` works without this).
        #[arg(long, action = clap::ArgAction::SetTrue, conflicts_with_all = ["dry_run"])]
        no_dry_run: bool,
        /// Read batch-queue CI refs and run blame; no merge, comment, or disarm writes.
        #[arg(long, conflicts_with = "dry_run")]
        shadow: bool,
        /// Dispatch coalesce batch CI only; skip land and eviction side effects.
        #[arg(long, conflicts_with = "dry_run")]
        shadow_simulate: bool,
        /// Allow a flake rerun of shared batches. Isolated failures always require confirmation.
        #[arg(long, default_value_t = true)]
        flake_redispatch: bool,
        /// Seconds to keep reading an unfinished target run before its result counts as
        /// unknown (nobody is evicted). Default: 1800.
        #[arg(long, value_name = "SECONDS")]
        target_run_limit_secs: Option<u64>,
        /// Seconds PRs held for a red or unknown target wait before they are tested again on
        /// the same target revision. Default: 900.
        #[arg(long, value_name = "SECONDS")]
        target_recheck_secs: Option<u64>,
        /// Wall-clock budget; `0` runs a single tick (default).
        #[arg(long, default_value_t = 0)]
        budget_secs: u64,
        /// Sleep between ticks when `--budget-secs` > 0.
        #[arg(long, default_value_t = 30)]
        poll_interval_secs: u64,
    },
    /// Summarize journal.jsonl from prior `coalesce run` ticks (classify / decide counts).
    Replay {
        #[arg(long, default_value = ".coalesce")]
        state_dir: PathBuf,
        /// Run historical failure fixtures: pipeline vs `answer.json` (checklist C13).
        #[arg(long)]
        failure_corpus: Option<PathBuf>,
        /// Directory of per-case `answer.json` overrides (case folder names match corpus).
        #[arg(long, value_name = "DIR")]
        answer_key: Option<PathBuf>,
        /// Estimate CI minutes per run for the journal or corpus cases without a recorded rate.
        #[arg(long, value_name = "MINUTES")]
        minutes_per_run: Option<f64>,
        /// `json` (default) or `markdown` for journal scoreboard output.
        #[arg(long, default_value = "json")]
        format: String,
        /// Compare two scoreboard JSON files from prior `replay` runs (stdout: markdown delta).
        #[arg(long, value_name = "BEFORE")]
        compare_before: Option<PathBuf>,
        #[arg(long, value_name = "AFTER", requires = "compare_before")]
        compare_after: Option<PathBuf>,
    },
    /// Write `.coalesce/host.json` from GitHub (tip + armed PRs).
    SyncHost {
        #[arg(long, default_value = ".coalesce")]
        state_dir: PathBuf,
        #[arg(long)]
        github_config: PathBuf,
        #[arg(long)]
        depot_config: Option<PathBuf>,
    },
    /// Live Depot smoke test: dispatch workflow on a ref, poll, jobs, log snippet (checklist A1).
    DepotSmoke {
        #[arg(long)]
        depot_config: PathBuf,
        /// Git ref passed to `DispatchWorkflow` (e.g. `refs/heads/smoke/depot`).
        #[arg(long)]
        git_ref: String,
        #[arg(long, default_value_t = 0)]
        batch_id: u32,
        #[arg(long, default_value_t = 900)]
        timeout_secs: u64,
    },
}

fn main() {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();
    match cli.command {
        Commands::Doctor { workspace } => {
            let registry = default_registry();
            let root_path = workspace.canonicalize().unwrap_or(workspace);
            let root = WorkspaceRoot(root_path.clone());
            let langs = registry.detect_languages(&root);
            println!("languages: {:?}", langs);
            match registry.build_graph(&root) {
                Ok(graph) => println!(
                    "graph targets: {}",
                    serde_json::to_string_pretty(&graph.targets).unwrap_or_default()
                ),
                Err(e) => eprintln!("graph error: {e}"),
            }
            let gh = root_path.join("config/coalesce.github.json");
            println!(
                "github config: {}",
                if gh.is_file() {
                    gh.display().to_string()
                } else {
                    "missing (see docs/merge-queue-on-coalesce.md)".into()
                }
            );
            let depot = root_path.join("config/coalesce.depot.json");
            println!(
                "depot config: {}",
                if depot.is_file() {
                    depot.display().to_string()
                } else {
                    "optional (Depot smoke / live CI dispatch)".into()
                }
            );
            let state = StateStore::new(root_path.join(".coalesce"));
            match state.read_journal() {
                Ok(lines) => {
                    let board = replay::scoreboard_from_journal(&lines);
                    println!(
                        "local journal: {} lines (ticks={}, decisions={})",
                        board.journal_lines, board.run_loop_ticks, board.batch_outcome_decisions
                    );
                }
                Err(_) => println!("local journal: none (.coalesce from `coalesce run`)"),
            }
            println!("gates: run ./scripts/verify-eight-of-ten.sh from repo root");
        }
        Commands::SimulateEnqueue { pr } => {
            let mut engine = Engine::new(EngineConfig::default());
            let result = engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(pr),
                    priority: 0,
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on: vec![],
                    lane: String::new(),
                    arm_generation: 0,
                    max_batch_size_override: None,
                })
                .expect("simulate enqueue");
            println!(
                "{}",
                serde_json::to_string_pretty(&result.snapshot).unwrap()
            );
            println!("commands: {:?}", result.commands);
        }
        Commands::Run {
            state_dir,
            host,
            github_config,
            depot_config,
            failure_fixture,
            failure_workspace,
            sync_host,
            dry_run,
            no_dry_run,
            shadow,
            shadow_simulate,
            flake_redispatch,
            target_run_limit_secs,
            target_recheck_secs,
            budget_secs,
            poll_interval_secs,
        } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            let store = StateStore::new(&state_dir);
            let write_mode =
                RunWriteMode::from_flags(dry_run && !no_dry_run, shadow, shadow_simulate);
            let shadow_observe = write_mode == RunWriteMode::ShadowObserve;
            let host_path = host.clone().unwrap_or_else(|| store.host_path());
            let auto_sync = github_config.is_some()
                && (depot_config.is_some()
                    || github_config.as_ref().is_some_and(|p| {
                        std::fs::read_to_string(p)
                            .ok()
                            .and_then(|t| {
                                serde_json::from_str::<coalesce_connectors::GitHubConfig>(&t).ok()
                            })
                            .and_then(|c| c.ci_workflow)
                            .is_some()
                    }));
            let sync_before_tick = sync_host || auto_sync || budget_secs > 0 || shadow_observe;
            if sync_before_tick && budget_secs == 0 {
                let gh_cfg = github_config
                    .as_ref()
                    .expect("--github-config required to sync host");
                rt.block_on(sync_host_view(
                    &store,
                    gh_cfg,
                    depot_config.as_deref(),
                    shadow_observe,
                ))
                .expect("sync host");
            }
            let mut host_runtime = None;
            let mut host_observe = None;
            if let Some(gh_path) = &github_config {
                let gh_text = std::fs::read_to_string(gh_path).expect("github config");
                let mut gh_cfg: coalesce_connectors::GitHubConfig =
                    serde_json::from_str(&gh_text).expect("parse github config");
                let mut github = GitHubConnector::new(gh_cfg.clone()).expect("github");
                let depot = depot_config.as_ref().map(|depot_path| {
                    let depot_text = std::fs::read_to_string(depot_path).expect("depot config");
                    let mut depot_cfg: coalesce_connectors::DepotConfig =
                        serde_json::from_str(&depot_text).expect("parse depot config");
                    if write_mode.dispatches_ci() {
                        depot_cfg.ordered_ci_workflow = rt
                            .block_on(discover_ordered_workflow(
                                &github,
                                ".depot/workflows",
                                depot_cfg.ordered_ci_workflow.take(),
                            ))
                            .unwrap_or_else(|error| {
                                eprintln!("warning: could not discover ordered target CI: {error}");
                                None
                            });
                    }
                    coalesce_connectors::DepotConnector::new(depot_cfg).expect("depot")
                });
                if depot.is_none()
                    && gh_cfg.ci_workflow.is_some()
                    && write_mode.dispatches_ci()
                    && gh_cfg
                        .ordered_ci_workflow
                        .as_ref()
                        .is_none_or(|name| name.trim().is_empty())
                {
                    gh_cfg.ordered_ci_workflow = rt
                        .block_on(discover_ordered_workflow(
                            &github,
                            ".github/workflows",
                            None,
                        ))
                        .unwrap_or_else(|error| {
                            eprintln!("warning: could not discover ordered target CI: {error}");
                            None
                        });
                    github = GitHubConnector::new(gh_cfg.clone()).expect("github");
                }
                host_observe = Some(HostObserve::new(github.clone(), depot.clone()));
                if matches!(
                    write_mode,
                    RunWriteMode::Live | RunWriteMode::ShadowSimulate
                ) {
                    host_runtime = Some(if let Some(depot) = depot {
                        HostRuntime::with_depot(github, depot)
                    } else if gh_cfg.ci_workflow.is_some() {
                        HostRuntime::with_github_actions(github)
                    } else {
                        panic!("--github-config needs --depot-config or ci_workflow for live runs");
                    });
                }
            }
            let opts = RunOptions {
                write_mode,
                failure_fixture: failure_fixture.as_deref(),
                failure_workspace: failure_workspace.as_deref(),
                flake_redispatch: write_mode == RunWriteMode::Live && flake_redispatch,
                target_run_limit_secs,
                target_recheck_secs,
            };
            if write_mode == RunWriteMode::Live
                && host_runtime
                    .as_ref()
                    .is_some_and(|runtime| !runtime.ci().has_ordered_ci_workflow())
            {
                eprintln!("warning: ordered target CI is unavailable for the active provider. Install coalesce-ordered-target.yml or set ordered_ci_workflow. Graph-cleared failures may require manual review after one ordinary retry. See docs/ordered-target-ci.md.");
            }
            if budget_secs > 0 {
                let gh_cfg_path = github_config.clone();
                let depot_cfg_path = depot_config.clone();
                let store_ref = &store;
                let host_path_loop = host_path.clone();
                let do_sync = sync_host || auto_sync || shadow_observe;
                let shadow_loop = shadow_observe;
                let summary = rt
                    .block_on(run_until_budget(
                        &store,
                        &opts,
                        host_runtime.as_ref(),
                        host_observe.as_ref(),
                        RunBudgetConfig {
                            budget: std::time::Duration::from_secs(budget_secs),
                            poll_interval: std::time::Duration::from_secs(poll_interval_secs),
                        },
                        || {
                            let store = store_ref;
                            let gh = gh_cfg_path.clone();
                            let dep = depot_cfg_path.clone();
                            let hp = host_path_loop.clone();
                            async move {
                                if do_sync {
                                    let gh = gh.ok_or_else(|| {
                                        coalesce_runner::run_loop::RunLoopError::HostSync(
                                            "--github-config required when syncing in run loop"
                                                .into(),
                                        )
                                    })?;
                                    sync_host_view(store, &gh, dep.as_deref(), shadow_loop)
                                        .await
                                        .map_err(|e| {
                                            coalesce_runner::run_loop::RunLoopError::HostSync(
                                                e.to_string(),
                                            )
                                        })?;
                                }
                                load_host_file(&hp)
                                    .map_err(coalesce_runner::run_loop::RunLoopError::State)
                            }
                        },
                    ))
                    .expect("run budget");
                println!("{}", serde_json::to_string_pretty(&summary).unwrap());
            } else {
                let host_view = load_host_file(&host_path).expect("read host view");
                let out = rt
                    .block_on(run_single_tick(
                        &store,
                        &host_view,
                        &opts,
                        host_runtime.as_ref(),
                        host_observe.as_ref(),
                    ))
                    .expect("run tick");
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "commands_executed": out.command_count,
                        "decisions": out.decisions.len(),
                    }))
                    .unwrap()
                );
            }
        }
        Commands::Replay {
            state_dir,
            failure_corpus,
            answer_key,
            minutes_per_run,
            format,
            compare_before,
            compare_after,
        } => {
            if let (Some(before), Some(after)) = (compare_before, compare_after) {
                let before_board: replay::ReplayScoreboard = serde_json::from_slice(
                    &std::fs::read(&before).expect("read before scoreboard"),
                )
                .expect("parse before scoreboard");
                let after_board: replay::ReplayScoreboard =
                    serde_json::from_slice(&std::fs::read(&after).expect("read after scoreboard"))
                        .expect("parse after scoreboard");
                println!("{}", format_scoreboard_delta(&before_board, &after_board));
                return;
            }
            if let Some(corpus) = failure_corpus {
                let config = coalesce_runner::failure_replay::FailureReplayConfig {
                    answer_key_root: answer_key,
                    minutes_per_run,
                };
                let report =
                    coalesce_runner::failure_replay::replay_failure_corpus(&corpus, &config)
                        .expect("failure replay");
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
                if report.failed > 0 || report.no_fix_violations > 0 {
                    std::process::exit(1);
                }
            } else {
                let store = StateStore::new(&state_dir);
                let mut board = scoreboard_from_store(&store).expect("replay scoreboard");
                board.ci_estimated_minutes = minutes_per_run
                    .filter(|m| m.is_finite() && *m >= 0.0)
                    .map(|m| m * board.ci_total_runs as f64);
                if format.eq_ignore_ascii_case("markdown") {
                    print!("{}", format_scoreboard_markdown(&board));
                } else {
                    println!("{}", serde_json::to_string_pretty(&board).unwrap());
                }
            }
        }
        Commands::SyncHost {
            state_dir,
            github_config,
            depot_config,
        } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            let store = StateStore::new(&state_dir);
            rt.block_on(sync_host_view(
                &store,
                &github_config,
                depot_config.as_deref(),
                false,
            ))
            .expect("sync host");
            println!("wrote {}", store.host_path().display());
        }
        Commands::DepotSmoke {
            depot_config,
            git_ref,
            batch_id,
            timeout_secs,
        } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            rt.block_on(coalesce_runner::depot_smoke::run_depot_smoke(
                &depot_config,
                &git_ref,
                batch_id,
                std::time::Duration::from_secs(timeout_secs),
            ))
            .expect("depot smoke");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_connectors::GitHubConfig;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn ordered_target_workflow_is_discovered_on_the_configured_target() {
        let server = MockServer::start().await;
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            target_branch: "integration/next".into(),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        for (directory, response, expected) in [
            (
                ".github/workflows",
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"type": "file"})),
                Some(ORDERED_TARGET_WORKFLOW),
            ),
            (".depot/workflows", ResponseTemplate::new(404), None),
        ] {
            Mock::given(method("GET"))
                .and(path(format!(
                    "/repos/acme/queue/contents/{directory}/{ORDERED_TARGET_WORKFLOW}"
                )))
                .and(query_param("ref", "integration/next"))
                .respond_with(response)
                .expect(1)
                .mount(&server)
                .await;
            let discovered = discover_ordered_workflow(&github, directory, None)
                .await
                .unwrap();
            assert_eq!(discovered.as_deref(), expected);
            let explicit =
                discover_ordered_workflow(&github, directory, Some("custom-order.yml".into()))
                    .await
                    .unwrap();
            assert_eq!(explicit.as_deref(), Some("custom-order.yml"));
        }
        server.verify().await;
    }
}
