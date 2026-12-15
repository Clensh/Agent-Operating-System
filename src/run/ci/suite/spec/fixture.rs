//! Charge the reference and index once, plus private memory for each stream.
use super::{Case, provided, valid_argv};
use crate::command::{
    assertions, document,
    records::{self, Separator},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::run::ci::suite) struct Fixture {
    #[serde(default, deserialize_with = "provided")]
    pub argv: Option<Vec<String>>,
    #[serde(default, deserialize_with = "provided")]
    pub path: Option<String>,
    pub max_mib: u64,
    #[serde(default)]
    pub scratch: bool,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::run::ci::suite) enum Access {
    Private,
    ReadOnly,
    ExpectStdout,
    ExpectLines,
    ExpectNul,
    ExpectJson,
    None,
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::run::ci::suite) enum IndexKind {
    Records(Separator),
    Json,
}

impl Access {
    pub fn index(self) -> Option<IndexKind> {
        match self {
            Self::ExpectLines => Some(IndexKind::Records(Separator::Lf)),
            Self::ExpectNul => Some(IndexKind::Records(Separator::Nul)),
            Self::ExpectJson => Some(IndexKind::Json),
            _ => None,
        }
    }

    pub fn compares(self) -> bool {
        self == Self::ExpectStdout || self.index().is_some()
    }
}

impl Fixture {
    pub(super) fn validate(&self, scratch_mib: u64) -> Result<()> {
        match (&self.argv, &self.path) {
            (Some(argv), None) => ensure!(valid_argv(argv), "invalid fixture command"),
            (None, Some(name)) => ensure!(
                crate::project::files::visible_path(name),
                "invalid project fixture path"
            ),
            _ => anyhow::bail!("fixture needs either argv or a project path"),
        }
        ensure!(
            (1..=256).contains(&self.max_mib),
            "fixture max_mib must be 1–256"
        );
        ensure!(
            !self.scratch || scratch_mib >= self.max_mib,
            "scratch_mib must cover the fixture"
        );
        Ok(())
    }
    pub fn counts(&self, cases: &[Case]) -> (usize, usize, usize) {
        let mut readers = 0;
        let mut writers = 0;
        let mut checks = 0;
        for case in cases {
            match self.access(case) {
                Access::ReadOnly => readers += 1,
                Access::Private => writers += 1,
                access if access.compares() => checks += 1,
                _ => (),
            }
        }
        (readers, writers, checks)
    }

    pub fn access(&self, case: &Case) -> Access {
        case.fixture_access.unwrap_or(if self.read_only {
            Access::ReadOnly
        } else {
            Access::Private
        })
    }

    pub(super) fn index(&self, cases: &[Case]) -> Result<Option<IndexKind>> {
        let mut kind = None;
        for next in cases.iter().filter_map(|c| self.access(c).index()) {
            ensure!(
                kind.replace(next).is_none_or(|old| old == next),
                "one fixture cannot mix LF, NUL and JSON indexes"
            );
        }
        ensure!(
            kind != Some(IndexKind::Json) || self.max_mib <= assertions::MAX_MIB,
            "expect_json requires max_mib at most {}",
            assertions::MAX_MIB
        );
        Ok(kind)
    }
}

impl IndexKind {
    pub fn memory(self, max_mib: u64) -> (u64, u64) {
        match self {
            Self::Records(_) => (max_mib + records::TABLE_MIB, records::STREAM_MIB),
            Self::Json => document::memory(max_mib),
        }
    }
}
