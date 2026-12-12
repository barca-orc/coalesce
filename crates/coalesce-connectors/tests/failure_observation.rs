use coalesce_connectors::depot::JobStatus;
use coalesce_connectors::{observed_from_depot_jobs, observed_with_retry_pass};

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
fn log_flaky_substring_does_not_mark_flake() {
    let jobs = vec![JobStatus {
        job_id: "j1".into(),
        job_key: "unit".into(),
        job_display_name: "unit".into(),
        status: "failed".into(),
    }];
    let obs = observed_from_depot_jobs(&jobs, "this test is flaky sometimes FAILED tests/a.py::x");
    assert_eq!(obs.deterministic, Some(true));
}

#[test]
fn redispatch_pass_marks_non_deterministic() {
    let jobs = vec![JobStatus {
        job_id: "j1".into(),
        job_key: "unit".into(),
        job_display_name: "unit".into(),
        status: "failed".into(),
    }];
    let first = observed_from_depot_jobs(&jobs, "FAILED tests/a.py::x");
    let obs = observed_with_retry_pass(first);
    assert_eq!(obs.deterministic, Some(false));
}
