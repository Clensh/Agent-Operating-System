//! Independent, trusted test commands. Static lists and process discovery
//! share validation. No globbing, shell interpolation or inferred independence.
mod fixture;
mod memory;
use super::super::{MAX_TEST_MS, manifest::MAX_LANES};
use crate::run::{
    admission::{Target, label},
    valid_argv,
};
use crate::{command::assertions::ByteRules, jobs::Task};
use anyhow::{Result, ensure};
pub(super) use fixture::{Access, Fixture, IndexKind};
pub(super) use memory::Reservation;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    #[serde(default)]
    pub(in crate::run::ci) spread_cpus: bool,
    pub(super) fixture: Option<Fixture>,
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
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    pub fixture_access: Option<Access>,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    pub expect_bytes: Option<ByteRules>,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    pub memory_mib: Option<u64>,
}

// Omitting the field inherits the suite policy. Reject explicit nulls.
fn provided<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    data: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(data).map(Some)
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
    pub fn preview(&self) -> Value {
        let mut plan = json!({
            "cases":self.len(),"dynamic":self.cases.is_none(),
            "fixture":self.fixture.is_some(),"read_only":self.fixture.as_ref().is_some_and(|f|f.read_only)
        });
        if self.fixture.as_ref().is_some_and(|f| f.path.is_some()) {
            plan["fixture_path"] = json!(true);
        }
        if let Some(cases) = &self.cases
            && cases.iter().any(|c| c.memory_mib.is_some())
        {
            let estimates = cases
                .iter()
                .map(|c| c.memory_mib.unwrap_or(self.case_memory_mib));
            plan["group_memory_mib"] = json!({"min":estimates.clone().min(),"max":estimates.max()});
        }
        if self.spread_cpus {
            plan["spread_cpus"] = json!(true);
        }
        let (streams, operations) = self
            .cases
            .iter()
            .flatten()
            .filter_map(|c| c.expect_bytes.as_ref())
            .fold((0, 0), |(streams, ops), r| (streams + 1, ops + r.count()));
        if streams > 0 {
            plan["stdout_checks"] = json!(streams);
            plan["byte_operations"] = json!(operations);
        }
        if let (Some(fixture), Some(cases)) = (&self.fixture, &self.cases) {
            let (readers, writers, checks) = fixture.counts(cases);
            plan["stdout_checks"] = json!(checks + streams);
            plan["readers"] = json!(readers);
            plan["writers"] = json!(writers);
            if let Ok(Some(kind)) = fixture.index(cases) {
                let (shared, stream) = kind.memory(fixture.max_mib);
                let mut check = json!({"shared_mib":shared,"stream_mib":stream});
                match kind {
                    IndexKind::Records(separator) => {
                        check["separator"] = json!(separator);
                        plan["record_check"] = check;
                    }
                    IndexKind::Json => plan["json_check"] = check,
                }
            }
        }
        plan
    }

    pub fn len(&self) -> Option<usize> {
        self.cases.as_ref().map(Vec::len)
    }

    pub fn validate(&self, root: &Path, memory_mib: u64, scratch_mib: u64) -> Result<Target> {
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
        let max = self.max_parallelism.unwrap_or(MAX_LANES);
        match (&self.cases, &self.discover) {
            (Some(cases), None) => {
                self.validate_cases(root, cases, scratch_mib)?;
                let budget = self.reserve(cases, memory_mib, scratch_mib)?;
                // Builders and discovery receive the full thread hint. A
                // static list without a builder runs one thread per case.
                if self.fixture.as_ref().is_some_and(|f| f.argv.is_some()) {
                    return Ok(Target::build(max));
                }
                Ok(budget.target(
                    max.min(cases.len()),
                    memory_mib - budget.shared,
                    self.adaptive.unwrap_or(true),
                ))
            }
            (None, Some(argv)) if valid_argv(argv) => Ok(Target::build(max)),
            _ => anyhow::bail!("suite needs either cases or a discovery command"),
        }
    }

    pub(super) fn validate_cases(
        &self,
        root: &Path,
        cases: &[Case],
        scratch_mib: u64,
    ) -> Result<()> {
        ensure!(
            (1..=MAX_CASES).contains(&cases.len()),
            "expected 1–{MAX_CASES} independent cases"
        );
        // Streams compare against the pinned source. A group that gets a
        // path always needs room for a copy, even when it only reads.
        if let Some(fixture) = &self.fixture
            && fixture.scratch
            && fixture.path.is_none()
            && cases
                .iter()
                .any(|c| matches!(fixture.access(c), Access::Private | Access::ReadOnly))
        {
            ensure!(
                scratch_mib >= 2 * fixture.max_mib,
                "scratch_mib must cover the fixture and at least one private copy"
            );
        }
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
            if let Some(checks) = &c.expect_bytes {
                ensure!(
                    c.argv.is_some()
                        && c.report.is_none()
                        && !c.fixture_access.is_some_and(|a| a.compares()),
                    "expect_bytes requires one argv without another stdout comparison or reporter for {}",
                    c.id
                );
                checks.validate()?;
            }
            if let Some(access) = c.fixture_access {
                let Some(fixture) = &self.fixture else {
                    anyhow::bail!("fixture_access requires a suite fixture for {}", c.id);
                };
                ensure!(
                    !access.compares() || (c.argv.is_some() && c.report.is_none()),
                    "stdout comparison requires one argv without a reporter for {}",
                    c.id
                );
                ensure!(
                    !(fixture.read_only && access == Access::Private),
                    "case {} cannot override a read-only fixture with a writable copy",
                    c.id
                );
            }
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
}
