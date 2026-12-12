//! CLI entrypoint. Production deployments will run this (or embed the engine) behind
//! a webhook receiver.

use clap::{Parser, Subcommand};
use coalesce_engine::{Engine, EngineConfig, EngineEvent, PullRequestId};
use coalesce_parser::{ParserRegistry, WorkspaceRoot};
use coalesce_parser_python::PythonParser;
use coalesce_parser_rust::RustParser;
use coalesce_parser_typescript::TypeScriptParser;
use coalesce_runner::{host_sync, replay, run_loop, state_store};
use host_sync::sync_github_host;
use replay::scoreboard_from_store;
use run_loop::{run_tick, RunOptions};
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
        #[arg(long)]
        host: PathBuf,
        #[arg(long)]
        failure_fixture: Option<PathBuf>,
        #[arg(long, default_value_t = true)]
        dry_run: bool,
    },
    /// Summarize journal.jsonl from prior `coalesce run` ticks (classify / decide counts).
    Replay {
        #[arg(long, default_value = ".coalesce")]
        state_dir: PathBuf,
    },
    /// Write `.coalesce/host.json` from GitHub (tip + armed PRs).
    SyncHost {
        #[arg(long, default_value = ".coalesce")]
        state_dir: PathBuf,
        #[arg(long)]
        github_config: PathBuf,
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
            failure_fixture,
            dry_run,
        } => {
            let store = StateStore::new(&state_dir);
            let host_view = load_host_file(&host).expect("read host view");
            let out = run_tick(
                &store,
                &host_view,
                &RunOptions {
                    dry_run,
                    failure_fixture: failure_fixture.as_deref(),
                },
            )
            .expect("run tick");
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "commands_seen": out.command_count,
                    "decisions": out.decisions.len(),
                }))
                .unwrap()
            );
        }
        Commands::Replay { state_dir } => {
            let store = StateStore::new(&state_dir);
            let board = scoreboard_from_store(&store).expect("replay scoreboard");
            println!("{}", serde_json::to_string_pretty(&board).unwrap());
        }
        Commands::SyncHost {
            state_dir,
            github_config,
        } => {
            let rt = tokio::runtime::Runtime::new().expect("tokio");
            let store = StateStore::new(&state_dir);
            rt.block_on(sync_github_host(&store, &github_config))
                .expect("sync host from GitHub");
            println!("wrote {}", store.host_path().display());
        }
    }
}

fn default_registry() -> ParserRegistry {
    let mut registry = ParserRegistry::new();
    registry.register(Box::new(RustParser));
    registry.register(Box::new(PythonParser));
    registry.register(Box::new(TypeScriptParser));
    registry
}
