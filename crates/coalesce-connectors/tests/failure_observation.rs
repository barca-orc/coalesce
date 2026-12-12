use coalesce_connectors::depot::JobStatus;
use coalesce_connectors::observed_from_depot_jobs;

#[test]
fn depot_jobs_map_to_batch_failed_signals() {
    let jobs = vec![
        JobStatus {
            job_id: "j1".into(),
            job_key: "pytest".into(),
            job_display_name: "unit".into(),
            status: "failed".into(),
        },
        JobStatus {
            job_id: "j2".into(),
            job_key: "lint".into(),
            job_display_name: "lint".into(),
            status: "finished".into(),
        },
    ];
    let obs = observed_from_depot_jobs(&jobs, "FAILED tests/foo.py");
    assert_eq!(obs.batch_failed, vec!["unit".to_string()]);
    assert!(obs.log_excerpt.contains("FAILED"));
}