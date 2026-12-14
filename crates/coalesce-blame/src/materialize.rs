use crate::case::{BatchBlameCase, FileChange};
use crate::failure_paths::file_index_for_case;
use coalesce_parser::ParseError;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Copy `base/`, then each PR overlay in `arming_order` into `dest`.
/// When `case.materialize` names a git repo + SHAs, check out that tree instead of copied fixtures.
pub fn materialize_batch_tree(
    case_dir: &Path,
    case: &BatchBlameCase,
    dest: &Path,
) -> Result<(), ParseError> {
    if let (Some(repo_rel), Some(base)) = (
        case.materialize.git_repo.as_deref(),
        case.materialize.base_sha.as_deref(),
    ) {
        let repo = resolve_git_repo(case_dir, repo_rel);
        if materialize_from_git(
            &repo,
            base,
            &case.arming_order,
            &case.materialize.pr_commits,
            &case.materialize.pr_commit_sequences,
            dest,
        )
        .is_ok()
        {
            return Ok(());
        }
    }

    let base = case_dir.join("base");
    if !base.is_dir() {
        return Err(ParseError::IoMessage(format!(
            "missing base dir {}",
            base.display()
        )));
    }
    copy_dir_recursive(&base, dest)?;
    let pr_root = case_dir.join("prs");
    for pr_number in &case.arming_order {
        let overlay = pr_root.join(pr_number.to_string());
        if overlay.is_dir() {
            copy_dir_recursive(&overlay, dest)?;
        }
    }
    Ok(())
}

fn resolve_git_repo(case_dir: &Path, spec: &Path) -> PathBuf {
    if spec.is_absolute() {
        return spec.to_path_buf();
    }
    let as_str = spec.to_string_lossy();
    if let Some(rest) = as_str.strip_prefix("cases/") {
        if let Some((_case_id, tail)) = rest.split_once('/') {
            let candidate = case_dir.join(tail);
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    case_dir.join(spec)
}

fn materialize_from_git(
    repo: &Path,
    base_sha: &str,
    arming_order: &[u64],
    pr_commits: &std::collections::HashMap<String, String>,
    pr_commit_sequences: &std::collections::HashMap<String, Vec<String>>,
    dest: &Path,
) -> Result<(), ParseError> {
    if !repo.is_dir() {
        return Err(ParseError::IoMessage("git_repo not found".into()));
    }
    fs::create_dir_all(dest).map_err(|e| ParseError::IoMessage(e.to_string()))?;
    let archive = Command::new("git")
        .args([
            "-C",
            repo.to_str().unwrap_or("."),
            "archive",
            "--format=tar",
            base_sha,
        ])
        .output()
        .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    if !archive.status.success() {
        return Err(ParseError::IoMessage(format!(
            "git archive: {}",
            String::from_utf8_lossy(&archive.stderr)
        )));
    }
    let mut extract = Command::new("tar")
        .args(["-xf", "-"])
        .current_dir(dest)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    use std::io::Write;
    if let Some(mut stdin) = extract.stdin.take() {
        stdin
            .write_all(&archive.stdout)
            .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    }
    let status = extract
        .wait()
        .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    if !status.success() {
        return Err(ParseError::IoMessage("tar extract failed".into()));
    }
    for pr in arming_order {
        let key = pr.to_string();
        if let Some(seq) = pr_commit_sequences.get(&key) {
            for sha in seq {
                extract_commit_into(repo, sha, dest)?;
            }
        } else if let Some(head) = pr_commits.get(&key) {
            let commits = commit_range(repo, base_sha, head)?;
            for sha in &commits {
                extract_commit_into(repo, sha, dest)?;
            }
        }
    }
    Ok(())
}

fn commit_range(repo: &Path, base_sha: &str, head_sha: &str) -> Result<Vec<String>, ParseError> {
    let out = Command::new("git")
        .args([
            "-C",
            repo.to_str().unwrap_or("."),
            "rev-list",
            "--reverse",
            &format!("{base_sha}..{head_sha}"),
        ])
        .output()
        .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    if !out.status.success() {
        return Ok(vec![head_sha.to_string()]);
    }
    let shas: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    if shas.is_empty() {
        Ok(vec![head_sha.to_string()])
    } else {
        Ok(shas)
    }
}

fn extract_commit_into(repo: &Path, sha: &str, dest: &Path) -> Result<(), ParseError> {
    let out = Command::new("git")
        .args([
            "-C",
            repo.to_str().unwrap_or(""),
            "diff-tree",
            "--no-commit-id",
            "-r",
            "--name-status",
            sha,
        ])
        .output()
        .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    if !out.status.success() {
        return Err(ParseError::IoMessage("git diff-tree".into()));
    }
    let names = String::from_utf8_lossy(&out.stdout);
    for line in names.lines().filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        let status = cols.first().copied().unwrap_or("");
        let rel = if status.starts_with('R') && cols.len() >= 3 {
            cols[2].trim()
        } else {
            cols.get(1).copied().unwrap_or("").trim()
        };
        if rel.is_empty() {
            continue;
        }
        let target = dest.join(rel);
        if status.starts_with('D') {
            let _ = fs::remove_file(&target);
            continue;
        }
        let blob = Command::new("git")
            .args([
                "-C",
                repo.to_str().unwrap_or(""),
                "show",
                &format!("{sha}:{rel}"),
            ])
            .output()
            .map_err(|e| ParseError::IoMessage(e.to_string()))?;
        if !blob.status.success() {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        }
        fs::write(&target, &blob.stdout).map_err(|e| ParseError::IoMessage(e.to_string()))?;
    }
    Ok(())
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<(), ParseError> {
    for entry in walkdir::WalkDir::new(from)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let rel = entry
            .path()
            .strip_prefix(from)
            .map_err(|e| ParseError::IoMessage(e.to_string()))?;
        let target = to.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| ParseError::IoMessage(e.to_string()))?;
            }
            fs::copy(entry.path(), &target).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        }
    }
    Ok(())
}

