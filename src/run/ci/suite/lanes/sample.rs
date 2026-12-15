//! Decide how many independent groups may run after a CPU measurement.
#[derive(Default, Clone, Copy)]
pub(super) struct Sample {
    pub cpu: Option<u32>,
    pub full: bool,
    pub contended: bool,
    pub mixed_tail: bool,
    pub measured: usize,
}

impl Sample {
    // Scale from live usage relative to this quota. Aim for 60% to leave
    // room for simultaneous wakeups. Hold the width through small swings
    // and retire all extra slots at 70%, on stalls, or on missing readings.
    pub fn fractional_target(self, max: usize, now: usize) -> usize {
        let Some(cpu @ 0..=69) = self.cpu else {
            return 1;
        };
        if self.contended {
            return 1;
        }
        if !self.full {
            return now;
        }
        (now * 60 / (cpu as usize).max(1)).clamp(now, max)
    }

    pub fn target(self, base: usize, max: usize, now: usize) -> usize {
        // Retire extra slots by leaving them empty. Running tests always finish.
        let Some(cpu @ 0..=94) = self.cpu else {
            return base;
        };
        let spare = self.full && cpu <= 78;
        if self.contended {
            // Runnable stalls can look like spare CPU. Preserve at most one
            // overlapping wait per slot. In a measured mixture of CPU work
            // and waits, allow one final group to overlap the last batch.
            let extra = usize::from(spare && self.mixed_tail);
            return (now + extra).min(2 * base + extra).min(max);
        }
        if !spare {
            return now;
        }
        // Start from the width whose CPU cost we just measured. Predicted
        // waits can already occupy slots beyond the ordinary request.
        let now = now.max(self.measured);
        if cpu <= 20 {
            return (now * 2).min(max);
        }
        (now + (now / 2).max(1)).min(max).min((3 * base).max(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_live_pair_can_expand_only_on_a_full_uncontended_sample() {
        let mut sample = Sample {
            cpu: Some(44),
            full: true,
            measured: 2,
            ..Sample::default()
        };
        assert_eq!(sample.target(1, 4, 1), 3);
        sample.cpu = Some(12);
        assert_eq!(sample.target(1, 4, 1), 4);
        assert_eq!(sample.target(1, 2, 1), 2);
        sample.contended = true;
        assert_eq!(sample.target(1, 4, 1), 1);
        sample.contended = false;
        sample.full = false;
        assert_eq!(sample.target(1, 4, 1), 1);
        sample.full = true;
        sample.cpu = Some(91);
        assert_eq!(sample.target(1, 4, 1), 1);
    }

    #[test]
    fn subcore_expansion_needs_quiet_measured_waits() {
        let full = |cpu| Sample {
            cpu: Some(cpu),
            full: true,
            ..Sample::default()
        };
        for s in [
            Sample::default(),
            full(70),
            full(102),
            Sample {
                contended: true,
                ..full(0)
            },
        ] {
            assert_eq!(s.fractional_target(4, 3), 1);
        }
        let partial = Sample {
            full: false,
            ..full(0)
        };
        assert_eq!(partial.fractional_target(4, 2), 2);
        assert_eq!(full(0).fractional_target(4, 1), 4);
        assert_eq!(full(0).fractional_target(2, 1), 2);
        assert_eq!(full(30).fractional_target(4, 1), 2);
        assert_eq!(full(50).fractional_target(4, 1), 1);
    }

    #[test]
    fn only_a_full_pool_with_measured_slack_lends_slots() {
        let full = |percent| Sample {
            cpu: Some(percent),
            full: true,
            ..Sample::default()
        };
        let busy = Sample {
            contended: true,
            ..full(50)
        };
        let mixed = Sample {
            mixed_tail: true,
            ..busy
        };
        assert_eq!(full(20).target(1, 4, 2), 4);
        assert_eq!(full(21).target(1, 4, 2), 3);
        assert_eq!(full(40).target(1, 4, 3), 3);
        assert_eq!(full(25).target(2, 6, 2), 3);
        assert_eq!(full(25).target(2, 6, 5), 6);
        assert_eq!(full(85).target(2, 6, 4), 4);
        assert_eq!(busy.target(1, 4, 1), 1);
        assert_eq!(busy.target(1, 4, 4), 2);
        assert_eq!(mixed.target(1, 4, 2), 3);
        assert_eq!(mixed.target(1, 2, 2), 2);
        assert_eq!(mixed.target(4, 16, 8), 9);
        for sample in [full(10), mixed] {
            let partial = Sample {
                full: false,
                ..sample
            };
            assert_eq!(partial.target(2, 6, 2), 2);
            for cpu in [Some(95), Some(230), None] {
                assert_eq!(Sample { cpu, ..sample }.target(2, 6, 4), 2);
            }
        }
    }
}
