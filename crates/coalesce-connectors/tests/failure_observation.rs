use coalesce_connectors::depot::JobStatus;
use coalesce_connectors::observed_from_depot_jobs;

#[test]
fn depot_jobs_prefer_log_test_ids_over_job_names() {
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
    let obs = observed_from_depot_jobs(&jobs, "FAILED tests/foo.py::test_bar");
    assert_eq!(obs.batch_failed, vec!["tests/foo.py::test_bar".to_string()]);
    assert!(obs.develop_failed.is_empty());
    assert_eq!(obs.deterministic, Some(true));
    assert!(obs.log_excerpt.contains("FAILED"));
}

#[test]
fn retry_pass_marks_non_deterministic() {
    let jobs = vec![
        JobStatus {
            job_id: "j1".into(),
            job_key: "unit".into(),
            job_display_name: "unit".into(),
            status: "failed".into(),
        },
        JobStatus {
            job_id: "j2".into(),
            job_key: "unit-retry".into(),
            job_display_name: "unit retry".into(),
            status: "passed".into(),
        },
    ];
    let log = "FAILED tests/a.py::x";
    let obs = observed_from_depot_jobs(&jobs, log);
    assert_eq!(obs.deterministic, Some(false));
    assert_eq!(obs.batch_failed, vec!["tests/a.py::x".to_string()]);
}

#[test]
fn develop_job_failure_surfaces_red_base() {
    let jobs = vec![
        JobStatus {
            job_id: "j0".into(),
            job_key: "develop".into(),
            job_display_name: "develop branch".into(),
            status: "failed".into(),
        },
        JobStatus {
            job_id: "j1".into(),
            job_key: "batch".into(),
            job_display_name: "batch ci".into(),
            status: "failed".into(),
        },
    ];
    let obs = observed_from_depot_jobs(&jobs, "FAILED tests/on_tip.py::red");
    assert_eq!(obs.batch_failed, vec!["tests/on_tip.py::red".to_string()]);
    assert_eq!(obs.develop_failed, vec!["tests/on_tip.py::red".to_string()]);
}