/// Fill fixture-only fields: files on the base tree and code lines each PR changed.
pub fn prepare_fixture_case(case_dir: &Path, case: &mut BatchBlameCase) {
    case.base_fixture_files = base_fixture_files(case_dir);
    case.file_changes = file_changes(case_dir, case);
    mark_tests_absent_on_target(case_dir, case);
}

/// Files on the target tree: `base/`, or the git base commit.
fn target_tree_files(case_dir: &Path, case: &BatchBlameCase) -> BTreeSet<PathBuf> {
    if !case.base_fixture_files.is_empty() {
        return case.base_fixture_files.clone();
    }
    let (Some(repo), Some(base)) = (
        case.materialize.git_repo.as_deref(),
        case.materialize.base_sha.as_deref(),
    ) else {
        return BTreeSet::new();
    };
    let repo = resolve_git_repo(case_dir, repo);
    let Some(out) = repo.to_str().and_then(|r| {
        Command::new("git")
            .args(["-C", r, "ls-tree", "-r", "--name-only", base])
            .output()
            .ok()
    }) else {
        return BTreeSet::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn is_test_file_name(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let code = matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("py" | "ts" | "tsx" | "mts" | "js" | "mjs" | "rs")
    );
    code && (name.starts_with("test_")
        || name.ends_with("_test.py")
        || name.contains(".test.")
        || name.contains(".spec."))
}

/// A failing test the batch adds cannot have a target result. It is absent only when its
/// name is a test file, no file on the target ends with that path (pytest may print it
/// below a project folder), and a PR in the batch adds a file that does. A job name such as
/// `unit (shard 1/4)` is never a test file.
fn mark_tests_absent_on_target(case_dir: &Path, case: &mut BatchBlameCase) {
    let tree = target_tree_files(case_dir, case);
    if tree.is_empty() {
        return;
    }
    let added: Vec<&PathBuf> = case
        .prs
        .iter()
        .flat_map(|pr| pr.changed_files.iter())
        .filter(|f| !tree.contains(*f))
        .collect();
    for failed in case.observed.batch_failed.clone() {
        let reference = coalesce_parser::parse_failure_reference(&failed);
        let Some(file) = coalesce_parser::failure_entry_file(&reference) else {
            continue;
        };
        let on_target = tree.iter().any(|t| t.ends_with(file));
        let batch_adds = added.iter().any(|a| a.ends_with(file));
        if is_test_file_name(file)
            && !on_target
            && batch_adds
            && !case.observed.target_absent.contains(&failed)
        {
            case.observed.target_absent.push(failed);
        }
    }
}

fn code_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("//"))
        .collect()
}

