//! Carry at most one comparison point per opted-in pool. The runner must
//! have passed and shown a whole-group wait before any new advice is stored.
mod reading;
use reading::Reading;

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

    fn backoff(self) -> Self {
        Self {
            rate: if self.rate == Rate::Quarter {
                Rate::Half
            } else {
                Rate::Ordinary
            },
            hold: HOLD,
            ceiling: None,
            ..self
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
        let reading = Reading::from_result(result, max)?;
        // A different inventory or incomplete timing on just one side
        // prevents comparison even when the pass counts agree.
        if previous.is_some_and(|p| {
            p.anchor.inventory != reading.inventory
                || p.anchor.times.is_some() != reading.times.is_some()
        }) {
            return None;
        }
        let pool = &result["worker_pool"];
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
        // Two workers can queue on the same producer. A shorter batch
        // does not justify a large delay inside otherwise identical cases.
        if let Some(old) = previous
            && old.hold == 0
            && reading.workers > old.anchor.workers
            && reading
                .times
                .zip(old.anchor.times)
                .is_some_and(|(t, base)| t.regressed(base))
        {
            return Some(old.backoff());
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
            return old.backoff();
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
#[cfg(test)]
mod timing_tests;
