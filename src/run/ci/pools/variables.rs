//! Sequential runner phases share the largest reservation they can use.
use crate::run::admission::PhaseCost;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const MAX_NAMES: usize = 8;

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(super) enum Variables {
    One(String),
    Sequential(Vec<String>),
    Phases(Vec<Phase>),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Phase {
    name: String,
    max: usize,
    #[serde(
        default,
        deserialize_with = "super::provided",
        skip_serializing_if = "Option::is_none"
    )]
    worker_mib: Option<u64>,
    #[serde(
        default,
        deserialize_with = "super::provided",
        skip_serializing_if = "Option::is_none"
    )]
    worker_tasks: Option<std::num::NonZeroU32>,
}

impl Variables {
    pub(super) fn separate(&self) -> bool {
        matches!(self, Self::Phases(_))
    }

    pub(super) fn limit<'a>(
        &'a mut self,
        max: usize,
        read: impl Fn(&str) -> Option<String>,
    ) -> Result<usize> {
        let mut seen = [""; MAX_NAMES];
        let mut used = 0;
        let mut allow = |name: &'a str, cap: usize| -> Result<usize> {
            ensure!(
                name.len() <= 64
                    && name.starts_with(|c: char| c.is_ascii_uppercase())
                    && name.ends_with("_WORKERS")
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                    && !seen.contains(&name),
                "worker_pool needs distinct uppercase variables ending in _WORKERS"
            );
            ensure!(
                (1..=max).contains(&cap),
                "phase max must be within worker_pool max"
            );
            seen[used] = name;
            used += 1;
            let Some(value) = read(name) else {
                return Ok(cap);
            };
            let n = value
                .parse::<usize>()
                .ok()
                .filter(|&v| v > 0)
                .with_context(|| format!("worker_pool inherited an invalid limit for {name}"))?;
            Ok(cap.min(n))
        };
        match self {
            Self::One(name) => allow(name, max),
            Self::Sequential(names) => {
                count(names.len())?;
                names.iter().try_fold(max, |n, name| allow(name, n))
            }
            Self::Phases(phases) => {
                count(phases.len())?;
                let mut peak = 0;
                for phase in phases {
                    phase.max = allow(&phase.name, phase.max)?;
                    peak = peak.max(phase.max);
                }
                Ok(peak)
            }
        }
    }

    pub(super) fn costs(&self, pool: &super::Workers) -> Result<Option<Vec<PhaseCost>>> {
        let Self::Phases(phases) = self else {
            return Ok(None);
        };
        if !phases
            .iter()
            .any(|p| p.worker_mib.is_some() || p.worker_tasks.is_some())
        {
            return Ok(None);
        }
        let mut costs = Vec::with_capacity(phases.len());
        for phase in phases {
            let cost = phase.cost(pool);
            ensure!(
                (1..=pool.worker_mib).contains(&cost.mib),
                "phase worker_mib must be positive and no larger than the pool worker_mib"
            );
            if let Some(tasks) = phase.worker_tasks {
                ensure!(
                    pool.worker_tasks.is_some_and(|max| tasks <= max),
                    "phase worker_tasks requires a pool worker_tasks at least as large"
                );
            }
            costs.push(cost);
        }
        Ok(Some(costs))
    }

    pub(super) fn each(
        &self,
        pool: &super::Workers,
        workers: usize,
        memory_mib: u64,
        tasks: u64,
        mut set: impl FnMut(&str, usize, Limit),
    ) {
        match self {
            Self::One(name) => set(name, workers, Limit::default()),
            Self::Sequential(names) => names
                .iter()
                .for_each(|name| set(name, workers, Limit::default())),
            Self::Phases(phases) => {
                let room = memory_mib - pool.fixed_mib;
                let slots = tasks - pool.coordinator_tasks.map_or(0, |v| u64::from(v.get()));
                for phase in phases {
                    let cost = phase.cost(pool);
                    let desired = workers.min(cost.max);
                    let mem = (room / cost.mib) as usize;
                    let pids = (slots / cost.tasks) as usize;
                    let count = desired.min(mem).min(pids);
                    debug_assert!(count >= 1);
                    // Both dimensions can run out at the same width.
                    // Report what the next worker needs from this reservation.
                    set(
                        &phase.name,
                        count,
                        Limit {
                            memory: count < desired && mem == count,
                            tasks: count < desired && pids == count,
                        },
                    );
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Limit {
    pub(super) memory: bool,
    pub(super) tasks: bool,
}

impl Phase {
    fn cost(&self, pool: &super::Workers) -> PhaseCost {
        PhaseCost {
            max: self.max,
            mib: self.worker_mib.unwrap_or(pool.worker_mib),
            tasks: self
                .worker_tasks
                .or(pool.worker_tasks)
                .map_or(1, |n| u64::from(n.get())),
        }
    }
}

fn count(n: usize) -> Result<()> {
    ensure!(
        (1..=MAX_NAMES).contains(&n),
        "worker_pool needs 1 to {MAX_NAMES} variables"
    );
    Ok(())
}

#[cfg(test)]
mod variable_tests {
    use super::*;
    #[test]
    fn inherited_limit_can_only_narrow_the_pool() {
        let mut env = Variables::One("APP_WORKERS".into());
        let mut limit = |max, value: &str| env.limit(max, |_| Some(value.into()));
        assert_eq!(limit(8, "3").unwrap(), 3);
        assert_eq!(limit(3, "12").unwrap(), 3);
        for value in ["", "0", "auto", "-1"] {
            assert!(limit(8, value).is_err());
        }
    }
}
