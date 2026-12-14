//! Structured digest of **already-fetched** CI stdout/stderr (no network).

use crate::ci_failure::{parse_failure_reference, scan_ci_log, FailureReference, LogLocation};
use std::borrow::Cow;

/// Parsed view of a CI log blob. Acquisition (Depot, `gh run view`, etc.) stays in effects ports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CiLogDigest {
    /// `FAILED …` pytest / test file lines.
    pub primary_failures: Vec<FailureReference>,
    /// File paths (and optional line:col) seen in tracebacks and summaries.
    pub locations: Vec<LogLocation>,
}

/// A pytest id from the text after `FAILED `/`ERROR `: up to the `]` that closes its
/// parameters (which may hold spaces and nested brackets), else up to ` - ` or the end.
fn pytest_id(rest: &str) -> &str {
    let rest = rest.trim();
    if let Some(open) = rest.find('[') {
        if !rest[..open].contains(' ') {
            let mut depth = 0usize;
            for (i, c) in rest.char_indices().skip_while(|(i, _)| *i < open) {
                match c {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            return &rest[..=i];
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let end = rest.find(" - ").unwrap_or(rest.len());
    rest[..end].split_whitespace().next().unwrap_or("")
}

/// Remove ANSI escape sequences (colours, cursor moves) that test runners print on a TTY.
pub fn strip_ansi(text: &str) -> Cow<'_, str> {
    if !text.contains('\u{1b}') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                // CSI: parameters, then one final byte in '@'..='~'.
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                // OSC: up to BEL or ESC '\\'.
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next_if(|c| *c != '\n');
            }
        }
    }
    Cow::Owned(out)
}

fn is_test_file(path: &str) -> bool {
    [".test.", ".spec."].iter().any(|m| path.contains(m))
        || path
            .rsplit('/')
            .next()
            .is_some_and(|n| n.starts_with("test_"))
}

/// Strip a recognized CI timestamp and pytest worker prefix from a log line.
pub fn strip_ci_prefix(line: &str) -> &str {
    let mut line = line;
    if let Some((prefix, rest)) = line.split_once([' ', '\t']) {
        let stamp = prefix.trim_matches(['[', ']']);
        let time = if let Some((date, time)) = stamp.split_once('T') {
            let date = date.as_bytes();
            if date.len() == 10
                && date[4] == b'-'
                && date[7] == b'-'
                && [0, 1, 2, 3, 5, 6, 8, 9]
                    .iter()
                    .all(|&i| date[i].is_ascii_digit())
            {
                time
            } else {
                ""
            }
        } else {
            stamp
        }
        .as_bytes();
        if time.get(2) == Some(&b':')
            && time.get(5) == Some(&b':')
            && [0, 1, 3, 4, 6, 7]
                .iter()
                .all(|&i| time.get(i).is_some_and(u8::is_ascii_digit))
        {
            line = rest;
        }
    }

    if let Some((worker, rest)) = line
        .strip_prefix("[gw")
        .and_then(|text| text.split_once(']'))
    {
        if !worker.is_empty() && worker.bytes().all(|c| c.is_ascii_digit()) {
            line = rest.trim_start();
            if let Some((progress, remaining)) = line
                .strip_prefix('[')
                .and_then(|text| text.split_once("%]"))
            {
                if progress
                    .trim()
                    .parse::<u8>()
                    .is_ok_and(|number| number <= 100)
                {
                    line = remaining.trim_start();
                }
            }
        }
    }
    line
}

/// Vitest summary line ` FAIL  [project] tests/a.test.ts > suite > name`.
fn vitest_failure(line: &str) -> Option<String> {
    let mut rest = line
        .strip_prefix(' ')
        .unwrap_or(line)
        .strip_prefix("FAIL ")?
        .trim_start();
    let mut project = None;
    if let Some((tag, tail)) = rest
        .strip_prefix('[')
        .and_then(|tag| tag.split_once(']'))
        .or_else(|| rest.strip_prefix('|').and_then(|tag| tag.split_once('|')))
    {
        rest = tail.trim_start();
        project = Some(tag.trim());
    }
    let (path, selector) = rest
        .split_once(" > ")
        .map_or((rest, None), |(path, name)| (path, Some(name.trim())));
    let path = path.trim();
    if !is_test_file(path) {
        return None;
    }
    Some(match (selector.filter(|name| !name.is_empty()), project) {
        (Some(name), Some(tag)) => format!("{path} > [{tag}] {name}"),
        (Some(name), None) => format!("{path} > {name}"),
        (None, _) => path.to_owned(),
    })
}

