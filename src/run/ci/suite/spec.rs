//! Independent, trusted test commands. Static lists and process discovery
//! share validation. No globbing, shell interpolation or inferred independence.
use super::super::{MAX_TEST_MS, manifest::MAX_LANES};
use crate::jobs::Task;
use crate::run::{admission::label, valid_argv};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

pub(super) const MAX_CASES: usize = 4096;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::run::ci) struct Suite {
    pub(super) cases: Option<Vec<Case>>,
    pub(super) discover: Option<Vec<String>>,
    pub(super) case_memory_mib: u64,
    pub(in crate::run::ci) max_parallelism: Option<usize>,
    pub(super) adaptive: Option<bool>,
    pub(super) fixture: Option<super::fixture::Spec>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub id: String,
    pub argv: Option<Vec<String>>,
    pub cwd: Option<PathBuf>,
    #[serde(default, deserialize_with = "runner")]
    pub runner: Option<Task>,
    pub estimate_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub report: Option<Reporter>,
}

fn runner<'de, D: serde::Deserializer<'de>>(
    data: D,
) -> std::result::Result<Option<Task>, D::Error> {
    let name = String::deserialize(data)?;
    super::super::manifest::runner(&name)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reporter {
    Libtest,
    Unittest,
    Tap,
}

impl Suite {
    pub fn has_fixture(&self) -> bool {
        self.fixture.is_some()
    }

    pub fn read_only(&self) -> bool {
        self.fixture.as_ref().is_some_and(|f| f.read_only)
    }

    pub fn len(&self) -> Option<usize> {
        self.cases.as_ref().map(Vec::len)
    }

    pub fn validate(&self, root: &Path, memory_mib: u64, scratch_mib: u64) -> Result<()> {
        ensure!(
            (1..=MAX_LANES).contains(&self.max_parallelism.unwrap_or(1)),
            "invalid suite parallelism"
        );
        ensure!(
            (1..=memory_mib.saturating_sub(scratch_mib)).contains(&self.case_memory_mib),
            "memory_mib must cover one case plus scratch_mib"
        );
        if let Some(spec) = &self.fixture {
            spec.validate(scratch_mib)?;
        }
        match (&self.cases, &self.discover) {
            (Some(cases), None) => validate(root, cases),
            (None, Some(argv)) if valid_argv(argv) => Ok(()),
            _ => anyhow::bail!("suite needs either cases or a discovery command"),
        }
    }
}

pub(super) fn validate(root: &Path, cases: &[Case]) -> Result<()> {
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
        ensure!(
            matches!((&c.argv, c.runner), (None, Some(_)))
                || matches!((&c.argv,c.runner),(Some(argv),None) if valid_argv(argv)),
            "expected one native runner or command for {}",
            c.id
        );
        if let Some(path) = &c.cwd {
            crate::run::under(root, Some(path))?;
        }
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
