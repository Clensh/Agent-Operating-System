//! Build a deterministic input once per run. Writable copies are private.
//! Readers can share a monitored copy. No consumer gets the producer's file.
mod seed_file;
#[cfg(target_os = "linux")]
mod shared;
mod zeros;
use super::{
    Execution, Scratch, execute, program,
    spec::{Access, Case, Fixture},
};
use crate::{
    command::Expected,
    project::files,
    run::ci::cache::{self, Cache},
};
use anyhow::{Context, Result, ensure};
use seed_file::SeedFile;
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

pub(super) struct Seed<'a> {
    spec: &'a Fixture,
    source: Arc<SeedFile>,
    #[cfg(target_os = "linux")]
    guard: Option<shared::Guard>,
    readers: usize,
    writers: usize,
    checks: usize,
    work: Cache,
    scratch_copies: Option<usize>,
    bytes: u64,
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

impl<'a> Seed<'a> {
    pub async fn prepare(
        task: &Execution<'_, '_>,
        spec: &'a Fixture,
        cases: &[Case],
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
            execute::Check::Runner(None),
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
        let (readers, writers, checks) = spec.counts(cases);
        let mut seed = Self {
            work,
            scratch_copies,
            spec,
            readers,
            writers,
            checks,
            #[cfg(target_os = "linux")]
            guard: None,
            source: Arc::new(SeedFile::new(
                source,
                bytes,
                memory.is_some() && readers + writers > 1,
            )?),
            bytes,
            skipped_bytes: Cell::new(0),
            setup: Duration::ZERO,
            forks: Cell::new(0),
            cloned: Cell::new(0),
            fork_time: Cell::default(),
        };
        // Never share a path without its watches. If this host cannot
        // provide them, each group still gets a read-only private copy.
        #[cfg(target_os = "linux")]
        if readers > 1
            && let Some((guard, pinned)) =
                shared::Guard::watch(seed.copy(true, task.deadline).await?, bytes)
        {
            // Keep the exact file the watches cover open read-only. This
            // also lets a new private copy fit beside the readers in a
            // two-file reservation. No subsequent copy reopens the name.
            seed.source = Arc::new(SeedFile::new(
                pinned,
                bytes,
                memory.is_some() && writers > 1,
            )?);
            seed.guard = Some(guard);
        }
        seed.setup = start.elapsed();
        Ok(seed)
    }

    pub fn slots(&self) -> Option<usize> {
        self.scratch_copies
    }

    pub fn capacity(&self, count: usize) -> usize {
        let private = self.writers + if self.shared() { 0 } else { self.readers };
        count - private + private.min(self.scratch_copies.unwrap_or(private))
    }

    pub fn needs_copy(&self, case: &Case) -> bool {
        match self.spec.access(case) {
            Access::ReadOnly => !self.shared(),
            Access::Private => true,
            Access::None | Access::ExpectStdout => false,
        }
    }

    fn shared(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.guard.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub fn check(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(guard) = &self.guard {
            ensure!(
                guard.unchanged(),
                "read-only fixture changed or monitoring was lost"
            );
        }
        Ok(())
    }

    pub async fn for_case(
        &self,
        case: &Case,
        deadline: Instant,
    ) -> Result<(Option<Input>, execute::Check)> {
        let access = self.spec.access(case);
        let runner = execute::Check::Runner(case.runner);
        if access == Access::None {
            return Ok((None, runner));
        }
        self.check()?;
        if access == Access::ExpectStdout {
            let expected = Expected::new(self.source.file.clone(), self.bytes);
            return Ok((None, execute::Check::Stdout(expected)));
        }
        #[cfg(target_os = "linux")]
        if access == Access::ReadOnly
            && let Some(guard) = &self.guard
        {
            return Ok((Some(guard.input.clone()), runner));
        }
        let input = self.copy(access == Access::ReadOnly, deadline).await?;
        // A reader could have modified the backing file while the copy
        // was in flight. Never start a writer with that copy.
        self.check()?;
        Ok((Some(input), runner))
    }

    async fn copy(&self, read_only: bool, deadline: Instant) -> Result<Input> {
        let source = self.source.clone();
        let start = Instant::now();
        let file = Input(Arc::new(self.work.sandbox()?));
        let bytes = source.bytes;
        let memory = self.scratch_copies.is_some();
        let mode = if read_only { 0o400 } else { 0o600 };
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
                source.check()?;
                0
            } else {
                source.copy_to(&dest, deadline)?
            };
            ensure!(dest.metadata()?.len() == bytes, "incomplete fixture copy");
            Ok((file, cloned, skipped))
        });
        // A timeout cannot stop a blocking syscall. Retain the reserved
        // RAM slot until the bounded copy loop has actually dropped its file.
        let (file, cloned, skipped) = if memory {
            let result = copy.await??;
            ensure!(Instant::now() < deadline, "fixture copy timed out");
            result
        } else {
            tokio::time::timeout_at(deadline.into(), copy)
                .await
                .context("fixture copy timed out")???
        };
        self.skipped_bytes.set(self.skipped_bytes.get() + skipped);
        self.forks.set(self.forks.get() + 1);
        self.cloned.set(self.cloned.get() + u64::from(cloned));
        self.fork_time.set(self.fork_time.get() + start.elapsed());
        Ok(file)
    }

    pub fn finish(self) -> Result<Value> {
        self.source.check()?;
        let report = json!({"setup_ms":self.setup.as_millis(),"bytes":self.bytes,
               "read_only":self.writers==0 && self.readers>0,"shared":self.shared(),
               "writers":self.writers,"readers":self.readers,"stdout_checks":self.checks,
               "hole_bytes":self.skipped_bytes.get(),
               "copies":self.forks.get(),"reflinks":self.cloned.get(),
               "scratch":self.scratch_copies.is_some(),
               "sum_copy_us":self.fork_time.get().as_micros()});
        #[cfg(target_os = "linux")]
        if let Some(guard) = self.guard {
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