/// Name a code line defines, if any: `X = `, `X: T = `, `def X`, `class X`, `fn X`,
/// `function X`, `const X`, `let X` (with `export`/`pub`/`async` stripped).
fn defined_name(line: &str) -> Option<&str> {
    let mut l = line;
    for prefix in ["export ", "pub ", "async ", "default "] {
        l = l.strip_prefix(prefix).unwrap_or(l);
    }
    let ident_end = |r: &str| {
        r.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(r.len())
    };
    for kw in [
        "def ",
        "class ",
        "fn ",
        "function ",
        "const ",
        "let ",
        "var ",
    ] {
        if let Some(r) = l.strip_prefix(kw) {
            let end = ident_end(r);
            return (end > 0).then(|| &r[..end]);
        }
    }
    let end = ident_end(l);
    let rest = l[end..].trim_start();
    let assigns = rest.starts_with('=') && !rest.starts_with("==")
        || rest.starts_with(':') && rest.contains('=') && !rest.contains("==");
    (end > 0
        && l.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && assigns)
        .then(|| &l[..end])
}

/// What changed between two versions, as multisets of code lines (moves count zero).
fn file_change(before: &str, after: &str) -> FileChange {
    let mut counts: BTreeMap<&str, i64> = BTreeMap::new();
    for l in code_lines(before) {
        *counts.entry(l).or_default() += 1;
    }
    for l in code_lines(after) {
        *counts.entry(l).or_default() -= 1;
    }
    let mut change = FileChange::default();
    for (line, n) in counts.into_iter().filter(|(_, n)| *n != 0) {
        change.code_lines += n.unsigned_abs() as usize;
        match defined_name(line) {
            Some(name) => {
                change.names.insert(name.to_string());
            }
            None => change.body_edit = true,
        }
    }
    change
}

/// Recover changed lines and symbols from host-provided unified diff hunks.
pub fn file_change_from_patch(patch: &str) -> Option<FileChange> {
    let (_, hunks) = patch.split_once("@@ ")?;
    let mut before = String::new();
    let mut after = String::new();
    for line in hunks.lines().skip(1) {
        if let Some(code) = line.strip_prefix('-') {
            before.push_str(code);
            before.push('\n');
        } else if let Some(code) = line.strip_prefix('+') {
            after.push_str(code);
            after.push('\n');
        }
    }
    Some(file_change(&before, &after))
}

