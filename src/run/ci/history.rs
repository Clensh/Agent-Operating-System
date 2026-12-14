//! Only advisory costs live here. Neither a command nor an outcome is reusable.
//! Hashing into 256 replaceable slots bounds storage without a daemon or index.
use super::{cache, manifest::Pipeline};
use crate::{project::files, system::Paths};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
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
    staged: RefCell<Vec<Record>>,
}

impl History {
    pub fn load(root: &Path, paths: &Paths, pipeline: &mut Pipeline) -> Option<Self> {
        if !pipeline.recipes.iter().any(|r| r.suite.is_some())
            && (pipeline.recipes.len() < 2
                || pipeline
                    .recipes
                    .iter()
                    .all(|r| r.estimate_ms.is_some() || r.prepare.is_some()))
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
            staged: RefCell::default(),
            key: format!("{:x}", hash.finalize()),
        };
        if let Ok(costs) = this.read(&this.key, pipeline.recipes.len()) {
            for (r, cost) in pipeline.recipes.iter_mut().zip(costs) {
                if r.estimate_ms.is_none() && r.prepare.is_none() && cost != 0 {
                    r.observed_ms = Some(cost);
                }
            }
        }
        Some(this)
    }

    pub fn case_key<'a>(
        &self,
        id: &str,
        commands: impl Iterator<Item = (&'a str, &'a [String])>,
    ) -> String {
        let mut hash = Sha256::new();
        hash.update(self.key.as_bytes());
        hash.update(id.as_bytes());
        for (name, argv) in commands {
            hash.update([0, 0xff]);
            hash.update(name.as_bytes());
            for arg in argv {
                hash.update([0]);
                hash.update(arg.as_bytes());
            }
        }
        format!("{:x}", hash.finalize())
    }

    pub fn read(&self, key: &str, len: usize) -> Result<Vec<u64>> {
        let file = files::open_relative(&files::directory(&self.dir)?, &key[..2], false)?;
        let meta = file.metadata()?;
        let limit = 256 + len as u64 * 10;
        ensure!(meta.is_file() && meta.len() <= limit, "invalid timing file");
        let record: Record = serde_json::from_reader(file.take(limit + 1))?;
        ensure!(
            record.key == key
                && record.costs_ms.len() == len
                && record.costs_ms.iter().all(|&ms| ms <= super::MAX_TEST_MS),
            "stale timing data"
        );
        Ok(record.costs_ms)
    }

    // Commit timing data only after every step and the final input check pass.
    pub fn stage(
        &self,
        key: String,
        costs: impl Iterator<Item = (Option<u64>, u64)>,
        elapsed_ms: u64,
    ) {
        let mut changed = false;
        let costs_ms = costs
            .map(|(old, ms)| {
                if ms == 0 {
                    return 0;
                }
                let ms = ms.min(super::MAX_TEST_MS);
                if let Some(old) = old.filter(|&n| n > 0) {
                    changed |= old.abs_diff(ms) > (old / 5).max(5);
                    (old * 3 + ms).div_ceil(4)
                } else {
                    changed |= elapsed_ms >= 20;
                    ms
                }
            })
            .collect();
        if changed {
            self.staged.borrow_mut().push(Record { key, costs_ms });
        }
    }

    pub fn record(&self, root: &Path, pipeline: &Pipeline, result: &Value) -> Result<()> {
        if pipeline.recipes.len() > 1 {
            let costs = pipeline.recipes.iter().enumerate().map(|(i, r)| {
                let ms = if r.estimate_ms.is_some() || r.prepare.is_some() {
                    0
                } else {
                    result["steps"][i]["elapsed_ms"]
                        .as_u64()
                        .unwrap_or(1)
                        .max(1)
                };
                (r.observed_ms, ms)
            });
            self.stage(
                self.key.clone(),
                costs,
                result["elapsed_ms"].as_u64().unwrap_or(0),
            );
        }
        if self.staged.borrow().is_empty() {
            return Ok(());
        }
        let dir = cache::storage(&self.dir, root)?;
        for record in self.staged.take() {
            let mut pending = tempfile::NamedTempFile::new_in(&dir)?;
            serde_json::to_writer(&mut pending, &record)?;
            pending.persist(dir.join(&record.key[..2]))?;
        }
        Ok(())
    }
}