/// Parse free-form CI output into failures and file locations.
///
/// Summary lines start in column 0 (pytest) or column 1 (Vitest); an indented `FAILED` line
/// printed by a test is output, not a failure.
pub fn digest_ci_log(text: &str) -> CiLogDigest {
    let cleaned = strip_ansi(text);
    let text = cleaned.as_ref();
    let mut primary_failures = Vec::new();
    let mut seen_nodes = std::collections::BTreeSet::new();
    let mut add = |node: &str| {
        if !node.is_empty() && seen_nodes.insert(node.to_string()) {
            primary_failures.push(parse_failure_reference(node));
        }
    };
    for line in text.lines().map(strip_ci_prefix) {
        if let Some(rest) = line.strip_prefix("FAILED ") {
            add(pytest_id(rest));
        } else if let Some(rest) = line.strip_prefix("ERROR ") {
            add(pytest_id(rest));
        } else if let Some(test) = vitest_failure(line) {
            add(&test);
        }
    }
    let locations = scan_ci_log(text);
    CiLogDigest {
        primary_failures,
        locations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_collects_failed_and_traceback() {
        let log = r"
FAILED tests/test_close_once.py::test_closed_once - AssertionError
tests/test_close_once.py:9: AssertionError
shop/orders.py:4: TypeError
";
        let d = digest_ci_log(log);
        assert_eq!(d.primary_failures.len(), 1);
        assert!(d.locations.iter().any(|l| l.path.ends_with("orders.py")));
    }

    fn ids(log: &str) -> Vec<String> {
        digest_ci_log(log)
            .primary_failures
            .iter()
            .map(crate::failure_reference_id)
            .collect()
    }

    #[test]
    fn vitest_fail_lines_name_the_test_case() {
        let log = " FAIL  tests/total.test.ts > total > adds tax\nsrc/rates.ts:3:7\n";
        assert_eq!(ids(log), vec!["tests/total.test.ts > total > adds tax"]);
    }

    #[test]
    fn pytest_ids_with_spaces_in_parameters_are_kept_whole() {
        let log = "FAILED tests/test_a.py::test_x[big order] - AssertionError: no\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::test_x[big order]"]);
        let log = "FAILED tests/test_a.py::test_y - assert 1 == 2\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::test_y"]);
    }

    #[test]
    fn colour_codes_do_not_hide_vitest_failures() {
        let log = "\u{1b}[31m\u{1b}[1m FAIL \u{1b}[22m\u{1b}[39m tests/total.test.ts\u{1b}[2m > \u{1b}[22mtotal > adds\n";
        assert_eq!(ids(log), vec!["tests/total.test.ts > total > adds"]);
        let log = "\u{1b}[31mFAILED\u{1b}[0m tests/test_a.py::test_y - assert 0\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::test_y"]);
    }

    #[test]
    fn pytest_ids_with_nested_brackets_are_kept_whole() {
        let log = "FAILED tests/test_a.py::test_x[rows[0]-big order] - AssertionError\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::test_x[rows[0]-big order]"]);
    }

    #[test]
    fn known_ci_prefixes_preserve_real_failures_and_output_indentation() {
        let log = concat!(
            "2026-12-14T05:00:00.123Z \u{1b}[31mFAIL [unit] tests/one.test.ts > checks\u{1b}[0m\n",
            "[05:00:01] [gw2] [ 50%] FAILED tests/test_a.py::test_x[rows[0] big order] - AssertionError\n",
            "2026-12-14T05:00:02Z     FAILED tests/test_b.py::printed_by_a_test\n",
            " FAIL |browser| tests/two.spec.ts > checks\n",
        );
        assert_eq!(
            ids(log),
            vec![
                "tests/one.test.ts > [unit] checks",
                "tests/test_a.py::test_x[rows[0] big order]",
                "tests/two.spec.ts > [browser] checks",
            ]
        );
    }

    #[test]
    fn indented_failed_lines_are_test_output() {
        let log = "    FAILED tests/test_b.py::printed_by_a_test\nFAILED tests/test_a.py::real\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::real"]);
    }
}
