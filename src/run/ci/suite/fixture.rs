//! Build a deterministic input once per run. Writable copies are private.
//! Readers can share a monitored copy. No consumer gets the producer's file.
mod seed_file;
#[cfg(target_os = "linux")]
mod shared;
mod zeros;
use super::{Execution, Scratch, execute, program};
use crate::{
    project::files,
    run::{
        ci::cache::{self, Cache},
        valid_argv,
    },
};
use anyhow::{Context, Result, ensure};
use seed_file::SeedFile;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    fs::{self, File},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const MIB: u64 = 1 << 20;
const NAME: &str = "input";

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Spec {
    argv: Vec<String>,
    max_mib: u64,
    #[serde(default)]
    scratch: bool,
    #[serde(default)]
    pub(in crate::run::ci) read_only: bool,
}

impl Spec {
    pub fn validate(&self, scratch_mib: u64) -> Result<()> {
        ensure!(valid_argv(&self.argv), "invalid fixture command");
        ensure!(
            (1..=256).contains(&self.max_mib),
            "fixture max_mib must be 1–256"
        );
        ensure!(
            !self.scratch || scratch_mib >= 2 * self.max_mib,
            "scratch_mib must cover the fixture and at least one private copy"
        );
        Ok(())
    }
}

enum Source {
    Private(Arc<SeedFile>),
    #[cfg(target_os = "linux")]
    Shared(shared::Guard),
}

pub(super) struct Seed {
    source: Source,
    work: Cache,
    scratch_copies: Option<usize>,
    bytes: u64,
    read_only: bool,
    skipped_bytes: Cell<u64>,
    setup: Duration,
    forks: Cell<u64>,
    cloned: Cell<u64>,
    fork_time: Cell<Duration>,
}

#[derive(Clone)]
pub(super) struct Input(Arc<TempDir>);

impl Input {
    pub fn path(&self) -> PathBuf {
        self.0.path().join(NAME)
    }
}

