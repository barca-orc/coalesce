//! Pytest node id comparison (`test_foo` vs `test_foo[param]`).

pub use coalesce_parser::pytest_node_ids_match;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn param_suffix_ignored() {
        assert!(pytest_node_ids_match(
            "tests/test_limits.py::test_low_is_below_high",
            "tests/test_limits.py::test_low_is_below_high[brackish]"
        ));
    }

    #[test]
    fn distinct_params_do_not_match() {
        assert!(!pytest_node_ids_match(
            "tests/x.py::test_x[a]",
            "tests/x.py::test_x[b]"
        ));
    }
}
