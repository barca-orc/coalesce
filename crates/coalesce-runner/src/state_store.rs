//! Persist engine snapshot and append-only journal on disk.

use coalesce_engine::EngineSnapshot;
use coalesce_engine::{reconcile::HostReconcileView, Engine};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StateStoreError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("snapshot store generation mismatch (expected {expected}, found {found})")]
    StaleSnapshot { expected: u64, found: u64 },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SnapshotMeta {
    #[serde(default)]
    generation: u64,
}

/// Snapshot plus monotonic store generation for compare-and-swap saves.
#[derive(Debug, Clone)]
pub struct LoadedSnapshot {
    pub snap: EngineSnapshot,
    pub generation: u64,
}

#[derive(Clone, Debug)]
pub struct StateStore {
    dir: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JournalLine {
    pub kind: String,
    #[serde(default)]
    pub detail: serde_json::Value,
}

impl StateStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn ensure_dir(&self) -> Result<(), StateStoreError> {
        fs::create_dir_all(&self.dir)?;
        Ok(())
    }

    pub fn snapshot_path(&self) -> PathBuf {
        self.dir.join("snapshot.json")
    }

    fn snapshot_meta_path(&self) -> PathBuf {
        self.dir.join("snapshot.meta.json")
    }

    fn read_meta_under_lock(&self, _lock: &File) -> Result<SnapshotMeta, StateStoreError> {
        let path = self.snapshot_meta_path();
        if !path.is_file() {
            return Ok(SnapshotMeta::default());
        }
        let text = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    fn write_meta_under_lock(&self, meta: &SnapshotMeta) -> Result<(), StateStoreError> {
        let text = serde_json::to_string(meta)?;
        fs::write(self.snapshot_meta_path(), text)?;
        Ok(())
    }

    fn with_snapshot_lock<R>(
        &self,
        f: impl FnOnce(&File) -> Result<R, StateStoreError>,
    ) -> Result<R, StateStoreError> {
        self.ensure_dir()?;
        let lock_path = self.dir.join("snapshot.lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&lock_path)?;
        #[cfg(unix)]
        fs2::FileExt::lock_exclusive(&lock).map_err(StateStoreError::Io)?;
        let out = f(&lock);
        #[cfg(unix)]
        let _ = fs2::FileExt::unlock(&lock);
        out
    }

    pub fn host_path(&self) -> PathBuf {
        self.dir.join("host.json")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.dir.join("journal.jsonl")
    }

    pub fn load_snapshot(&self) -> Result<Option<EngineSnapshot>, StateStoreError> {
        Ok(self.load_snapshot_head()?.map(|h| h.snap))
    }

    /// Load snapshot and store generation (0 when no snapshot file yet).
    pub fn load_snapshot_head(&self) -> Result<Option<LoadedSnapshot>, StateStoreError> {
        self.with_snapshot_lock(|lock| {
            let path = self.snapshot_path();
            if !path.is_file() {
                return Ok(None);
            }
            let meta = self.read_meta_under_lock(lock)?;
            let text = fs::read_to_string(path)?;
            let snap = serde_json::from_str(&text)?;
            Ok(Some(LoadedSnapshot {
                snap,
                generation: meta.generation,
            }))
        })
    }

    pub fn save_snapshot(&self, snap: &EngineSnapshot) -> Result<(), StateStoreError> {
        let generation = self
            .load_snapshot_head()?
            .map(|h| h.generation)
            .unwrap_or(0);
        self.save_snapshot_cas(snap, generation)?;
        Ok(())
    }

    /// Persist only if the on-disk generation still matches `expected_generation`.
    pub fn save_snapshot_cas(
        &self,
        snap: &EngineSnapshot,
        expected_generation: u64,
    ) -> Result<u64, StateStoreError> {
        self.with_snapshot_lock(|lock| {
            let meta = self.read_meta_under_lock(lock)?;
            if meta.generation != expected_generation {
                return Err(StateStoreError::StaleSnapshot {
                    expected: expected_generation,
                    found: meta.generation,
                });
            }
            let text = serde_json::to_string_pretty(snap)?;
            let tmp = self.snapshot_path().with_extension("json.tmp");
            fs::write(&tmp, &text)?;
            fs::rename(tmp, self.snapshot_path())?;
            let next = SnapshotMeta {
                generation: expected_generation.saturating_add(1),
            };
            self.write_meta_under_lock(&next)?;
            mirror_state_dir(&self.dir)?;
            Ok(next.generation)
        })
    }

    pub fn load_host(&self) -> Result<HostReconcileView, StateStoreError> {
        let path = self.host_path();
        let text = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn append_journal(&self, line: &JournalLine) -> Result<(), StateStoreError> {
        self.ensure_dir()?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.journal_path())?;
        serde_json::to_writer(&mut file, line)?;
        file.write_all(b"\n")?;
        Ok(())
    }

    pub fn read_journal(&self) -> Result<Vec<JournalLine>, StateStoreError> {
        let path = self.journal_path();
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut out = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            out.push(serde_json::from_str(&line)?);
        }
        Ok(out)
    }

    pub fn restore_engine(
        &self,
        engine: &mut Engine,
    ) -> Result<Option<EngineSnapshot>, StateStoreError> {
        if let Some(snap) = self.load_snapshot()? {
            *engine = Engine::from_snapshot(snap.clone());
            Ok(Some(snap))
        } else {
            Ok(None)
        }
    }
}

fn mirror_state_dir(primary: &Path) -> Result<(), StateStoreError> {
    let Some(backup) = std::env::var_os("COALESCE_STATE_BACKUP_DIR") else {
        return Ok(());
    };
    let backup = PathBuf::from(backup);
    fs::create_dir_all(&backup)?;
    for name in [
        "snapshot.json",
        "snapshot.meta.json",
        "journal.jsonl",
        "host.json",
    ] {
        let src = primary.join(name);
        if src.is_file() {
            fs::copy(&src, backup.join(name))?;
        }
    }
    Ok(())
}

pub fn load_host_file(path: &Path) -> Result<HostReconcileView, StateStoreError> {
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_engine::Engine;

    #[test]
    fn snapshot_cas_rejects_stale_generation() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        let engine = Engine::new(coalesce_engine::EngineConfig::default());
        let snap = engine.snapshot().clone();
        let g1 = store.save_snapshot_cas(&snap, 0).unwrap();
        assert_eq!(g1, 1);
        let err = store.save_snapshot_cas(&snap, 0).unwrap_err();
        assert!(matches!(err, StateStoreError::StaleSnapshot { .. }));
        let g2 = store.save_snapshot_cas(&snap, 1).unwrap();
        assert_eq!(g2, 2);
    }
}
