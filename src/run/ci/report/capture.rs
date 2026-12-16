//! Use a fresh destination outside the checkout. The command can replace
//! report.xml while running, but a prior run can never satisfy a new check.
use super::{Format, Reporter, junit};
use crate::project::files;
use anyhow::{Result, ensure};
use std::fs::File;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

const MARKER: &str = "@junit";
const FILE: &str = "report.xml";
const LIMIT: u64 = 8 * 1024 * 1024;

impl Reporter {
    pub(in crate::run::ci) fn validate_argv(self, argv: &[String]) -> Result<()> {
        if self.format() == Format::Junit {
            super::super::argument::position(argv, MARKER)?;
        }
        Ok(())
    }
}

pub(in crate::run::ci) struct Capture {
    _temp: tempfile::TempDir,
    folder: File,
    path: PathBuf,
}

impl Capture {
    pub(in crate::run::ci) fn open(report: Option<Reporter>) -> Result<Option<Self>> {
        if !report.is_some_and(|r| r.format() == Format::Junit) {
            return Ok(None);
        }
        let temp = tempfile::Builder::new()
            .prefix("aos-junit-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = std::path::absolute(temp.path())?.join(FILE);
        let folder = files::directory(temp.path())?;
        Ok(Some(Self {
            _temp: temp,
            folder,
            path,
        }))
    }

    pub(in crate::run::ci) fn argument(&self, value: &str) -> Option<OsString> {
        let mut arg = OsString::from(value.strip_suffix(MARKER)?);
        arg.push(&self.path);
        Some(arg)
    }

    pub(super) async fn collect(self, dir: &Path) -> Result<junit::Summary> {
        let dir = dir.to_owned();
        tokio::task::spawn_blocking(move || self.read(&dir)).await?
    }

    fn read(self, dir: &Path) -> Result<junit::Summary> {
        let file = files::open_relative(&self.folder, FILE, false)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.nlink() == 1
                && meta.uid() == rustix::process::geteuid().as_raw(),
            "expected one private regular file"
        );
        let text = super::super::records::read_bytes(&file, LIMIT)?;
        let after = file.metadata()?;
        ensure!(
            after.nlink() == 1
                && (after.ctime(), after.ctime_nsec()) == (meta.ctime(), meta.ctime_nsec()),
            "report changed during collection"
        );
        junit::parse(std::str::from_utf8(&text)?, dir)
    }
}
