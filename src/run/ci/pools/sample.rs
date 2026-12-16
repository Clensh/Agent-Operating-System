//! Use the whole Linux cgroup as a second check. Waiting on a busy
//! subprocess (or work in a sibling step) must not look like idle time.
use crate::{command::Cost, system::CommandCpu};

pub(in crate::run::ci) struct Wait {
    pub charged_us: u64,
    pub spare: bool,
    pub retain_only: bool,
    pub timed_pair: bool,
}

// Require at most 30% per worker before doubling, projecting to 60%.
// A pair on a small quota can never expand again. Its only decision is
// retention, with up to 25% extra CPU cost (60% × 1.25 = 75% total).
// The elapsed-time and CPU comparisons must also pass independently.
pub(super) fn within_budget(cpu_us: u64, us: u128, workers: usize, pair: Option<u16>) -> bool {
    let cost = u128::from(cpu_us);
    match pair {
        Some(share) if workers == 2 => cost * 4000 <= us * 3 * 2 * u128::from(share),
        Some(share) => workers == 1 && cost * 10_000 <= us * 3 * 2 * u128::from(share),
        None => cost * 10 <= us * 3 * workers as u128,
    }
}

pub(super) fn spare_for_quarter(cpu_us: u64, available_us: u128) -> bool {
    u128::from(cpu_us) * 10 <= available_us
}

pub(in crate::run::ci) fn pool_wait(
    ms: u128,
    workers: usize,
    cost: Cost,
    pair: Option<u16>,
    result: &serde_json::Value,
    sample: impl FnOnce() -> Option<CommandCpu>,
) -> Option<Wait> {
    let command = cost.cpu_us?;
    if ms < 1000 || command == 0 || !cost.blocked {
        return None;
    }
    let CommandCpu {
        used: group,
        lost,
        stalled,
    } = sample()?;
    let elapsed = ms * 1000;
    let lost = u128::from(lost);
    let stalled = u128::from(stalled);
    if group == 0 || lost * 2 > elapsed || stalled > lost {
        return None;
    }
    let charged_us = group.max(command);
    if let Some(half) = pair {
        // With no timing evidence, charge the full lost interval before
        // evaluating the smaller quota, as for earlier records.
        let ordinary =
            stalled * 10 <= elapsed && within_budget(charged_us, elapsed - lost, workers, pair);
        if !ordinary {
            // Complete case clocks can confirm real work to overlap. A
            // wider pair has to prove itself against the single worker in
            // feedback. Stalls remain bounded independently of CPU usage.
            let acceptable = match workers {
                1 => lost * 4 <= elapsed && stalled * 5 <= elapsed,
                2 => stalled * 10 <= elapsed * 3,
                _ => false,
            };
            if !acceptable
                || !super::timing::Times::from_report(result)?
                    .supports_pair(elapsed, workers, charged_us, half)
            {
                return None;
            }
        }
        return Some(Wait {
            charged_us,
            retain_only: false,
            spare: false,
            timed_pair: !ordinary,
        });
    }
    if stalled * 5 > elapsed {
        return None;
    }
    // A synchronized burst can charge several CFS run queues at once.
    // Above 10%, permit only a proven width. Deduct at least the full
    // stall interval before charging the command and its siblings.
    let retain_only = lost * 10 > elapsed;
    let delay = stalled.max(lost.min(elapsed / 10));
    let available = elapsed - delay;
    within_budget(charged_us, available, workers, None).then_some(Wait {
        charged_us,
        retain_only,
        timed_pair: false,
        spare: spare_for_quarter(charged_us, available * workers as u128),
    })
}

#[cfg(test)]
mod tests;