fn git_show(repo: &Path, sha: &str, rel: &Path) -> Option<String> {
    let out = Command::new("git")
        .args([
            "-C",
            repo.to_str()?,
            "show",
            &format!("{sha}:{}", rel.display()),
        ])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What each PR changed per file, from `base/` + `prs/<n>/` or from the git commits.
/// Files whose versions cannot be read are left out (unknown, not unchanged).
pub fn file_changes(
    case_dir: &Path,
    case: &BatchBlameCase,
) -> BTreeMap<u64, BTreeMap<PathBuf, FileChange>> {
    let git = match (
        case.materialize.git_repo.as_deref(),
        case.materialize.base_sha.as_deref(),
    ) {
        (Some(repo), Some(base)) => Some((resolve_git_repo(case_dir, repo), base.to_string())),
        _ => None,
    };
    let mut out = BTreeMap::new();
    for pr in &case.prs {
        let key = pr.number.to_string();
        let mut files = BTreeMap::new();
        for rel in &pr.changed_files {
            let versions = match &git {
                Some((repo, base)) => {
                    let head = case
                        .materialize
                        .pr_commit_sequences
                        .get(&key)
                        .and_then(|s| s.last())
                        .or_else(|| case.materialize.pr_commits.get(&key));
                    head.map(|head| {
                        (
                            git_show(repo, base, rel).unwrap_or_default(),
                            git_show(repo, head, rel).unwrap_or_default(),
                        )
                    })
                }
                None => {
                    let after = case_dir.join("prs").join(&key).join(rel);
                    after.is_file().then(|| {
                        (
                            fs::read_to_string(case_dir.join("base").join(rel)).unwrap_or_default(),
                            fs::read_to_string(after).unwrap_or_default(),
                        )
                    })
                }
            };
            if let Some((before, after)) = versions {
                files.insert(rel.clone(), file_change(&before, &after));
            }
        }
        if !files.is_empty() {
            out.insert(pr.number, files);
        }
    }
    out
}

pub fn base_fixture_files(case_dir: &Path) -> BTreeSet<PathBuf> {
    let base = case_dir.join("base");
    if !base.is_dir() {
        return BTreeSet::new();
    }
    file_index_for_case(&base).into_keys().collect()
}

pub fn file_to_pr_map(case: &BatchBlameCase) -> std::collections::BTreeMap<PathBuf, u64> {
    let mut map = std::collections::BTreeMap::new();
    for pr in &case.prs {
        for file in &pr.changed_files {
            map.insert(file.clone(), pr.number);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case::{ObservedFailures, PullRequestMeta};

    #[test]
    fn patch_extracts_code_changes_and_symbols_across_hunks() {
        let patch = "@@ -1,2 +1,2 @@\n-def old():\n+def new():\n context\n@@ -10 +10 @@\n-# old comment\n+# new comment";
        let change = file_change_from_patch(patch).unwrap();
        assert_eq!(change.code_lines, 2);
        assert_eq!(change.names, ["new".to_owned(), "old".to_owned()].into());
        assert!(!change.body_edit);
        assert!(file_change_from_patch("binary file").is_none());
    }

    fn case_with(failed: &str, pr_files: &[&str]) -> BatchBlameCase {
        BatchBlameCase {
            id: "t".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![1],
            prs: vec![PullRequestMeta {
                number: 1,
                title: String::new(),
                changed_files: pr_files.iter().map(PathBuf::from).collect(),
            }],
            observed: ObservedFailures {
                batch_failed: vec![failed.into()],
                ..Default::default()
            },
            materialize: Default::default(),
            base_fixture_files: [
                "app/tests/test_x.py",
                "app/src/x.py",
                ".github/workflows/ci.yml",
            ]
            .iter()
            .map(PathBuf::from)
            .collect(),
            file_changes: Default::default(),
        }
    }

    #[test]
    fn absent_only_for_a_test_file_the_batch_adds() {
        let dir = Path::new("/nonexistent");
        let mut job = case_with("unit (shard 1/4)", &[".github/workflows/ci.yml"]);
        mark_tests_absent_on_target(dir, &mut job);
        assert!(
            job.observed.target_absent.is_empty(),
            "a job name is not a test"
        );
        let mut below = case_with("tests/test_x.py::test_a", &["app/src/x.py"]);
        mark_tests_absent_on_target(dir, &mut below);
        assert!(
            below.observed.target_absent.is_empty(),
            "on the target below a folder"
        );
        let mut added = case_with("tests/test_new.py::test_a", &["app/tests/test_new.py"]);
        mark_tests_absent_on_target(dir, &mut added);
        assert_eq!(
            added.observed.target_absent,
            vec!["tests/test_new.py::test_a"]
        );
    }

    #[test]
    fn comment_only_and_moved_lines_count_zero() {
        assert_eq!(
            file_change("A = 1\nB = 2\n", "# note\nB = 2\nA = 1\n"),
            FileChange::default()
        );
        let c = file_change("A = 1\n", "A = 2\nMAX_NET = 10_000\n");
        assert_eq!(c.code_lines, 3);
        assert_eq!(
            c.names,
            ["A", "MAX_NET"].iter().map(|s| s.to_string()).collect()
        );
        assert!(!c.body_edit);
        assert!(file_change("def f():\n    return 1\n", "def f():\n    return 2\n").body_edit);
    }
}
