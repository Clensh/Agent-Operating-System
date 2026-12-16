//! Carry at most one comparison point per opted-in pool. The runner must
//! have passed and shown a whole-group wait before any new advice is stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
struct Reading {
    workers: u8,
    ms: u32,
    cpu_us: u64,
    reported: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pair_millicores: Option<u16>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ceiling: Option<u8>,
}

const HOLD: u8 = 3;

impl Reading {
    fn strong_gain(self, before: Self) -> bool {
        u64::from(self.ms) * 4 <= u64::from(before.ms) * 3
            && u128::from(self.cpu_us) * 4 <= u128::from(before.cpu_us) * 5
    }

    fn elapsed_us(self) -> u128 {
        u128::from(self.ms) * 1000
    }

    fn could_be_spare(self) -> bool {
        self.pair_millicores.is_none()
            && super::sample::spare_for_quarter(
                self.cpu_us,
                self.elapsed_us() * u128::from(self.workers),
            )
    }

    fn valid(self) -> bool {
        (1..=64).contains(&self.workers)
            && (1000..=super::super::MAX_TEST_MS).contains(&u64::from(self.ms))
            && self.cpu_us > 0
            && self
                .pair_millicores
                .is_none_or(|s| (250..500).contains(&s) && self.workers <= 2)
            && super::sample::within_budget(
                self.cpu_us,
                self.elapsed_us(),
                usize::from(self.workers),
                self.pair_millicores,
            )
    }
}

impl Advice {
    pub(in crate::run::ci) fn share(self) -> Option<usize> {
        match self.rate {
            Rate::Ordinary => None,
            Rate::Half => Some(usize::from(self.anchor.pair_millicores.unwrap_or(500))),
            Rate::Quarter => Some(250),
        }
    }

    pub(in crate::run::ci) fn ceiling(self) -> Option<usize> {
        if self.anchor.pair_millicores.is_some() && self.share().is_some() {
            Some(2)
        } else {
            self.ceiling.map(usize::from)
        }
    }

    pub(in crate::run::ci) fn compatible(
        self,
        current: impl FnOnce() -> crate::system::Budget,
    ) -> bool {
        match self.anchor.pair_millicores {
            Some(split) => current().pair_millicores() == Some(split),
            None => self.rate != Rate::Quarter || current().cpu_millicores >= 1000,
        }
    }

    fn retain(self, now: Reading, spare: bool, share: u64) -> Option<Self> {
        // Brief, simultaneous bursts may inflate cumulative quota time.
        // Never learn a new width from such a run. Require a real report,
        // strong savings at the same work count, and a bounded CPU cost.
        if self.hold > 0
            || self.share()? as u64 != share
            || now.reported? == 0
            || now.reported != self.anchor.reported
            || now.workers <= self.anchor.workers
            || self.ceiling.is_some_and(|cap| now.workers > cap)
            || (self.rate == Rate::Quarter && !spare)
            || !now.strong_gain(self.anchor)
        {
            return None;
        }
        Some(Self {
            ceiling: Some(now.workers),
            ..self
        })
    }

    pub(in crate::run::ci) fn valid(self) -> bool {
        self.anchor.valid()
            && self.hold <= HOLD
            && (self.anchor.pair_millicores.is_none()
                || (self.anchor.workers == 1
                    && self.ceiling.is_none()
                    && (self.rate == Rate::Ordinary || self.hold == 0)))
            && self.ceiling.is_none_or(|cap| {
                cap > self.anchor.workers
                    && cap <= 64
                    && self.hold == 0
                    && self.share().is_some()
                    && self.anchor.reported.is_some_and(|n| n > 0)
            })
            && match self.rate {
                Rate::Ordinary => self.hold > 0,
                Rate::Half => true,
                Rate::Quarter => {
                    self.hold == 0 && self.anchor.workers > 1 && self.anchor.could_be_spare()
                }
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
            pair_millicores: match pool.get("pair_millicores") {
                None => None,
                Some(n) => Some(n.as_u64()?.try_into().ok()?),
            },
        };
        if !reading.valid() || usize::from(reading.workers) > max {
            return None;
        }
        let previous = previous.filter(|a| a.anchor.pair_millicores == reading.pair_millicores);
        if let Some(pair) = reading.pair_millicores
            && reading.workers == 2
            && (previous?.share() != Some(usize::from(pair))
                || pool["learned_worker_millicores"] != pair)
        {
            return None;
        }
        let spare = pool["spare_cpu"].as_bool()?;
        if spare && !reading.could_be_spare() {
            return None;
        }
        let next = if pool["retain_only"] == true {
            previous?.retain(reading, spare, pool["learned_worker_millicores"].as_u64()?)?
        } else {
            Self::after(previous, reading, spare, max)
        };
        next.valid().then_some(next)
    }

    fn after(previous: Option<Self>, now: Reading, spare: bool, max: usize) -> Self {
        let start = Self {
            anchor: now,
            rate: Rate::Half,
            hold: 0,
            ceiling: None,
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
            || (now.pair_millicores.is_some() && !now.strong_gain(base))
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
                ceiling: None,
            };
        }
        // A second increase needs a clear benefit under the wider load.
        if old.rate == Rate::Half
            && spare
            && usize::from(now.workers) < max
            && now.strong_gain(base)
        {
            return Self {
                anchor: now,
                rate: Rate::Quarter,
                hold: 0,
                ceiling: None,
            };
        }
        Self {
            ceiling: None,
            ..old
        }
    }
}

#[cfg(test)]
mod tests;
