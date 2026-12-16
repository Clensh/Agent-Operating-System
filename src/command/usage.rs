//! Measure one process and the children it waited for. Reading global
//! RUSAGE_CHILDREN across overlapping groups would charge unrelated work.
use std::{io, process::ExitStatus};
use tokio::process::Child;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_pointer_width = "64"
))]
mod linux;

#[derive(Clone, Copy, Default, serde::Serialize)]
pub(crate) struct Cost {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_us: Option<u64>,
    /// Highest single-process resident set, including waited-for children.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_rss_kib: Option<u64>,
    #[serde(skip)]
    pub blocked: bool,
}

impl Cost {
    // A native runner can use several commands. A partial sum could make
    // a CPU-heavy group look idle. Only add measurements present for both.
    pub fn add(self, next: Self) -> Self {
        let cpu_us = self
            .cpu_us
            .zip(next.cpu_us)
            .and_then(|(a, b)| a.checked_add(b));
        let cpu_ms = cpu_us.map(|us| us / 1000).or_else(|| {
            self.cpu_ms
                .zip(next.cpu_ms)
                .and_then(|(a, b)| a.checked_add(b))
        });
        Self {
            cpu_ms,
            cpu_us,
            peak_rss_kib: self
                .peak_rss_kib
                .zip(next.peak_rss_kib)
                .map(|(a, b)| a.max(b)),
            blocked: self.blocked || next.blocked,
        }
    }
}

pub(super) async fn wait(
    child: &mut Child,
    measure: bool,
) -> io::Result<(ExitStatus, Option<Cost>)> {
    #[cfg(target_os = "linux")]
    let cpu = if measure {
        #[cfg(all(
            any(target_arch = "x86_64", target_arch = "aarch64"),
            target_pointer_width = "64"
        ))]
        if let Some(result) = linux::measured_wait(child).await {
            return result;
        }
        // When the kernel ABI or sandbox precludes precise accounting,
        // keep sub-tick commands on Tokio's ordinary cancellation-safe path.
        let grace = std::time::Duration::from_millis(40);
        if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
            return Ok((status?, None));
        }
        before_reap(child).await.map(|ms| Cost {
            cpu_ms: Some(ms),
            ..Cost::default()
        })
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
    let id = child.id()?;
    let fd = pidfd_open(Pid::from_raw(id as i32)?, PidfdFlags::empty()).ok()?;
    let exit = crate::system::readable(fd)?;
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
    fn memory_peak_is_the_largest_measured_process_across_commands() {
        let measured = |kib| Cost {
            peak_rss_kib: Some(kib),
            ..Cost::default()
        };
        let pair = measured(5480).add(measured(7204));
        assert_eq!(pair.peak_rss_kib, Some(7204));
        assert_eq!(pair.add(measured(7000)).peak_rss_kib, Some(7204));
        let unknown = pair.add(Cost::default());
        assert_eq!(unknown.peak_rss_kib, None);
        assert!(
            serde_json::to_value(unknown)
                .unwrap()
                .get("peak_rss_kib")
                .is_none()
        );
    }
    #[test]
    fn combine_whole_command_sequences_before_truncating_the_cost() {
        let half = Cost {
            cpu_ms: Some(0),
            cpu_us: Some(560),
            blocked: true,
            ..Cost::default()
        };
        let other = Cost {
            cpu_ms: Some(0),
            cpu_us: Some(580),
            blocked: false,
            ..Cost::default()
        };
        let both = half.add(other);
        assert!(both.blocked);
        assert_eq!((both.cpu_ms, both.cpu_us), (Some(1), Some(1140)));
        let coarse = Cost {
            cpu_ms: Some(20),
            ..Cost::default()
        };
        let mixed = both.add(coarse);
        assert_eq!((mixed.cpu_ms, mixed.cpu_us), (Some(21), None));
        let unknown = both.add(Cost::default());
        assert_eq!((unknown.cpu_ms, unknown.cpu_us), (None, None));
        let big = Cost {
            cpu_ms: Some(u64::MAX),
            ..Cost::default()
        };
        assert_eq!(big.add(coarse).cpu_ms, None);
    }

    #[test]
    fn only_charge_the_command_and_its_reaped_descendants() {
        let stat = b"721 (some )\xff\nname) Z 47 49 1 4 5 6 7 8 9 10 5 1 16 3 55 56";
        assert_eq!(cpu_millis(stat, 100), Some(250));
        assert_eq!(cpu_millis(stat, 250), Some(100));
        assert_eq!(cpu_millis(stat, 0), None);
        assert_eq!(cpu_millis(b"1 (x) Z", 100), None);
    }
}
