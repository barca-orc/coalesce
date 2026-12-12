//! CLI entrypoint. Production deployments will run this (or embed the engine) behind
//! a webhook receiver.

use clap::{Parser, Subcommand};
use coalesce_engine::{Engine, EngineConfig, EngineEvent, PullRequestId};
use coalesce_parser::WorkspaceRoot;
use coalesce_runner::parser_registry::default_registry;
use coalesce_runner::{host_sync, replay, run_loop, state_store};
use host_sync::sync_host as sync_host_view;
use replay::scoreboard_from_store;
use run_loop::{run_tick, HostObserve, HostRuntime, RunOptions};
use state_store::{load_host_file, StateStore};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "coalesce", about = "Open-source merge queue engine")]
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
        #[arg(long, default_value_t = true)]
        flake_redispatch: bool,
    },
    /// Summarize journal.jsonl from prior `coalesce run` ticks (classify / decide counts).
    Replay {
        #[arg(long, default_value = ".coalesce")]
        state_dir: PathBuf,
        /// Run historical failure fixtures: pipeline vs `answer.json` (checklist C13).
        #[arg(long)]
        failure_corpus: Option<PathBuf>,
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
            let root = WorkspaceRoot(workspace.canonicalize().unwrap_or(workspace));
            let langs = registry.detect_languages(&root);
            println!("languages: {:?}", langs);
            match registry.build_graph(&root) {
                Ok(graph) => println!(
                    "graph targets: {}",
                    serde_json::to_string_pretty(&graph.targets).unwrap_or_default()
                ),
                Err(e) => eprintln!("graph error: {e}"),
            }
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
            flake_redispatch,
        } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            let store = StateStore::new(&state_dir);
            let auto_sync = github_config.is_some() && depot_config.is_some();
            if sync_host || auto_sync {
                let gh_cfg = github_config
                    .as_ref()
                    .expect("--github-config required to sync host");
                rt.block_on(sync_host_view(
                    &store,
                    gh_cfg,
                    depot_config.as_deref(),
                ))
                .expect("sync host");
            }
            let host_path = host.unwrap_or_else(|| store.host_path());
            let host_view = load_host_file(&host_path).expect("read host view");
            let mut host_runtime = None;
            let mut host_observe = None;
            if let (Some(gh_path), Some(depot_path)) = (&github_config, &depot_config) {
                let gh_text = std::fs::read_to_string(gh_path).expect("github config");
                let gh_cfg: coalesce_connectors::GitHubConfig =
                    serde_json::from_str(&gh_text).expect("parse github config");
                let github =
                    coalesce_connectors::GitHubConnector::new(gh_cfg).expect("github");
                let depot_text = std::fs::read_to_string(depot_path).expect("depot config");
                let depot_cfg: coalesce_connectors::DepotConfig =
                    serde_json::from_str(&depot_text).expect("parse depot config");
                let depot =
                    coalesce_connectors::DepotConnector::new(depot_cfg).expect("depot");
                host_observe = Some(HostObserve::new(github.clone(), depot.clone()));
                if !dry_run {
                    host_runtime = Some(HostRuntime::new(github, depot));
                }
            }
            let out = rt
                .block_on(run_tick(
                    &store,
                    &host_view,
                    &RunOptions {
                        dry_run,
                        failure_fixture: failure_fixture.as_deref(),
                        failure_workspace: failure_workspace.as_deref(),
                        flake_redispatch,
                    },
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
        Commands::Replay {
            state_dir,
            failure_corpus,
        } => {
            if let Some(corpus) = failure_corpus {
                let report =
                    coalesce_runner::failure_replay::replay_failure_corpus(&corpus)
                        .expect("failure replay");
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
                if report.failed > 0 || report.no_fix_violations > 0 {
                    std::process::exit(1);
                }
            } else {
                let store = StateStore::new(&state_dir);
                let board = scoreboard_from_store(&store).expect("replay scoreboard");
                println!("{}", serde_json::to_string_pretty(&board).unwrap());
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

