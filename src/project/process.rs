//! Bound reads from repository tools by time and data. A stalled filter or a
//! child retaining stdout must not block a console inspection slot forever.
use anyhow::{Context, Result, ensure};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::{Pid, Signal, kill_process_group},
};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

fn read(
    child: &mut Child,
    mut remaining_bytes: usize,
    deadline: Instant,
    mut accept: impl FnMut(&[u8]) -> Result<()>,
) -> Result<ExitStatus> {
    let mut pipe = child.stdout.take().context("missing output pipe")?;

    let mut buf = [0; 16384];
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("command timed out")?;
        let timeout =
            Timespec::try_from(remaining).map_err(|_| anyhow::anyhow!("timeout out of range"))?;
        let mut fds = [PollFd::new(&pipe, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Err(rustix::io::Errno::INTR) => continue,
            result => ensure!(result? > 0, "command timed out"),
        }
        let count = pipe.read(&mut buf)?;
        if count == 0 {
            break;
        }
        ensure!(
            count <= remaining_bytes,
            "command output exceeded safety budget"
        );
        remaining_bytes -= count;
        accept(&buf[..count])?;
    }
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        ensure!(
            Instant::now() < deadline,
            "command timed out after closing stdout"
        );
        std::thread::sleep(Duration::from_micros(250));
    }
}

pub(super) fn capture(
    command: &mut Command,
    max: usize,
    limit: Duration,
) -> Result<(ExitStatus, Vec<u8>)> {
    capture_input(command, Stdio::null(), max, limit)
}

pub(super) fn capture_input(
    command: &mut Command,
    input: Stdio,
    max: usize,
    limit: Duration,
) -> Result<(ExitStatus, Vec<u8>)> {
    let mut data = Vec::new();
    let status = stream(command, input, max, limit, |chunk| {
        data.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok((status, data))
}

pub(super) fn stream(
    command: &mut Command,
    input: Stdio,
    max: usize,
    limit: Duration,
    accept: impl FnMut(&[u8]) -> Result<()>,
) -> Result<ExitStatus> {
    let mut child = command
        .process_group(0)
        .stdin(input)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot start repository tool")?;
    let result = read(&mut child, max, Instant::now() + limit, accept);
    if result.is_err() {
        if let Some(pid) = Pid::from_raw(child.id() as i32) {
            let _ = kill_process_group(pid, Signal::KILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excessive_and_stalled_output_cannot_occupy_a_reader() {
        let short = Duration::from_secs(2);
        let mut excessive = Command::new("printf");
        excessive.arg("12345");
        assert!(
            capture(&mut excessive, 4, short)
                .unwrap_err()
                .to_string()
                .contains("budget")
        );
        let mut stalled = Command::new("sh");
        stalled.args(["-c", "sleep 10 & wait"]);
        assert!(
            capture(&mut stalled, 32, Duration::from_millis(30))
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
}
