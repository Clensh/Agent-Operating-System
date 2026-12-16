//! Evaluate two to four arbitrary sets with one row load per input byte.
//! Before a vector feature probe pays off, pack one bitmap byte per lane.
use super::{Check, Possible};

pub(super) fn try_count(checks: &mut [Check], data: &[u8]) -> Option<Possible> {
    let mut masks = [&[0; 32]; 4];
    let mut used = 0;
    for check in checks.iter().filter(|c| c.full_scan()) {
        *masks.get_mut(used)? = &check.mask;
        used += 1;
    }
    if used < 2 {
        return None;
    }
    let counts = four(masks, data);
    let mut possible = Possible([255; 32]);
    for (check, count) in checks.iter_mut().filter(|c| c.full_scan()).zip(counts) {
        possible.record(check, count, data.len() as u64);
    }
    Some(possible)
}

fn four(masks: [&[u8; 32]; 4], data: &[u8]) -> [u64; 4] {
    let rows: [u32; 32] = core::array::from_fn(|i| {
        u32::from_le_bytes([masks[0][i], masks[1][i], masks[2][i], masks[3][i]])
    });
    let mut wide = [0_u64; 4];
    // Each byte can add at most one per lane. Widen after 255 bytes
    // even for an all-ones mask, so adjacent counters never interact.
    for block in data.chunks(255) {
        let mut sum = 0_u32;
        for &b in block {
            sum += (rows[usize::from(b >> 3)] >> (b & 7)) & 0x01010101;
        }
        for (total, part) in wide.iter_mut().zip(sum.to_le_bytes()) {
            *total += u64::from(part);
        }
    }
    wide
}

#[cfg(test)]
mod tests {
    use super::super::super::{Mask, Query};
    use super::*;

    #[test]
    fn counts_widen_before_adjacent_lanes_can_carry() {
        let masks: [Mask; 4] = [
            [255; 32],
            [0; 32],
            core::array::from_fn(|i| (i * 243 + 11) as u8),
            core::array::from_fn(|i| (i * 79 + 69) as u8),
        ];
        for width in [
            0, 1, 7, 8, 127, 254, 255, 256, 257, 510, 511, 512, 1024, 4095, 8193,
        ] {
            for byte in [None, Some(0), Some(17), Some(254), Some(255)] {
                let input: Vec<u8> = (0..width)
                    .map(|i| byte.unwrap_or((i * 97 + 11) as u8))
                    .collect();
                for n in 2..=4 {
                    let mut group = masks.map(|mask| Check::new(Query::Count, mask));
                    for c in &mut group {
                        c.value = 19;
                    }
                    let v = try_count(&mut group[..n], &input);
                    assert!(v.is_some());
                    for (i, c) in group.iter().enumerate() {
                        let expect = if i < n {
                            Query::Count.scalar(&masks[i], &input)
                        } else {
                            0
                        };
                        assert_eq!(c.value, expect + 19, "width {width}, lane {i}");
                    }
                }
            }
        }
        let mut group = [Check::new(Query::Count, [255; 32]); 5];
        for n in [0, 1, 5] {
            assert!(try_count(&mut group[..n], &[8; 255]).is_none());
        }
        assert!(group.iter().all(|c| c.value == 0));
    }
}
