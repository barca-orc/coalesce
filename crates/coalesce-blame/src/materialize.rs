use crate::case::BatchBlameCase;
use coalesce_parser::ParseError;
use std::fs;
use std::path::{Path, PathBuf};

/// Copy `base/`, then each PR overlay in `arming_order` into `dest`.
pub fn materialize_batch_tree(
    case_dir: &Path,
    case: &BatchBlameCase,
    dest: &Path,
) -> Result<(), ParseError> {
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
