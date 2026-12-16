//! Keep the producer inode unlinked or recheck the project name at the end.
use super::{Cache, Execution, NAME, execute, files, program, require_space};
use crate::run::ci::inputs::{Identity, file_identity};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::Path,
};

pub(super) struct Reference<'a> {
    root: File,
    path: &'a str,
    stamp: Identity,
}

fn validate(source: &File, limit: u64) -> Result<()> {
    let meta = source.metadata()?;
    let bytes = meta.len();
    ensure!(
        meta.is_file() && meta.nlink() == 1 && (1..=limit).contains(&bytes),
        "expected one nonempty regular fixture within max_mib"
    );

    Ok(())
}

impl<'a> Reference<'a> {
    pub fn open(dir: &Path, path: &'a str, limit: u64) -> Result<(Self, File)> {
        let root = files::directory(dir)?;
        let file = files::open_relative(&root, path, false).context("open project fixture")?;
        validate(&file, limit)?;
        let stamp = file_identity(&file.metadata()?);
        Ok((Self { root, path, stamp }, file))
    }

    pub fn check(&self) -> Result<()> {
        let now =
            files::open_relative(&self.root, self.path, false).context("reopen project fixture")?;
        ensure!(
            file_identity(&now.metadata()?) == self.stamp,
            "project fixture changed during the suite"
        );
        Ok(())
    }
}

pub(super) async fn generate(
    task: &Execution<'_, '_>,
    argv: &[String],
    work: &Cache,
    limit: u64,
    in_memory: bool,
) -> Result<File> {
    let runner = task.runner;
    let staging = work.sandbox()?;
    let path = staging.path().join(NAME);
    require_space(&staging, limit, in_memory)?;
    let step = &runner.pipeline.plan.steps[task.index].id;
    let label = format!("{step}/fixture");
    let out = execute::run_commands(
        vec![program(argv)],
        execute::Check::Runner(None),
        task.dir,
        task.deadline,
        task.threads,
        |cmd| {
            runner.select_tools(task.index, cmd);
            cmd.env("AOS_FIXTURE", &path);
        },
        |_, chunk| {
            if let Some(live) = runner.observer {
                live.log.append(&label, chunk);
            }
        },
    )
    .await?;
    ensure!(
        out.ok,
        "fixture setup failed ({}): {}{}",
        out.reason,
        out.stderr,
        out.stdout
    );
    let source = files::open_relative(&files::directory(staging.path())?, NAME, false)
        .context("fixture command must write AOS_FIXTURE")?;
    validate(&source, limit)?;
    ensure!(
        staging.path().read_dir()?.count() == 1,
        "fixture must be self-contained, close the database and remove sidecars"
    );
    // Consumers can only be given a fresh copy. The unlinked seed stays
    // open read-only until the last in-flight copy has completed.
    fs::remove_file(path)?;

    Ok(source)
}
