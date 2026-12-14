//! Shared execution boundary for finite terminal steps and durable checks.
use anyhow::{Context, Result};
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
    code: Option<i32>,
    pub reason: String,
    pub stdout: String,
    pub stderr: String,
    pub(crate) clipped: bool,
    elapsed_ms: u128,
}

// Keep the first diagnostic and the end of a failure, even for long builds.
// Always drain the pipes so the command can make progress after the limit.
async fn collect(
    mut pipe: impl AsyncRead + Unpin,
    observe: impl Fn(&[u8]),
) -> std::io::Result<(String, bool)> {
    const HALF: usize = 4096;
    let mut buf = [0; HALF];
    let mut data = Vec::with_capacity(HALF * 2);
    let mut clipped = false;
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        observe(&buf[..n]);
        if data.len() + n > HALF * 2 {
            let removed = data.len() + n - HALF * 2;
            data.drain(HALF..HALF + removed);
            clipped = true;
        }
        data.extend_from_slice(&buf[..n]);
    }
    let text = if clipped {
        format!(
            "{}\n[output truncated]\n{}",
            String::from_utf8_lossy(&data[..HALF]),
            String::from_utf8_lossy(&data[HALF..])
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
    step_observed(command, root, limit, cancel, |_| {}).await
}

pub(crate) async fn step_observed(
    mut command: Command,
    root: &Path,
    limit: Duration,
    cancel: impl Future<Output = ()>,
    observe: impl Fn(&[u8]),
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
        collect(child.stdout.take().unwrap(), &observe),
        collect(child.stderr.take().unwrap(), &observe),
    ));
    let ((ok, code, reason), read) = {
        let finish = async {
            tokio::select! {
                result=child.wait() => {
                    let status = result?;
                    Ok::<_, std::io::Error>((status.success(),status.code(),status.to_string()))
                },
                _=time::sleep(limit) => Ok((false,None,"Time limit exceeded".into())),
                _=cancel => Ok((false,None,"Cancelled".into())),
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
        reason,
        stdout,
        stderr,
        clipped: a || b,
        elapsed_ms: start.elapsed().as_millis(),
    })
}
