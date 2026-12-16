//! Carry at most one comparison point per opted-in pool. The runner must
//! have passed and shown a whole-group wait before any new advice is stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
struct Reading {
    workers: u8,
    ms: u32,
    cpu_us: u64,
    reported: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
enum Rate {
    Ordinary,
    Half,
    Quarter,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
pub(in crate::run::ci) struct Advice {
    anchor: Reading,
    rate: Rate,
    hold: u8,
}

const HOLD: u8 = 3;

impl Reading {
    fn valid(self) -> bool {
        (1..=64).contains(&self.workers)
            && (1000..=super::super::MAX_TEST_MS).contains(&u64::from(self.ms))
            && self.cpu_us > 0
            && self.cpu_us <= u64::from(self.ms) * u64::from(self.workers) * 200
    }
}

impl Advice {
    pub(in crate::run::ci) fn share(self) -> Option<usize> {
        match self.rate {
            Rate::Ordinary => None,
            Rate::Half => Some(500),
            Rate::Quarter => Some(250),
        }
    }

    pub(in crate::run::ci) fn valid(self) -> bool {
        self.anchor.valid()
            && self.hold <= HOLD
            && match self.rate {
                Rate::Ordinary => self.hold > 0,
                Rate::Half => true,
                Rate::Quarter => self.hold == 0 && self.anchor.workers > 1,
            }
    }

    pub(in crate::run::ci) fn observe(
        previous: Option<Self>,
        result: &serde_json::Value,
        max: usize,
    ) -> Option<Self> {
        if result["observed_wait"] != true || result["ok"] != true {
            return None;
        }
        let pool = &result["worker_pool"];
        let reading = Reading {
            workers: pool["workers"].as_u64()?.try_into().ok()?,
            ms: result["elapsed_ms"].as_u64()?.try_into().ok()?,
            cpu_us: pool["measured_cpu_us"].as_u64()?,
            reported: result["reported_tests"].as_u64(),
        };
        if !reading.valid() || usize::from(reading.workers) > max {
            return None;
        }
        let next = Self::after(previous, reading, pool["spare_cpu"].as_bool()?, max);
        next.valid().then_some(next)
    }

    fn after(previous: Option<Self>, now: Reading, spare: bool, max: usize) -> Self {
        let start = Self {
            anchor: now,
            rate: Rate::Half,
            hold: 0,
        };
        let Some(old) = previous else {
            return start;
        };
        let base = old.anchor;
        // A different report or a tighter limit cannot demonstrate a gain.
        if now.reported != base.reported || now.workers < base.workers {
            return start;
        }
        if old.hold > 0 {
            if old.hold == 1 || now.workers != base.workers {
                return start;
            }
            return Self {
                hold: old.hold - 1,
                ..old
            };
        }
        if now.workers == base.workers {
            return start;
        }

        // Do not pay for more workers forever just because they sleep.
        // Require at least 10% less time and at most 50% more total CPU.
        let elapsed = u64::from(now.ms);
        let before = u64::from(base.ms);
        let cpu = u128::from(now.cpu_us);
        let budget = u128::from(base.cpu_us);
        if elapsed * 10 > before * 9
            || cpu * 2 > budget * 3
            || (old.rate == Rate::Quarter && !spare)
        {
            let rate = if old.rate == Rate::Quarter {
                Rate::Half
            } else {
                Rate::Ordinary
            };
            return Self {
                anchor: base,
                rate,
                hold: HOLD,
            };
        }
        // A second increase needs a clear benefit under the wider load.
        if old.rate == Rate::Half
            && spare
            && usize::from(now.workers) < max
            && elapsed * 4 <= before * 3
            && cpu * 4 <= budget * 5
        {
            return Self {
                anchor: now,
                rate: Rate::Quarter,
                hold: 0,
            };
        }
        old
    }
}

#[cfg(test)]
mod tests;
