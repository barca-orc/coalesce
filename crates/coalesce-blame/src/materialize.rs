use crate::case::BatchBlameCase;
use coalesce_parser::ParseError;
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
    if let (Some(repo), Some(base)) = (
        case.materialize.git_repo.as_deref(),
        case.materialize.base_sha.as_deref(),
    ) {
        if materialize_from_git(
            repo,
            base,
            &case.arming_order,
            &case.materialize.pr_commits,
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

fn materialize_from_git(
    repo: &Path,
    base_sha: &str,
    arming_order: &[u64],
    pr_commits: &std::collections::HashMap<String, String>,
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
        if let Some(sha) = pr_commits.get(&pr.to_string()) {
            extract_commit_into(repo, sha, dest)?;
        }
    }
    Ok(())
}

fn extract_commit_into(repo: &Path, sha: &str, dest: &Path) -> Result<(), ParseError> {
    let out = Command::new("git")
        .args([
            "-C",
            repo.to_str().unwrap_or(""),
            "diff-tree",
            "--no-commit-id",
            "-r",
            "--name-only",
            "-M",
            sha,
        ])
        .output()
        .map_err(|e| ParseError::IoMessage(e.to_string()))?;
    if !out.status.success() {
        return Err(ParseError::IoMessage("git diff-tree".into()));
    }
    let names = String::from_utf8_lossy(&out.stdout);
    for rel in names.lines().filter(|l| !l.is_empty()) {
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
        let target = dest.join(rel);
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

pub fn file_to_pr_map(case: &BatchBlameCase) -> std::collections::BTreeMap<PathBuf, u64> {
    let mut map = std::collections::BTreeMap::new();
    for pr in &case.prs {
        for file in &pr.changed_files {
            map.insert(file.clone(), pr.number);
        }
    }
    map
}