impl Seed {
    pub async fn prepare(
        task: &Execution<'_, '_>,
        spec: &Spec,
        groups: usize,
        scratch: Option<&Scratch<'_>>,
    ) -> Result<Self> {
        let start = Instant::now();
        let runner = task.runner;
        let memory = scratch.and_then(Scratch::memory).filter(|_| spec.scratch);
        let work = if let Some((dir, _)) = memory {
            Cache::temporary(dir.to_path_buf())?
        } else {
            let cache = Cache::open(runner.paths, runner.root)?;
            let _ = cache.trim();
            cache
        };
        // One slot holds the unlinked source. Allow only as many writable
        // copies as the reservation can fit at their declared maximum size.
        let scratch_copies = memory.map(|(_, mib)| (mib / spec.max_mib - 1) as usize);
        let staging = work.sandbox()?;
        let path = staging.path().join(NAME);
        let limit = spec.max_mib * MIB;
        require_space(&staging, limit, memory.is_some())?;
        let step = &runner.pipeline.plan.steps[task.index].id;
        let label = format!("{step}/fixture");
        let out = execute::run_commands(
            vec![program(&spec.argv)],
            None,
            task.dir,
            task.deadline,
            task.threads,
            |cmd| {
                cmd.env("AOS_FIXTURE", &path);
            },
            |chunk| {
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
        let meta = source.metadata()?;
        let bytes = meta.len();
        ensure!(
            meta.is_file() && meta.nlink() == 1 && (1..=limit).contains(&bytes),
            "expected one nonempty regular fixture within max_mib"
        );
        ensure!(
            staging.path().read_dir()?.count() == 1,
            "fixture must be self-contained, close the database and remove sidecars"
        );
        // Consumers can only be given a fresh copy. The unlinked seed stays
        // open read-only until the last in-flight copy has completed.
        fs::remove_file(path)?;
        let mut seed = Self {
            work,
            scratch_copies,
            source: Source::Private(Arc::new(SeedFile::new(
                source,
                bytes,
                memory.is_some() && groups > 1,
            ))),
            bytes,
            read_only: spec.read_only,
            skipped_bytes: Cell::new(0),
            setup: Duration::ZERO,
            forks: Cell::new(0),
            cloned: Cell::new(0),
            fork_time: Cell::default(),
        };
        // Never share a path without its watches. If this host cannot
        // provide them, each group still gets a read-only private copy.
        #[cfg(target_os = "linux")]
        if spec.read_only
            && groups > 1
            && let Some(guard) = shared::Guard::watch(seed.fork(task.deadline).await?, bytes)
        {
            // Drop the unlinked source immediately. Consumer count no
            // longer determines the space needed for fixture data.
            seed.source = Source::Shared(guard);
        }
        seed.setup = start.elapsed();
        Ok(seed)
    }

    pub fn max_copies(&self) -> Option<usize> {
        self.scratch_copies.filter(|_| !self.shared())
    }

    fn shared(&self) -> bool {
        !matches!(self.source, Source::Private(_))
    }

    pub fn check(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Source::Shared(guard) = &self.source {
            ensure!(
                guard.unchanged(),
                "read-only fixture changed or monitoring was lost"
            );
        }
        Ok(())
    }

    pub async fn fork(&self, deadline: Instant) -> Result<Input> {
        let source = match &self.source {
            Source::Private(file) => file.clone(),
            #[cfg(target_os = "linux")]
            Source::Shared(guard) => return Ok(guard.input.clone()),
        };
        let start = Instant::now();
        let file = Input(Arc::new(self.work.sandbox()?));
        let bytes = source.bytes;
        let memory = self.scratch_copies.is_some();
        let mode = if self.read_only { 0o400 } else { 0o600 };
        // A filesystem without reflinks may have to read the entire seed.
        // Leave the worker free to cancel commands and drain child output.
        let copy = tokio::task::spawn_blocking(move || -> Result<_> {
            require_space(&file.0, bytes, memory)?;
            let dest = File::options()
                .create_new(true)
                .write(true)
                .mode(mode)
                .open(file.path())?;
            dest.set_permissions(fs::Permissions::from_mode(mode))?;
            let cloned = !memory && cache::reflink(&source.file, &dest);
            let skipped = if cloned {
                0
            } else {
                source.copy_to(&dest, deadline)?
            };
            ensure!(dest.metadata()?.len() == bytes, "incomplete fixture copy");
            Ok((file, cloned, skipped))
        });
        let (file, cloned, skipped) = tokio::time::timeout_at(deadline.into(), copy)
            .await
            .context("fixture copy timed out")???;
        self.skipped_bytes.set(self.skipped_bytes.get() + skipped);
        self.forks.set(self.forks.get() + 1);
        self.cloned.set(self.cloned.get() + u64::from(cloned));
        self.fork_time.set(self.fork_time.get() + start.elapsed());
        Ok(file)
    }

    pub fn finish(self) -> Result<Value> {
        let report = json!({"setup_ms":self.setup.as_millis(),"bytes":self.bytes,
               "read_only":self.read_only,"shared":self.shared(),
               "hole_bytes":self.skipped_bytes.get(),
               "copies":self.forks.get(),"reflinks":self.cloned.get(),
               "scratch":self.scratch_copies.is_some(),
               "sum_copy_us":self.fork_time.get().as_micros()});
        #[cfg(target_os = "linux")]
        if let Source::Shared(guard) = self.source {
            ensure!(
                guard.retire(),
                "read-only fixture changed or monitoring was lost"
            );
        }
        Ok(report)
    }
}

fn require_space(dir: &TempDir, bytes: u64, memory: bool) -> Result<()> {
    let reserve = if memory { 8 } else { 96 };
    ensure!(
        crate::system::disk(dir.path())?.1 > reserve * MIB + bytes,
        "insufficient disk space for a private fixture"
    );
    Ok(())
}
