//! Quoted path literals in reachable sources: files a test may read from disk without importing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Files a failing test can see without an import edge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskReads {
    /// Existing files or directories named by literals; any change under them matters.
    pub paths: BTreeSet<PathBuf>,
    /// Glob patterns (workspace-relative) whose parent directory exists; adding a match matters.
    pub globs: BTreeSet<PathBuf>,
}

impl DiskReads {
    /// True when changing `changed` can alter what the test reads from disk.
    ///
    /// `base_files` lists files known to exist before the batch. When it is empty nothing is
    /// known, so any glob match may be a new file and counts.
    pub fn affected_by(&self, changed: &Path, base_files: &BTreeSet<PathBuf>) -> bool {
        if self.paths.iter().any(|p| changed.starts_with(p)) {
            return true;
        }
        let may_be_new = base_files.is_empty() || !base_files.contains(changed);
        may_be_new && self.globs.iter().any(|g| glob_matches(g, changed))
    }
}

/// Disk reads named by string literals in `files`.
///
/// A literal counts only when it looks like a path (contains `/` or has an extension) and
/// resolves from the workspace root or from the directory of the file that contains it.
/// Bare words such as `'inventory'` never count.
pub fn disk_reads_named_in(workspace: &Path, files: &BTreeSet<PathBuf>) -> DiskReads {
    let mut out = DiskReads::default();
    let mut tree: Option<Vec<PathBuf>> = None;
    for rel in files.iter().filter(|f| is_code(f)) {
        let Ok(source) = std::fs::read_to_string(workspace.join(rel)) else {
            continue;
        };
        let dir = rel.parent().unwrap_or(Path::new(""));
        for literal in quoted_literals(&source) {
            if let Some(module) = python_module_named(workspace, dir, literal) {
                out.paths.insert(module);
                continue;
            }
            if !looks_like_path(literal) {
                continue;
            }
            let literal = literal.trim_start_matches("./");
            let mut resolved = false;
            for candidate in [PathBuf::from(literal), dir.join(literal)] {
                let candidate = coalesce_parser::normalize_path(&candidate);
                if candidate.as_os_str().is_empty() || candidate.starts_with("..") {
                    continue;
                }
                if literal.contains('*') {
                    let parent = glob_fixed_prefix(&candidate);
                    if workspace.join(&parent).is_dir() {
                        out.globs.insert(candidate);
                        resolved = true;
                    }
                } else if workspace.join(&candidate).exists() {
                    out.paths.insert(candidate);
                    resolved = true;
                }
            }
            if !resolved && !literal.contains('*') {
                // Joined at run time (`base / 'docs' / 'x.md'`): match by trailing segments.
                let suffix = coalesce_parser::normalize_path(Path::new(literal));
                let tree = tree.get_or_insert_with(|| tree_files(workspace));
                out.paths
                    .extend(tree.iter().filter(|f| f.ends_with(&suffix)).cloned());
            }
        }
    }
    out
}

fn tree_files(workspace: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(workspace)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || !(name.starts_with('.') || name == "node_modules")
        })
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.path().strip_prefix(workspace).ok().map(Path::to_path_buf))
        .collect()
}

/// Only code runs what it names; a data file that lists paths does not.
fn is_code(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("py" | "ts" | "tsx" | "mts" | "js" | "mjs" | "cjs" | "rs" | "sh")
    )
}

fn is_dotted_identifiers(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|part| {
            part.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// A Python module named by a string: `'support.orders'` (a plugin list, `import_module`)
/// resolves to its file; a prefix completed at run time (`'handlers.'`, `f'handlers.{kind}'`)
/// resolves to the package folder, since any module in it may load.
fn python_module_named(workspace: &Path, dir: &Path, literal: &str) -> Option<PathBuf> {
    let fixed = literal.split('{').next().unwrap_or(literal);
    let (dotted, prefix_only) = match fixed.strip_suffix('.') {
        Some(stem) => (stem, true),
        None if fixed.len() == literal.len() && fixed.contains('.') => (fixed, false),
        None => return None,
    };
    if !is_dotted_identifiers(dotted) {
        return None;
    }
    let rel = PathBuf::from(dotted.replace('.', "/"));
    let candidates: Vec<PathBuf> = if prefix_only {
        vec![rel]
    } else {
        vec![rel.with_extension("py"), rel.join("__init__.py")]
    };
    dir.ancestors().find_map(|base| {
        candidates.iter().find_map(|c| {
            let found = coalesce_parser::normalize_path(&base.join(c));
            let hit = if prefix_only {
                workspace.join(&found).is_dir()
            } else {
                workspace.join(&found).is_file()
            };
            hit.then_some(found)
        })
    })
}

fn looks_like_path(literal: &str) -> bool {
    if literal.is_empty() || literal.len() > 200 || literal.contains("://") {
        return false;
    }
    let path_chars = literal
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '*'));
    if !path_chars || literal.chars().all(|c| matches!(c, '.' | '/' | '*')) {
        return false;
    }
    literal.contains('/') || Path::new(literal).extension().is_some()
}

