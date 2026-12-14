//! Measure one process and the children it waited for. Reading global
//! RUSAGE_CHILDREN across overlapping groups would charge unrelated work.
use std::{io, process::ExitStatus};
use tokio::process::Child;

pub(super) async fn wait(
    child: &mut Child,
    measure: bool,
) -> io::Result<(ExitStatus, Option<u64>)> {
    #[cfg(target_os = "linux")]
    let cpu = if measure {
        // Sub-tick readings are too coarse for short tests. Keep those
        // on the ordinary wait path without another descriptor or proc read.
        // Tokio's child wait is cancellation safe.
        let grace = std::time::Duration::from_millis(40);
        if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
            return Ok((status?, None));
        }
        before_reap(child).await
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let cpu = {
        let _ = measure;
        None
    };
    Ok((child.wait().await?, cpu))
}

#[cfg(target_os = "linux")]
async fn before_reap(child: &Child) -> Option<u64> {
    use rustix::process::{Pid, PidfdFlags, pidfd_open};
    use tokio::io::{Interest, unix::AsyncFd};
    let id = child.id()?;
    let fd = pidfd_open(Pid::from_raw(id as i32)?, PidfdFlags::empty()).ok()?;
    // SAFETY: pidfd_open returned a new OwnedFd. Move it into AsyncFd
    // without leaking, replacing or closing its descriptor. No other owner
    // can change the fd during registration or the readiness wait.
    let exit = unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) }.ok()?;
    // The ordinary child wait below is the sole reaper. On missing procfs,
    // descriptors or counters the exit status remains authoritative.
    let _ready = exit.readable().await.ok()?;
    let raw = std::fs::read(format!("/proc/{id}/stat")).ok()?;
    cpu_millis(&raw, rustix::param::clock_ticks_per_second())
}

#[cfg(any(test, target_os = "linux"))]
fn cpu_millis(stat: &[u8], hz: u64) -> Option<u64> {
    // The command name may contain spaces, newlines, ')' and non-UTF8.
    let end = stat.iter().rposition(|&b| b == b')')?;
    let fields = std::str::from_utf8(&stat[end + 1..]).ok()?;
    let mut time = fields.split_ascii_whitespace().skip(11); // fields 14–17
    let mut ticks = 0u64;
    for _ in 0..4 {
        ticks = ticks.checked_add(time.next()?.parse().ok()?)?;
    }
    ticks.checked_mul(1000)?.checked_div(hz)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_charge_the_command_and_its_reaped_descendants() {
        let stat = b"721 (some )\xff\nname) Z 47 49 1 4 5 6 7 8 9 10 5 1 16 3 55 56";
        assert_eq!(cpu_millis(stat, 100), Some(250));
        assert_eq!(cpu_millis(stat, 250), Some(100));
        assert_eq!(cpu_millis(stat, 0), None);
        assert_eq!(cpu_millis(b"1 (x) Z", 100), None);
    }
}
