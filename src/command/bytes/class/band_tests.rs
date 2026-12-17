use super::super::{Mask, Query, contains};
use super::Band;

fn check(table: &Mask) {
    let band = Band::recognize(table).unwrap();
    for b in 0..=u8::MAX {
        let within = (b & band.bits).wrapping_sub(band.start) < band.len;
        assert_eq!(within != band.inverted, contains(table, b));
    }
}

fn table(f: impl Fn(u8) -> bool) -> Mask {
    let mut mask = [0u8; 32];
    for b in (0..=u8::MAX).filter(|&b| f(b)) {
        mask[usize::from(b / 8)] |= 1 << (b % 8);
    }
    mask
}

#[test]
fn a_single_interval_can_cross_each_word_boundary_or_include_the_last_byte() {
    for lo in [0, 1, 7, 31, 63, 64, 65, 112, 127, 128, 191, 222, 254, 255] {
        for hi in lo..=255 {
            let yes = table(|b| (lo..=hi).contains(&b));
            if lo != 0 || hi != 255 {
                check(&yes);
                check(&yes.map(|x| !x));
            }
        }
    }
}

#[test]
fn folding_one_bit_requires_two_identical_disjoint_intervals() {
    for bit in (0..8).map(|k| 1u8 << k) {
        for start in (0..=253u8).filter(|&x| x & bit == 0) {
            let end = (start | (bit - 1)).min(start.saturating_add(21));
            let yes = table(|b| (start..=end).contains(&(b & !bit)));
            if end != (start | (bit - 1)) && (end | bit) != 255 {
                check(&yes);
                check(&yes.map(|x| !x));
            }
        }
    }
    let letters = table(|b| b.is_ascii_alphabetic());
    check(&letters);
    // Flipping any one byte breaks the paired ranges.
    for i in 0..256 {
        let mut bad = letters;
        bad[i / 8] ^= 1 << (i % 8);
        assert!(Band::recognize(&bad).is_none());
    }
    for (a, b, c, d) in [
        (1, 11, 17, 26),
        (1, 11, 18, 28),
        (14, 20, 30, 36),
        (96, 106, 224, 235),
    ] {
        let mixed = table(|x| (a..b).contains(&x) || (c..d).contains(&x));
        assert!(Band::recognize(&mixed).is_none());
    }
}

#[test]
fn vector_counts_match_unaligned_scalar_tails_for_folded_and_wrapping_sets() {
    let data: Vec<_> = (0..68000).map(|x| (x * 181 + 11) as u8).collect();
    for mask in [
        table(|b| b.is_ascii_alphabetic()),
        table(|b| b.is_ascii_digit()),
        table(|b| !(32..127).contains(&b)),
        table(|b| b <= 254),
        table(|b| !(4..250).contains(&b)),
        table(|b| b & 0x7f < 21),
    ] {
        for n in [16383, 16384, 16385, 24481, 32758, 65549] {
            let bytes = &data[5..5 + n];
            assert_eq!(
                Query::Count.run(&mask, bytes),
                Query::Count.scalar(&mask, bytes)
            );
        }
    }
}

#[test]
fn interval_search_rechecks_the_prefix_boundary_in_both_directions() {
    let mut storage = [0u8; 16644];
    let bytes = &mut storage[7..16632];
    for mask in [
        table(|x| x.is_ascii_alphabetic()),
        table(|b| !(32..=126).contains(&b)),
    ] {
        for reverse in [false, true] {
            for outside in [false, true] {
                let miss = (0..=255).find(|&b| contains(&mask, b) == outside).unwrap();
                let hit = (0..=255).find(|&b| contains(&mask, b) != outside).unwrap();
                bytes.fill(miss);
                let q = Query::Find { outside, reverse };
                assert_eq!(q.run(&mask, bytes), 0);
                for distance in [
                    0,
                    1,
                    511,
                    512,
                    513,
                    543,
                    575,
                    639,
                    640,
                    1023,
                    1024,
                    1025,
                    4095,
                    4096,
                    4097,
                    4128,
                    bytes.len() - 2,
                    bytes.len() - 1,
                ] {
                    let i = if reverse {
                        bytes.len() - 1 - distance
                    } else {
                        distance
                    };
                    bytes[i] = hit;
                    assert_eq!(q.run(&mask, bytes), (i + 1) as u64);
                    bytes[i] = miss;
                }
            }
        }
    }
}

#[test]
fn long_search_orders_multiple_matching_lanes_and_overlapping_tails() {
    // All four vectors can report hits in the same lane. Nearby hits
    // straddle the last overlapping load as well as a 4 KiB boundary.
    let mut storage = [0u8; 17000];
    for mask in [
        table(|b| b.is_ascii_digit()),
        table(|b| !b.is_ascii_alphabetic()),
        table(|b| b & 0x8c == 4),
    ] {
        for outside in [false, true] {
            let miss = (0..=255).find(|&b| contains(&mask, b) == outside).unwrap();
            let hit = (0..=255).find(|&b| contains(&mask, b) != outside).unwrap();
            for reverse in [false, true] {
                let query = Query::Find { outside, reverse };
                for offset in 0..128 {
                    let bytes = &mut storage[3..16387 + offset];
                    bytes.fill(miss);
                    for i in [
                        4147 + offset,
                        6163,
                        6179,
                        6195,
                        6211,
                        6227,
                        6243,
                        6259,
                        6272,
                        11818,
                    ] {
                        bytes[i] = hit;
                    }
                    assert_eq!(query.run(&mask, bytes), query.scalar(&mask, bytes));
                    for i in [4147 + offset, 11818] {
                        bytes[i] = miss;
                    }
                    assert_eq!(query.run(&mask, bytes), query.scalar(&mask, bytes));
                    bytes.fill(miss);
                    let at = if reverse {
                        offset
                    } else {
                        bytes.len() - offset - 1
                    };
                    bytes[at] = hit;
                    assert_eq!(query.run(&mask, bytes), (at + 1) as u64);
                }
            }
        }
    }
}
