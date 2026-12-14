//! Build a deterministic input once per run, then give every independent
//! group its own writable inode. A seed is never published or reused.
use super::{Execution, execute, program};
use crate::{
    project::files,
    run::{
        ci::cache::{self, Cache},
        valid_argv,
    },
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    fs::{self, File},
    io::Write,
    os::unix::fs::{FileExt, MetadataExt, PermissionsExt},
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
}

impl Spec {
    pub fn validate(&self) -> Result<()> {
        ensure!(valid_argv(&self.argv), "invalid fixture command");
        ensure!(
            (1..=256).contains(&self.max_mib),
            "fixture max_mib must be 1–256"
        );
        Ok(())
    }
}

pub(super) struct Seed {
    work: Cache,
    source: Arc<File>,
    bytes: u64,
    setup: Duration,
    forks: Cell<u64>,
    cloned: Cell<u64>,
    fork_time: Cell<Duration>,
}

pub(super) struct PrivateFile(TempDir);

impl PrivateFile {
    pub fn path(&self) -> PathBuf {
        self.0.path().join(NAME)
    }
}

impl Seed {
    pub async fn prepare(task: &Execution<'_, '_>, spec: &Spec) -> Result<Self> {
        let start = Instant::now();
        let runner = task.runner;
        let work = Cache::open(runner.paths, runner.root)?;
        let _ = work.trim();
        let staging = work.sandbox()?;
        let path = staging.path().join(NAME);
        let limit = spec.max_mib * MIB;
        require_space(&staging, limit)?;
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
        Ok(Self {
            work,
            source: Arc::new(source),
            bytes,
            setup: start.elapsed(),
            forks: Cell::new(0),
            cloned: Cell::new(0),
            fork_time: Cell::default(),
        })
    }

    pub async fn fork(&self, deadline: Instant) -> Result<PrivateFile> {
        let start = Instant::now();
        let file = PrivateFile(self.work.sandbox()?);
        let source = self.source.clone();
        let bytes = self.bytes;
        // A filesystem without reflinks may have to read the entire seed.
        // Leave the worker free to cancel commands and drain child output.
        let copy = tokio::task::spawn_blocking(move || -> Result<_> {
            require_space(&file.0, bytes)?;
            let mut dest = File::create_new(file.path())?;
            dest.set_permissions(fs::Permissions::from_mode(0o600))?;
            let cloned = cache::reflink(&source, &dest);
            if !cloned {
                let mut buf = vec![0; bytes.min(128 * 1024) as usize];
                let mut offset = 0;
                while offset < bytes {
                    ensure!(Instant::now() < deadline, "fixture copy timed out");
                    let n = (bytes - offset).min(buf.len() as u64) as usize;
                    source.read_exact_at(&mut buf[..n], offset)?;
                    dest.write_all(&buf[..n])?;
                    offset += n as u64;
                }
            }
            ensure!(dest.metadata()?.len() == bytes, "incomplete fixture copy");
            Ok((file, cloned))
        });
        let (file, cloned) = tokio::time::timeout_at(deadline.into(), copy)
            .await
            .context("fixture copy timed out")???;
        self.forks.set(self.forks.get() + 1);
        self.cloned.set(self.cloned.get() + u64::from(cloned));
        self.fork_time.set(self.fork_time.get() + start.elapsed());
        Ok(file)
    }

    pub fn report(&self) -> Value {
        json!({"setup_ms":self.setup.as_millis(),"bytes":self.bytes,
               "copies":self.forks.get(),"reflinks":self.cloned.get(),
               "sum_copy_us":self.fork_time.get().as_micros()})
    }
}

fn require_space(dir: &TempDir, bytes: u64) -> Result<()> {
    ensure!(
        crate::system::disk(dir.path())?.1 > 96 * MIB + bytes,
        "insufficient disk space for a private fixture"
    );
    Ok(())
}
