//! Pytest node id comparison (`test_foo` vs `test_foo[param]`).

/// Strip a single trailing pytest parametrization suffix `[...]` if present.
pub fn pytest_base_id(node_id: &str) -> &str {
    let Some(open) = node_id.rfind('[') else {
        return node_id;
    };
    if node_id.ends_with(']') && open > node_id.rfind("::").unwrap_or(0) {
        &node_id[..open]
    } else {
        node_id
    }
}

pub fn pytest_node_ids_match(a: &str, b: &str) -> bool {
    a == b || pytest_base_id(a) == pytest_base_id(b)
}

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
}
