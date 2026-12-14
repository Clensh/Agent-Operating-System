//! Independent, trusted test commands. Static lists and process discovery
//! share validation. No globbing, shell interpolation or inferred independence.
use super::super::{MAX_TEST_MS, manifest::MAX_LANES};
use crate::run::{admission::label, valid_argv};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::HashSet;

pub(super) const MAX_CASES: usize = 4096;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::run::ci) struct Suite {
    pub(super) cases: Option<Vec<Case>>,
    pub(super) discover: Option<Vec<String>>,
    pub(super) case_memory_mib: u64,
    pub(in crate::run::ci) max_parallelism: Option<usize>,
    pub(super) adaptive: Option<bool>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub id: String,
    pub argv: Vec<String>,
    pub estimate_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub report: Option<Reporter>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reporter {
    Libtest,
    Unittest,
    Tap,
}

impl Suite {
    pub fn len(&self) -> Option<usize> {
        self.cases.as_ref().map(Vec::len)
    }

    pub fn validate(&self, memory_mib: u64, scratch_mib: u64) -> Result<()> {
        ensure!(
            (1..=MAX_LANES).contains(&self.max_parallelism.unwrap_or(1)),
            "invalid suite parallelism"
        );
        ensure!(
            (1..=memory_mib.saturating_sub(scratch_mib)).contains(&self.case_memory_mib),
            "memory_mib must cover one case plus scratch_mib"
        );
        match (&self.cases, &self.discover) {
            (Some(cases), None) => validate(cases),
            (None, Some(argv)) if valid_argv(argv) => Ok(()),
            _ => anyhow::bail!("suite needs either cases or a discovery command"),
        }
    }
}

pub(super) fn validate(cases: &[Case]) -> Result<()> {
    ensure!(
        (1..=MAX_CASES).contains(&cases.len()),
        "expected 1–{MAX_CASES} independent cases"
    );
    let mut ids = HashSet::with_capacity(cases.len());
    for c in cases {
        ensure!(
            label(&c.id) && !matches!(c.id.as_str(), "." | ".."),
            "invalid case id"
        );
        ensure!(ids.insert(c.id.as_str()), "duplicate case id {}", c.id);
        ensure!(valid_argv(&c.argv), "invalid case command {}", c.id);
        ensure!(
            c.estimate_ms
                .into_iter()
                .chain(c.timeout_ms)
                .all(|n| (1..=MAX_TEST_MS).contains(&n)),
            "invalid case time for {}",
            c.id
        );
    }
    Ok(())
}
