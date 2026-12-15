//! Build a deterministic input once per run. Writable copies are private.
//! Readers can share a monitored copy. No consumer gets the producer's file.
mod seed_file;
#[cfg(target_os = "linux")]
mod shared;
mod source;
mod zeros;
use super::{
    Execution, Scratch, execute, program,
    spec::{Access, Case, Fixture, IndexKind},
};
use crate::{
    command::{Expected, document, records::Index},
    project::files,
    run::ci::cache::{self, Cache},
};
use anyhow::{Context, Result, ensure};
use seed_file::SeedFile;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    fs::{self, File},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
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
    index: Option<Expected>,
    work: Option<Cache>,
    project: Option<source::Reference<'a>>,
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
        index: Option<IndexKind>,
    ) -> Result<Self> {
        let start = Instant::now();
        let runner = task.runner;
        let memory = scratch.and_then(Scratch::memory).filter(|_| spec.scratch);
        let (readers, writers, checks) = spec.counts(cases);
        let work = if spec.path.is_some() && readers + writers == 0 {
            None
        } else if let Some((dir, _)) = memory {
            Some(Cache::temporary(dir.to_path_buf())?)
        } else {
            let cache = Cache::open(runner.paths, runner.root)?;
            let _ = cache.trim();
            Some(cache)
        };
        let limit = spec.max_mib * MIB;
        let (project, source) = if let Some(path) = spec.path.as_deref() {
            let (reference, file) = source::Reference::open(task.dir, path, limit)?;
            (Some(reference), file)
        } else {
            let file = source::generate(
                task,
                spec.argv.as_deref().context("missing fixture command")?,
                work.as_ref().context("missing fixture workspace")?,
                limit,
                memory.is_some(),
            )
            .await?;
            (None, file)
        };
        let bytes = source.metadata()?.len();
        ensure!((1..=limit).contains(&bytes), "fixture size changed");
        // Project inputs occupy no scratch. A generated input needs one
        // slot for its unlinked source, even without private consumers.
        let scratch_copies =
            memory.map(|(_, mib)| (mib / spec.max_mib) as usize - usize::from(project.is_none()));
        let mut seed = Self {
            work,
            project,
            scratch_copies,
            spec,
            readers,
            writers,
            checks,
            index: None,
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
            && !(seed.project.is_some() && writers > 0 && scratch_copies == Some(1))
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
            if seed.project.is_some() {
                seed.scratch_copies = seed.scratch_copies.map(|slots| slots - 1);
            }
            seed.guard = Some(guard);
        }
        if let Some(kind) = index {
            let max_mib = spec.max_mib;
            let deadline = task.deadline;
            let source = seed.source.clone();
            let index =
                tokio::task::spawn_blocking(move || -> Result<_> {
                    let index =
                        match kind {
                            IndexKind::Records(separator) => Expected::Records(Arc::new(
                                Index::load(&source.file, bytes, separator, deadline)?,
                            )),
                            IndexKind::Json => Expected::Document(Arc::new(document::Plan::load(
                                &source.file,
                                bytes,
                                max_mib,
                                deadline,
                            )?)),
                        };
                    source.check()?;
                    Ok(index)
                })
                .await??;
            ensure!(Instant::now() < deadline, "fixture index setup timed out");
            seed.check()?;
            seed.index = Some(index);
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
            _ => false,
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
        if access.index().is_some() {
            let index = self.index.clone().context("missing fixture index")?;
            return Ok((None, execute::Check::Stdout(index)));
        }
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
        let file = Input(Arc::new(
            self.work
                .as_ref()
                .context("missing fixture workspace")?
                .sandbox()?,
        ));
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
        if let Some(file) = &self.project {
            file.check()?;
        }
        let mut report = json!({"setup_ms":self.setup.as_millis(),"setup_us":self.setup.as_micros(),"bytes":self.bytes,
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
        match self.index {
            Some(Expected::Records(index)) => report["record_index"] = index.report(),
            Some(Expected::Document(index)) => report["json_index"] = index.report(),
            _ => {}
        }
        if self.project.is_some() {
            report["source"] = json!("project");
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
