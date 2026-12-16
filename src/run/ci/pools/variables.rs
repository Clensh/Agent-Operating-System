//! Sequential runner phases share the largest reservation they can use.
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

    pub(super) fn each(&self, n: usize, mut set: impl FnMut(&str, usize)) {
        match self {
            Self::One(name) => set(name, n),
            Self::Sequential(names) => names.iter().for_each(|name| set(name, n)),
            Self::Phases(phases) => phases.iter().for_each(|p| set(&p.name, n.min(p.max))),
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