/// Leading path segments before the first segment containing `*`.
fn glob_fixed_prefix(pattern: &Path) -> PathBuf {
    pattern
        .components()
        .take_while(|c| !c.as_os_str().to_string_lossy().contains('*'))
        .collect()
}

fn glob_matches(pattern: &Path, path: &Path) -> bool {
    let pat: Vec<String> = pattern
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let segs: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    match_segments(&pat, &segs)
}

fn match_segments(pat: &[String], segs: &[String]) -> bool {
    match pat.split_first() {
        None => segs.is_empty(),
        Some((head, rest)) if head == "**" => {
            (0..=segs.len()).any(|skip| match_segments(rest, &segs[skip..]))
        }
        Some((head, rest)) => segs
            .split_first()
            .is_some_and(|(s, tail)| wildcard_match(head, s) && match_segments(rest, tail)),
    }
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !text.starts_with(first) || !text[first.len()..].ends_with(last) {
        return false;
    }
    let mut rest = &text[first.len()..text.len() - last.len()];
    for middle in &parts[1..parts.len() - 1] {
        match rest.find(middle) {
            Some(at) => rest = &rest[at + middle.len()..],
            None => return false,
        }
    }
    true
}

fn quoted_literals(source: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if matches!(quote, b'\'' | b'"' | b'`') {
            if let Some(len) = source[i + 1..].find(|c: char| c as u32 == quote as u32 || c == '\n')
            {
                let end = i + 1 + len;
                if bytes.get(end) == Some(&quote) {
                    out.push(&source[i + 1..end]);
                    i = end + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn files(paths: &[&str]) -> BTreeSet<PathBuf> {
        paths.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn directory_literal_resolves_from_root() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/pages")).unwrap();
        std::fs::create_dir_all(dir.path().join("tests")).unwrap();
        std::fs::write(
            dir.path().join("tests/pins.test.ts"),
            "const d = readdirSync('src/pages');\n",
        )
        .unwrap();
        let reads = disk_reads_named_in(dir.path(), &files(&["tests/pins.test.ts"]));
        assert_eq!(reads.paths, files(&["src/pages"]));
        assert!(reads.affected_by(Path::new("src/pages/roles.ts"), &BTreeSet::new()));
    }

    #[test]
    fn glob_relative_to_the_test_keeps_new_files_only_when_base_is_known() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("tests")).unwrap();
        std::fs::write(
            dir.path().join("tests/test_manifest.py"),
            "found = HERE.glob('test_*.py')\n",
        )
        .unwrap();
        let reads = disk_reads_named_in(dir.path(), &files(&["tests/test_manifest.py"]));
        assert!(reads.globs.contains(Path::new("tests/test_*.py")));
        let base = files(&["tests/test_shipping.py"]);
        assert!(reads.affected_by(Path::new("tests/test_refunds.py"), &base));
        assert!(!reads.affected_by(Path::new("tests/test_shipping.py"), &base));
        assert!(reads.affected_by(Path::new("tests/test_shipping.py"), &BTreeSet::new()));
        assert!(!reads.affected_by(Path::new("shop/refunds.py"), &BTreeSet::new()));
    }

    #[test]
    fn bare_words_and_missing_paths_do_not_count() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("warehouse")).unwrap();
        std::fs::write(dir.path().join("warehouse/inventory.py"), "").unwrap();
        std::fs::write(
            dir.path().join("menu.py"),
            "X = ('inventory', 'stock')\nY = 'no/such/dir'\n",
        )
        .unwrap();
        let reads = disk_reads_named_in(dir.path(), &files(&["menu.py"]));
        assert_eq!(reads, DiskReads::default());
    }

    #[test]
    fn literal_joined_at_run_time_matches_by_suffix() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::create_dir_all(dir.path().join("tests")).unwrap();
        std::fs::write(dir.path().join("docs/states.md"), "").unwrap();
        std::fs::write(
            dir.path().join("tests/test_doc.py"),
            "DOC = Path(__file__).parent.parent / 'docs' / 'states.md'\n",
        )
        .unwrap();
        let reads = disk_reads_named_in(dir.path(), &files(&["tests/test_doc.py"]));
        assert_eq!(reads.paths, files(&["docs/states.md"]));
    }

    #[test]
    fn dotted_module_names_and_run_time_prefixes() {
        let dir = tempdir().unwrap();
        for f in ["support/orders.py", "handlers/refund.py", "time_utils.py"] {
            let path = dir.path().join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        std::fs::write(
            dir.path().join("conftest.py"),
            "pytest_plugins = ['support.orders']\nm = import_module(f'handlers.{kind}')\nN = 'time.' + 'sleep('\n",
        )
        .unwrap();
        let reads = disk_reads_named_in(dir.path(), &files(&["conftest.py"]));
        assert_eq!(reads.paths, files(&["handlers", "support/orders.py"]));
    }

    #[test]
    fn double_star_matches_any_depth() {
        assert!(glob_matches(
            Path::new("docs/**/*.md"),
            Path::new("docs/a/b/c.md")
        ));
        assert!(glob_matches(
            Path::new("docs/**/*.md"),
            Path::new("docs/c.md")
        ));
        assert!(!glob_matches(
            Path::new("docs/*.md"),
            Path::new("docs/a/c.md")
        ));
    }
}
