//! Opt-in live Depot API test (`DEPOT_LIVE=1` + config path env). Same as `coalesce depot-smoke`.

use coalesce_runner::depot_smoke::run_depot_smoke;
use std::env;
use std::path::PathBuf;

#[tokio::test]
#[ignore = "requires DEPOT_LIVE=1, DEPOT_SMOKE_CONFIG, DEPOT_SMOKE_GIT_REF"]
async fn depot_live_dispatch_poll_jobs_log() {
    if env::var("DEPOT_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let cfg_path = env::var("DEPOT_SMOKE_CONFIG").expect("DEPOT_SMOKE_CONFIG");
    let git_ref = env::var("DEPOT_SMOKE_GIT_REF").expect("DEPOT_SMOKE_GIT_REF");
    run_depot_smoke(
        PathBuf::from(cfg_path).as_path(),
        &git_ref,
        0,
        std::time::Duration::from_secs(900),
    )
    .await
    .expect("depot live smoke");
}
