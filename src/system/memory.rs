//! Share one unit convention and one reading between the console and job
//! admission. An unavailable counter is distinct from a measured zero.
#[derive(Default)]
pub(super) struct Memory {
    pub total: Option<u64>,
    pub available: Option<u64>,
}

#[cfg(target_os = "macos")]
pub(super) fn sample() -> Memory {
    super::darwin::memory()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn sample() -> Memory {
    super::counters::report("/proc/meminfo").map_or_else(|_| Memory::default(), |data| parse(&data))
}

#[cfg(any(test, not(target_os = "macos")))]
fn parse(data: &str) -> Memory {
    let mut m = Memory::default();
    for line in data.lines() {
        let (output, value) = if let Some(value) = line.strip_prefix("MemAvailable:") {
            (&mut m.available, value)
        } else if let Some(value) = line.strip_prefix("MemTotal:") {
            (&mut m.total, value)
        } else {
            continue;
        };
        let mut fields = value.split_ascii_whitespace();
        let kib = fields.next().and_then(|v| v.parse::<u64>().ok());
        if fields.next() == Some("kB") {
            *output = kib.and_then(|n| n.checked_mul(1024));
        }
        if m.available.is_some() && m.total.is_some() {
            break;
        }
    }
    m
}

// Free already includes speculative pages. Estimate the reusable part of
// the file cache by capping it at inactive pages. Avoid double-counting
// purgeable pages, and never add swap or compressed memory to this budget.
#[cfg(any(test, target_os = "macos"))]
pub(super) fn reclaimable(free: u32, speculative: u32, inactive: u32, file: u32) -> u64 {
    u64::from(free) + u64::from(inactive.min(file.saturating_sub(speculative)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_units_and_missing_fields_are_distinct() {
        let m = parse("MemTotal: 1048576 kB\nMemFree: 1 kB\nMemAvailable: 0 kB\n");
        assert_eq!(m.total, Some(1 << 30));
        assert_eq!(m.available, Some(0));
        for data in [
            "",
            "MemAvailable: 3 B",
            "MemAvailable: 9000000000000000000 kB",
        ] {
            assert_eq!(parse(data).available, None);
        }
    }

    #[test]
    fn mac_estimate_never_counts_speculative_pages_twice() {
        assert_eq!(reclaimable(90, 12, 340, 256), 334);
        assert_eq!(reclaimable(90, 12, 140, 256), 230);
        assert_eq!(reclaimable(90, 12, 140, 10), 90);
        assert_eq!(
            reclaimable(u32::MAX, 0, u32::MAX, u32::MAX),
            2 * u64::from(u32::MAX)
        );
    }
}
