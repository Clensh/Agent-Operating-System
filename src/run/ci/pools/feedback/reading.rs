//! Validate observations before using them as a baseline for a wider pool.
//! Stored observations go through the same bounds on the next launch.
use super::super::{sample, timing::Times};
use crate::run::ci::{MAX_TEST_MS, report::Inventory};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
pub(super) struct Reading {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) inventory: Option<Inventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) times: Option<Times>,
    pub(super) workers: u8,
    pub(super) ms: u32,
    pub(super) cpu_us: u64,
    pub(super) reported: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pair_millicores: Option<u16>,
}

impl Reading {
    pub(super) fn from_result(result: &serde_json::Value, max: usize) -> Option<Self> {
        if result["observed_wait"] != true || result["ok"] != true {
            return None;
        }
        let pool = &result["worker_pool"];
        let inventory = match result.get("junit") {
            None => None,
            Some(j) => Some(j["inventory_sha256"].as_str()?.to_owned().try_into().ok()?),
        };
        let reported = result["reported_tests"].as_u64();
        let times = Times::from_junit(&result["junit"], reported);
        let reading = Self {
            inventory,
            workers: pool["workers"].as_u64()?.try_into().ok()?,
            ms: result["elapsed_ms"].as_u64()?.try_into().ok()?,
            cpu_us: pool["measured_cpu_us"].as_u64()?,
            times,
            reported,
            pair_millicores: match pool.get("pair_millicores") {
                None => None,
                Some(n) => Some(n.as_u64()?.try_into().ok()?),
            },
        };
        if !reading.valid() || usize::from(reading.workers) > max {
            return None;
        }
        Some(reading)
    }

    pub(super) fn strong_gain(self, before: Self) -> bool {
        u64::from(self.ms) * 4 <= u64::from(before.ms) * 3
            && u128::from(self.cpu_us) * 4 <= u128::from(before.cpu_us) * 5
    }

    fn elapsed_us(self) -> u128 {
        u128::from(self.ms) * 1000
    }

    pub(super) fn could_be_spare(self) -> bool {
        self.pair_millicores.is_none()
            && sample::spare_for_quarter(self.cpu_us, self.elapsed_us() * u128::from(self.workers))
    }

    pub(super) fn valid(self) -> bool {
        (1..=64).contains(&self.workers)
            && (1000..=MAX_TEST_MS).contains(&u64::from(self.ms))
            && self.cpu_us > 0
            && (self.inventory.is_none() || self.reported.is_some_and(|count| count > 0))
            && self.times.is_none_or(|t| {
                self.inventory.is_some() && self.reported.is_some_and(|n| t.valid(n))
            })
            && self
                .pair_millicores
                .is_none_or(|s| (250..500).contains(&s) && self.workers <= 2)
            && (sample::within_budget(
                self.cpu_us,
                self.elapsed_us(),
                usize::from(self.workers),
                self.pair_millicores,
            ) || self
                .times
                .zip(self.pair_millicores)
                .is_some_and(|(t, split)| {
                    t.supports_pair(
                        self.elapsed_us(),
                        usize::from(self.workers),
                        self.cpu_us,
                        split,
                    )
                }))
    }
}
