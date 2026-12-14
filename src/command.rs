//! Shared execution boundary for finite terminal steps and durable checks.
mod capture;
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

#[derive(Serialize)]
pub(crate) struct Output {
    pub ok: bool,
    pub(crate) code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    pub reason: String,
    pub stdout: String,
    pub stderr: String,
    pub(crate) clipped: bool,
    elapsed_ms: u128,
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
    execute(command, root, limit, cancel, |_| {}, Format::Log, false).await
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
        observe,
        Format::Discovery,
        false,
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

pub(crate) async fn step_observed(
    command: Command,
    root: &Path,
    limit: Duration,
    cancel: impl Future<Output = ()>,
    observe: impl Fn(&[u8]),
) -> Result<Output> {
    execute(command, root, limit, cancel, observe, Format::Log, true).await
}

async fn execute(
    mut command: Command,
    root: &Path,
    limit: Duration,
    cancel: impl Future<Output = ()>,
    observe: impl Fn(&[u8]),
    format: Format,
    measure: bool,
) -> Result<Output> {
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
    let group =
        Group(Pid::from_raw(child.id().context("missing pid")? as i32).context("invalid pid")?);
    // Own the readers inside this future. Dropping a cancelled check closes
    // both pipes, even if a descendant has moved into another process group.
    let mut logs = Box::pin(futures_util::future::join(
        collect(child.stdout.take().unwrap(), &observe, format),
        collect(child.stderr.take().unwrap(), &observe, Format::Log),
    ));
    let ((ok, code, reason, cpu_ms), read) = {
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
    drop(group);
    let _ = child.wait().await;
    let read = match read {
        Some(read) => Some(read),
        None => time::timeout(Duration::from_millis(500), logs).await.ok(),
    };
    let ((stdout, a), (stderr, b)) = match read {
        Some((a, b)) => (a?, b?),
        None => (
            ("Log pipes remained open".into(), true),
            (String::new(), true),
        ),
    };
    Ok(Output {
        ok,
        code,
        cpu_ms,
        reason,
        stdout,
        stderr,
        clipped: a || (b && format == Format::Log),
        elapsed_ms: start.elapsed().as_millis(),
    })
}
