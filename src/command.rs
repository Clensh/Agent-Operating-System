//! Shared execution boundary for finite terminal steps and durable checks.
mod usage;
use anyhow::{Context, Result, ensure};
use rustix::process::{Pid, Signal, kill_process_group};
use serde::Serialize;
use std::{
    future::Future,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time,
};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Log,
    Discovery,
}

// Keep the first diagnostic and the end of a failure, even for long builds.
// Always drain the pipes so the command can make progress after the limit.
async fn collect(
    mut pipe: impl AsyncRead + Unpin,
    observe: impl Fn(&[u8]),
    format: Format,
) -> std::io::Result<(String, bool)> {
    let half = if format == Format::Discovery {
        512 * 1024
    } else {
        4096
    };
    let mut buf = [0; 4096];
    let mut data = Vec::new();
    let mut clipped = false;
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        if format == Format::Log {
            observe(&buf[..n]);
        } else if clipped || data.len() + n > half * 2 {
            // A partial plan must never become executable. Keep draining.
            clipped = true;
            continue;
        }
        if data.len() + n > half * 2 {
            let removed = data.len() + n - half * 2;
            data.drain(half..half + removed);
            clipped = true;
        }
        data.extend_from_slice(&buf[..n]);
    }
    let text = if format == Format::Discovery {
        if clipped {
            String::new()
        } else {
            // Lossy conversion could turn a malformed path into a different command.
            String::from_utf8(data)
                .map_err(|_| std::io::Error::other("discovery stdout must be UTF-8"))?
        }
    } else if clipped {
        format!(
            "{}\n[output truncated]\n{}",
            String::from_utf8_lossy(&data[..half]),
            String::from_utf8_lossy(&data[half..])
        )
    } else {
        String::from_utf8_lossy(&data).into_owned()
    };
    Ok((text, clipped))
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
