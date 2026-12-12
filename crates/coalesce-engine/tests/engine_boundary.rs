//! Design axis: engine crate stays pure (no host I/O deps).

#[test]
fn engine_manifest_has_no_async_or_http_stack() {
    let manifest = include_str!("../Cargo.toml");
    for forbidden in ["tokio", "reqwest", "hyper", "ureq"] {
        assert!(
            !manifest.contains(forbidden),
            "coalesce-engine must not depend on {forbidden}"
        );
    }
}
