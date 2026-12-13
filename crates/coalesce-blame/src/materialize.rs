use crate::case::BatchBlameCase;
use crate::failure_paths::file_index_for_case;
use coalesce_parser::ParseError;
use std::collections::BTreeSet;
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
