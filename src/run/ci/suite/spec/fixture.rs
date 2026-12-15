//! The reference is shared by the suite. Only the remaining counts and
//! pipe buffers belong to each output comparison.
use super::{Case, provided, valid_argv};
use crate::command::records::{self, Separator};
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
    None,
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
                Access::ExpectStdout | Access::ExpectLines | Access::ExpectNul => checks += 1,
                Access::None => (),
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

    pub(super) fn record_check(&self, cases: &[Case]) -> Result<Option<RecordCheck>> {
        let mut separator = None;
        for case in cases {
            let next = match self.access(case) {
                Access::ExpectLines => Separator::Lf,
                Access::ExpectNul => Separator::Nul,
                _ => continue,
            };
            ensure!(
                separator.replace(next).is_none_or(|old| old == next),
                "one fixture cannot mix LF and NUL record separators"
            );
        }
        Ok(separator.map(|separator| RecordCheck {
            separator,
            shared_mib: self.max_mib + records::TABLE_MIB,
            stream_mib: records::STREAM_MIB,
        }))
    }
}

#[derive(Serialize)]
pub(super) struct RecordCheck {
    pub separator: Separator,
    pub shared_mib: u64,
    pub stream_mib: u64,
}
