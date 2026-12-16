//! Shared execution boundary for finite terminal steps and durable checks.
pub(crate) mod assertions;
pub(crate) use bytes::batch::MAX_CHECKS as MAX_BYTE_CHECKS;
mod bytes;
mod capture;
mod compare;
pub(crate) mod document;
mod pipe;
pub(crate) mod records;
pub(crate) use compare::Expected;
mod usage;
use anyhow::{Context, Result, ensure};
use capture::{Format, collect};
use rustix::process::{Pid, Signal, kill_process_group};
use serde::Serialize;
use std::{
    future::Future,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{process::Command, time};
pub(crate) use usage::Cost;

// The largest per-stream suffix a rolling observer may retain.
pub(crate) const LOG_WINDOW: usize = 4096;
// A pipe can skip a large backlog only after this many observed bytes.
pub(crate) const OBSERVED_PREFIX: usize = 512 << 10;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stream {
    Stdout,
    Stderr,
}

#[derive(Serialize)]
pub(crate) struct Output {
    pub ok: bool,
    pub(crate) code: Option<i32>,
    #[serde(flatten)]
    pub cost: Cost,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_check: Option<compare::Comparison>,
    pub reason: String,
    pub stdout: String,
    pub stderr: String,
    pub(crate) clipped: bool,
    pub elapsed_ms: u128,
}

// Also fire if the enclosing CLI future is cancelled by an interrupt.
struct Group(Pid);
impl Drop for Group {
    fn drop(&mut self) {
        let _ = kill_process_group(self.0, Signal::KILL);
    }
}

pub(crate) async fn step(
    command: Command,
    root: &Path,
    limit: Duration,
    cancel: impl Future<Output = ()>,
) -> Result<Output> {
    execute(command, root, limit, cancel, |_, _| {}, Route::Direct).await
}

pub(crate) async fn discover(
    command: Command,
    root: &Path,
    limit: Duration,
    observe: impl Fn(&[u8]),
) -> Result<String> {
    let out = execute(
        command,
        root,
        limit,
        std::future::pending(),
        |_, data| observe(data),
        Route::Discovery,
    )
    .await?;
    ensure!(
        out.ok,
        "test discovery failed ({})\n{}",
        out.reason,
        out.stderr
    );
    ensure!(
        !out.clipped,
        "missing or oversized test discovery response (maximum 1 MiB)"
    );
    Ok(out.stdout)
}

/// Observers receive rolling updates. The interior of a clipped log may
/// be omitted once an entire replacement window is available.
pub(crate) async fn step_observed(
    command: Command,
    root: &Path,
    limit: Duration,
    expected: Option<Expected>,
    observe: impl Fn(Stream, &[u8]),
) -> Result<Output> {
    execute(
        command,
        root,
        limit,
        std::future::pending(),
        observe,
        Route::Step(expected),
    )
    .await
}

enum Route {
    Direct,
    Discovery,
    Step(Option<Expected>),
}

async fn execute(
    mut command: Command,
    root: &Path,
    limit: Duration,
    cancel: impl Future<Output = ()>,
    observe: impl Fn(Stream, &[u8]),
    route: Route,
) -> Result<Output> {
    let (format, measure, expected) = match route {
        Route::Direct => (Format::Log, false, None),
        Route::Discovery => (Format::Discovery, false, None),
        Route::Step(expected) => (Format::Log, true, expected),
    };
    let comparing = expected.is_some();
    let start = Instant::now();
    let mut child = command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .context("could not start task")?;
    let id = child.id().context("missing pid")?;
    let group = Group(Pid::from_raw(id as i32).context("invalid pid")?);
    let producer = pipe::Producer::new(id);
    // Own the readers inside this future. Dropping a cancelled check closes
    // both pipes, even if a descendant has moved into another process group.
    let stdout = child.stdout.take().unwrap();
    let output = async {
        if let Some(expected) = expected {
            let comparison = expected.check(stdout).await?;
            return std::io::Result::Ok((String::new(), false, Some(comparison)));
        }
        let (log, clipped) = collect(
            stdout,
            |data| observe(Stream::Stdout, data),
            format,
            &producer,
        )
        .await?;
        Ok((log, clipped, None))
    };
    let mut logs = Box::pin(futures_util::future::join(
        output,
        collect(
            child.stderr.take().unwrap(),
            |data| observe(Stream::Stderr, data),
            Format::Log,
            &producer,
        ),
    ));
    let ((mut ok, code, mut reason, cost), read) = {
        let finish = async {
            tokio::select! {
                result=usage::wait(&mut child, measure) => {
                    let (status,cpu) = result?;
                    Ok::<_, std::io::Error>((status.success(),status.code(),status.to_string(),cpu))
                },
                _=time::sleep(limit) => Ok((false,None,"Time limit exceeded".into(),None)),
                _=cancel => Ok((false,None,"Cancelled".into(),None)),
            }
        };
        tokio::pin!(finish);
        tokio::select! {
            result = &mut finish => (result?, None),
            early = &mut logs => (finish.await?, Some(early)),
        }
    };
    // Buffered data can outlive the child. Never sample a recycled PID.
    producer.finished();
    drop(group);
    let _ = child.wait().await;
    let read = match read {
        Some(read) => Some(read),
        None => time::timeout(Duration::from_millis(500), logs).await.ok(),
    };
    let ((stdout, a, stdout_check), (stderr, b)) = match read {
        Some((a, b)) => (a?, b?),
        None => (
            ("Log pipes remained open".into(), true, None),
            (String::new(), true),
        ),
    };
    let stdout_check = match stdout_check {
        Some(receipt) => receipt.finish(start + limit).await?,
        None => None,
    };
    if comparing && ok {
        if let Some(check) = &stdout_check {
            if let Some(message) = check.failure() {
                ok = false;
                reason = message;
            }
        } else {
            ok = false;
            reason = if start.elapsed() >= limit {
                "Time limit exceeded"
            } else {
                "stdout comparison incomplete"
            }
            .into();
        }
    }
    Ok(Output {
        ok,
        stdout_check,
        code,
        cost: cost.unwrap_or_default(),
        reason,
        stdout,
        stderr,
        clipped: a || (b && format == Format::Log),
        elapsed_ms: start.elapsed().as_millis(),
    })
}
