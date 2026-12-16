//! Compare only complete timings of successful cases in the same inventory.
//! Persist at most three numbers, independent of the test inventory size.
use super::super::report::{MAX_CASE_SECONDS, MAX_CASES};

#[derive(Debug, Clone, Copy, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct Times {
    sum_us: u64,
    max_us: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p95_us: Option<u64>,
}

impl Times {
    pub(super) fn from_report(record: &serde_json::Value) -> Option<Self> {
        let passed = record["reported_tests"].as_u64()?;
        let times = Self::from_junit(&record["junit"], Some(passed))?;
        times.valid(passed).then_some(times)
    }

    pub(super) fn from_junit(record: &serde_json::Value, count: Option<u64>) -> Option<Self> {
        let n = count?;
        if record["timed"].as_u64()? != n || record["passed"].as_u64()? != n {
            return None;
        }
        Some(Self {
            sum_us: record["case_us"].as_u64()?,
            max_us: record["slowest_us"].as_u64()?,
            // With a hundred cases at least five lie beyond this rank.
            p95_us: if n >= 100 {
                Some(record["p95_us"].as_u64()?)
            } else {
                None
            },
        })
    }

    pub(super) fn valid(self, passed: u64) -> bool {
        (1..=u64::from(MAX_CASES)).contains(&passed)
            && self.max_us <= self.sum_us
            && self.max_us <= MAX_CASE_SECONDS * 1_000_000
            && self.sum_us <= self.max_us * passed
            && match self.p95_us {
                None => passed < 100,
                Some(t) => {
                    let tail = passed / 20;
                    passed >= 100
                        && t <= self.max_us
                        && self.sum_us >= t * tail + self.max_us
                        && self.sum_us <= t * (passed - tail) + self.max_us * tail
                }
            }
    }

    // Only allow a wider trial if a meaningful part of the command
    // remains even without the longest test. Reject nested or unrelated
    // clocks that substantially exceed the runner's available worker time.
    pub(super) fn supports_pair(self, us: u128, workers: usize, cpu_us: u64, half: u16) -> bool {
        let total = u128::from(self.sum_us);
        let longest = u128::from(self.max_us);
        // One worker can consume at most 3/8 of the full quota.
        // Two workers can keep using at most 3/4 of it together.
        let allowance = us * 3 * workers as u128 * u128::from(half);
        (1..=2).contains(&workers)
            && longest * 2 <= us
            && total >= longest + us.div_ceil(2)
            && total * 8 <= us * workers as u128 * 9
            && u128::from(cpu_us) * 4000 <= allowance
    }

    pub(super) fn regressed(self, base: Self) -> bool {
        // Both absolute and relative guards exclude rounding noise and
        // small variations on very short tests. Never add overlapping
        // case times to the command's elapsed time or CPU charge.
        let sum = self.sum_us.saturating_sub(base.sum_us);
        let peak = self.max_us.saturating_sub(base.max_us);
        let tail = self.p95_us.zip(base.p95_us).is_some_and(|(new, old)| {
            let change = new.saturating_sub(old);
            change >= 25_000 && change > old / 2
        });
        (sum >= 250_000 && sum > base.sum_us / 4)
            || (peak >= 100_000 && peak > base.max_us / 2)
            || tail
    }
}
