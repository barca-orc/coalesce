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
}

#[derive(Clone, Debug)]
pub struct StateStore {
    dir: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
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

    pub fn host_path(&self) -> PathBuf {
        self.dir.join("host.json")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.dir.join("journal.jsonl")
    }

    pub fn load_snapshot(&self) -> Result<Option<EngineSnapshot>, StateStoreError> {
        let path = self.snapshot_path();
        if !path.is_file() {
            return Ok(None);
        }
        let text = fs::read_to_string(path)?;
        Ok(Some(serde_json::from_str(&text)?))
    }

    pub fn save_snapshot(&self, snap: &EngineSnapshot) -> Result<(), StateStoreError> {
        self.ensure_dir()?;
        let text = serde_json::to_string_pretty(snap)?;
        let lock_path = self.dir.join("snapshot.lock");
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .open(&lock_path)?;
        #[cfg(unix)]
        {
            fs2::FileExt::lock_exclusive(&lock).map_err(|e| StateStoreError::Io(e.into()))?;
        }
        let tmp = self.snapshot_path().with_extension("json.tmp");
        fs::write(&tmp, &text)?;
        fs::rename(tmp, self.snapshot_path())?;
        #[cfg(unix)]
        {
            let _ = fs2::FileExt::unlock(&lock);
        }
        Ok(())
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

pub fn load_host_file(path: &Path) -> Result<HostReconcileView, StateStoreError> {
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)?)
}
