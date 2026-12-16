//! Only advisory costs live here. Neither a command nor an outcome is reusable.
//! Hashing into 256 replaceable slots bounds storage without a daemon or index.
use super::{cache, manifest::Pipeline, records};
use crate::{command::Cost, system::Paths};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

/// Count only time inside the commands. A slow copy or teardown can also
/// make a CPU-bound command look idle. Whole milliseconds round down.
pub(super) fn waiting_after(
    group_us: u128,
    command_ms: u128,
    cost: Cost,
    delay: impl FnOnce() -> Option<u64>,
) -> bool {
    if command_ms < 8 || group_us > command_ms * 1250 {
        return false;
    }
    let minimum_us = match cost.cpu_us {
        // Require a voluntary switch as well as a low CPU charge.
        Some(us) if cost.blocked && us > 0 => 8_000.max(u128::from(us) * 5),
        Some(_) => return false,
        // A sub-tick reading says little about a short command.
        None => match cost.cpu_ms {
            Some(ms) => 100_000.max(u128::from(ms) * 5000),
            None => return false,
        },
    };
    // Only resample a possible wait. Exclude time lost to the quota or a
    // busy neighbour before requiring at most 20% CPU in what remains.
    (command_ms * 1000)
        .checked_sub(minimum_us)
        .is_some_and(|margin| delay().is_some_and(|lost| u128::from(lost) <= margin))
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Record {
    key: String,
    pub costs_ms: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<usize>,
}

pub(super) struct History {
    dir: PathBuf,
    key: String,
    staged: RefCell<Vec<Record>>,
    pub track_waits: bool,
}

impl History {
    pub fn load(root: &Path, paths: &Paths, pipeline: &mut Pipeline) -> Option<Self> {
        let track_waits = cfg!(target_os = "linux")
            && pipeline.plan.parallelism != Some(1)
            && (pipeline.recipes.iter().any(|r| r.adaptive_pool())
                || pipeline
                    .recipes
                    .iter()
                    .zip(&pipeline.plan.steps)
                    .filter(|(r, s)| r.target.can_wait(s))
                    .nth(1)
                    .is_some());
        if !track_waits
            && !pipeline.recipes.iter().any(|r| r.suite.is_some())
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
            track_waits,
            key: format!("{:x}", hash.finalize()),
        };
        if let Ok(record) = this.read(&this.key, pipeline.recipes.len()) {
            if track_waits {
                for &i in &record.waits {
                    let recipe = &mut pipeline.recipes[i];
                    let step = &mut pipeline.plan.steps[i];
                    // Pool hints spend a fixed share. Keep them out of the
                    // in-run command lending path, including sibling loans.
                    step.worker_wait = recipe.adaptive_pool();
                    recipe.target.waited = recipe.target.can_wait(step);
                }
            }
            for (r, cost) in pipeline.recipes.iter_mut().zip(record.costs_ms) {
                if r.estimate_ms.is_none() && r.prepare.is_none() && cost != 0 {
                    r.observed_ms = Some(cost);
                }
            }
        }
        Some(this)
    }

    pub fn case_key(&self, id: &str, cases: &impl Serialize) -> Result<String> {
        let mut hash = Sha256::new();
        hash.update(self.key.as_bytes());
        hash.update(id.as_bytes());
        hash.update([0]);
        serde_json::to_writer(&mut hash, cases)?;
        Ok(format!("{:x}", hash.finalize()))
    }

    pub fn read(&self, key: &str, len: usize) -> Result<Record> {
        // A duration, an optional sorted group index and JSON separators.
        let limit = 256 + len as u64 * 16;
        let record: Record = records::read(&self.dir, &key[..2], limit)?;
        ensure!(
            record.key == key
                && record.costs_ms.len() == len
                && record.waits.last().is_none_or(|&i| i < len)
                && record.waits.windows(2).all(|pair| pair[0] < pair[1])
                && record.costs_ms.iter().all(|&ms| ms <= super::MAX_TEST_MS),
            "stale timing data"
        );
        Ok(record)
    }

    // Commit timing data only after every step and the final input check pass.
    pub fn stage(
        &self,
        key: String,
        costs: impl Iterator<Item = (Option<u64>, u64)>,
        elapsed_ms: u64,
        previous_waits: &[usize],
        waits: Vec<usize>,
    ) {
        let mut changed = waits != previous_waits;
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
            self.staged.borrow_mut().push(Record {
                key,
                costs_ms,
                waits,
            });
        }
    }

    /// On a failed full run, forget permission to widen adaptive pools.
    /// Keep the last successful timings and unrelated command observations.
    pub fn retire_pools(&self, root: &Path, pipeline: &Pipeline) -> Result<()> {
        if pipeline.plan.steps.iter().any(|s| s.worker_wait) {
            let mut last = self.read(&self.key, pipeline.recipes.len())?;
            last.waits.retain(|&i| !pipeline.plan.steps[i].worker_wait);
            records::save(&cache::storage(&self.dir, root)?, &self.key[..2], &last)?;
        }
        Ok(())
    }

    pub fn record(&self, root: &Path, pipeline: &Pipeline, result: &Value) -> Result<()> {
        if pipeline.recipes.len() > 1 || self.track_waits {
            let mut last = Vec::new();
            let mut waits = Vec::new();
            if self.track_waits {
                for (i, r) in pipeline.recipes.iter().enumerate() {
                    let step = &pipeline.plan.steps[i];
                    if r.target.waited || step.worker_wait {
                        last.push(i);
                    }
                    if (r.target.can_wait(step) || r.adaptive_pool())
                        && result["steps"][i]["observed_wait"] == true
                    {
                        waits.push(i);
                    }
                }
            }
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
                &last,
                waits,
            );
        }
        if self.staged.borrow().is_empty() {
            return Ok(());
        }
        let dir = cache::storage(&self.dir, root)?;
        for record in self.staged.take() {
            records::save(&dir, &record.key[..2], &record)?;
        }
        Ok(())
    }
}
