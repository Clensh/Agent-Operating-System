//! Only advisory costs live here. Neither a command nor an outcome is reusable.
//! Hashing into 256 replaceable slots bounds storage without a daemon or index.
use super::{cache, manifest::Pipeline};
use crate::{project::files, system::Paths};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Record {
    key: String,
    costs_ms: Vec<u64>,
}

pub(super) struct History {
    dir: PathBuf,
    key: String,
}

impl History {
    pub fn load(root: &Path, paths: &Paths, pipeline: &mut Pipeline) -> Option<Self> {
        if pipeline.recipes.len() < 2
            || pipeline
                .recipes
                .iter()
                .all(|r| r.estimate_ms.is_some() || r.prepare.is_some())
        {
            return None;
        }
        let dir = cache::base(paths).join("timings");
        if dir.starts_with(root) {
            return None;
        }
        let mut hash = Sha256::new();
        hash.update(root.as_os_str().as_encoded_bytes());
        hash.update(pipeline.hash.as_bytes());
        let this = Self {
            dir,
            key: format!("{:x}", hash.finalize()),
        };
        if let Ok(costs) = this.read(pipeline.recipes.len()) {
            for (r, cost) in pipeline.recipes.iter_mut().zip(costs) {
                if r.estimate_ms.is_none() && r.prepare.is_none() && cost != 0 {
                    r.observed_ms = Some(cost);
                }
            }
        }
        Some(this)
    }

    fn read(&self, len: usize) -> Result<Vec<u64>> {
        let file = files::open_relative(&files::directory(&self.dir)?, &self.key[..2], false)?;
        let meta = file.metadata()?;
        ensure!(meta.is_file() && meta.len() <= 2048, "invalid timing file");
        let record: Record = serde_json::from_reader(file.take(2049))?;
        ensure!(
            record.key == self.key
                && record.costs_ms.len() == len
                && record.costs_ms.iter().all(|&ms| ms <= super::MAX_TEST_MS),
            "stale timing data"
        );
        Ok(record.costs_ms)
    }

    pub fn record(&self, root: &Path, pipeline: &Pipeline, result: &Value) -> Result<()> {
        let mut changed = false;
        let costs_ms = pipeline
            .recipes
            .iter()
            .enumerate()
            .map(|(i, r)| {
                if r.estimate_ms.is_some() || r.prepare.is_some() {
                    return 0;
                }
                let ms = result["steps"][i]["elapsed_ms"]
                    .as_u64()
                    .unwrap_or(1)
                    .clamp(1, super::MAX_TEST_MS);
                if let Some(old) = r.observed_ms {
                    // Smooth out one-off delays. Skip writes for normal jitter.
                    changed |= old.abs_diff(ms) > (old / 5).max(5);
                    (old * 3 + ms).div_ceil(4)
                } else {
                    // Even a very short check can strand a long compiler on one core.
                    changed |= result["elapsed_ms"].as_u64().unwrap_or_default() >= 20;
                    ms
                }
            })
            .collect();
        if !changed {
            return Ok(());
        }
        let dir = cache::storage(&self.dir, root)?;
        let mut pending = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(
            &mut pending,
            &Record {
                key: self.key.clone(),
                costs_ms,
            },
        )?;
        pending.persist(dir.join(&self.key[..2]))?;
        Ok(())
    }
}
