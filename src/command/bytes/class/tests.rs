use super::Query;

// The oracle is a 256-entry boolean table, independent of bitmap lookup,
// vector masks, scan direction and the one-based convention at the ABI.
fn compare(bytes: &[u8], member: impl Fn(u8) -> bool) {
    let mut bits = [0_u8; 32];
    for b in 0..=u8::MAX {
        if member(b) {
            bits[usize::from(b) / 8] |= 1 << (b % 8);
        }
    }
    for code in [4, 16, 17, 18, 19] {
        let hits = bytes
            .iter()
            .enumerate()
            .filter(|&(_, &b)| member(b) == (code % 2 == 0));
        let want = match code {
            4 => hits.count(),
            16 | 17 => hits.map(|(i, _)| i + 1).next().unwrap_or(0),
            _ => hits.map(|(i, _)| i + 1).next_back().unwrap_or(0),
        };
        let query = Query::try_from(code).unwrap();
        assert_eq!(
            query.run(&bits, bytes),
            want as u64,
            "code {code}, len {}",
            bytes.len()
        );
    }
}

#[test]
fn every_bit_selects_exactly_one_value_in_both_directions() {
    let data: Vec<_> = (0..=255_u8).cycle().take(519).collect();
    for byte in 0..=u8::MAX {
        compare(&data, |b| b == byte);
        compare(&data, |b| b != byte);
    }
    for bad in [0, 3, 5, 15, 20, 256, u32::MAX] {
        assert!(Query::try_from(bad).is_err());
    }
}

#[test]
fn partial_lanes_and_counter_rollover_preserve_lengths_and_offsets() {
    let data: Vec<_> = (0..=255_u8).cycle().take(67_000).collect();
    for (i, len) in [
        0, 1, 7, 15, 16, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256, 257, 511, 994, 1025,
        4096, 8159, 8160, 8161, 16319, 16320, 16321, 65535, 65536, 65537,
    ]
    .into_iter()
    .enumerate()
    {
        let bytes = &data[i..i + len];
        compare(bytes, |b| b.is_ascii_alphanumeric() || b == b'_');
        compare(bytes, |b| b.wrapping_mul(47).count_ones() == 3);
        compare(bytes, |_| true);
        compare(bytes, |_| false);
    }
}

#[test]
fn overlapping_windows_count_shared_lanes_once_and_keep_search_order() {
    // Exercise every start offset modulo 32 and both sides of the
    // dispatch boundary. Nonmembers include values with the top bit set.
    let mut storage = [3_u8; 192];
    for length in 31..=129 {
        let start = length % 32;
        let view = &mut storage[start..start + length];
        view.fill(3);
        for at in [4, length / 2, length - 5] {
            view[at] = 192;
        }
        compare(view, |b| b == 192 || b == 0);
        compare(view, |b| b >= 128 || b == 9);
        compare(view, |b| b < 128 && b != 9);
        compare(view, |b| b > 192);
    }
}

#[test]
fn a_unique_late_hit_is_never_lost_or_found_in_padding() {
    let mut data = [42; 513];
    for at in 0..data.len() {
        data[at] = 255;
        compare(&data, |b| b == 255);
        compare(&data, |b| b != 255);
        data[at] = 42;
    }
}

#[test]
fn search_keeps_the_first_and_last_match_in_lane_order() {
    // At least two matches exercise horizontal reductions in both halves.
    let mut mask = [0; 32];
    mask[0] = 4;
    mask[31] = 128;
    let mut input = [11; 65];
    for start in 0..32 {
        for end in 32..65 {
            input[start] = 2;
            input[end] = 255;
            for (code, pos) in [(16, start), (18, end)] {
                let q = Query::try_from(code).unwrap();
                assert_eq!(q.run(&mask, &input), (pos + 1) as u64);
            }
            input[end] = 11;
        }
        input[start] = 11;
    }
}

#[test]
fn a_proof_of_absence_is_local_to_one_chunk_even_for_overlapping_sets() {
    use super::group::{Check, extend};
    let alphabet = |list: &[u8]| {
        let mut mask = [0; 32];
        for &b in list {
            mask[usize::from(b) / 8] |= 1 << (b % 8);
        }
        mask
    };
    let a = alphabet(b"01ab");
    let b = alphabet(b"12a\0");
    let mut group = Vec::new();
    for mask in [a, b, a.map(|x| !x), alphabet(b"01"), a, [0; 32], [255; 32]] {
        for code in [17, 18, 4, 16, 19] {
            group.push(Check::new(Query::try_from(code).unwrap(), mask));
        }
    }
    let mut bytes = Vec::new();
    for part in [
        vec![b'a'; 4097],
        vec![b'0'; 8192],
        vec![],
        vec![0; 65536],
        (0..=255).collect(),
        vec![b'1'; 3],
    ] {
        extend(&mut group, &part, bytes.len());
        bytes.extend(part);
        for check in &group {
            assert_eq!(check.value, check.query.scalar(&check.mask, &bytes));
        }
    }
}

#[test]
fn full_batches_count_each_member_once_and_keep_search_offsets() {
    use super::group::{Check, extend};
    let mut group = Vec::new();
    for i in 0..28_u8 {
        let mask = core::array::from_fn(|b| (b as u8).wrapping_mul(17 + 2 * i) ^ i);
        group.push(Check::new(Query::Count, mask));
    }
    for code in 16..=19 {
        let mut mask = [0; 32];
        mask[31] = 128;
        group.push(Check::new(Query::try_from(code).unwrap(), mask));
    }
    let mut bytes = Vec::new();
    for part in [
        vec![255; 65539],
        (0..=254).cycle().take(16385).collect(),
        vec![0; 32768],
        vec![255, 0, 255],
    ] {
        extend(&mut group, &part, bytes.len());
        bytes.extend(part);
        for c in &group {
            assert_eq!(c.value, c.query.scalar(&c.mask, &bytes));
        }
    }
}

// Counts can be interleaved with searches. A roll-over in one count
// must not affect its neighbour, even on an unaligned, partial block.
#[test]
fn independent_counts_stay_in_order_around_vector_boundaries() {
    use super::group::{Check, extend};
    let all: Vec<_> = (0..=255_u8).cycle().take(19_000).collect();
    let mut group = Vec::new();
    for (i, code) in [16, 4, 17, 4, 4, 19, 4, 18, 4, 4, 4, 4, 4]
        .iter()
        .enumerate()
    {
        let mask = core::array::from_fn(|b| {
            if b >= 16 {
                0
            } else {
                (b as u8).wrapping_mul(47 + 2 * i as u8)
            }
        });
        group.push(Check::new(Query::try_from(*code).unwrap(), mask));
    }
    for high in [0, 0x55, 0xff] {
        group[3].mask[16..].fill(high);
        for size in [4, 6, 8, 9, 10, 11, 12, 13] {
            let mut active = group[..size].to_vec();
            let input = &all[size + 1..];
            let mut offset = 0;
            for n in [256, 511, 512, 1024, 4095, 4097, 8161] {
                extend(&mut active, &input[offset..offset + n], offset);
                offset += n;
                for check in &active {
                    assert_eq!(
                        check.value,
                        check.query.scalar(&check.mask, &input[..offset])
                    );
                }
            }
        }
    }
}

#[test]
fn masks_covering_all_or_no_high_bytes_handle_binary_tails() {
    use super::group::{Check, extend};
    let mut group = Vec::new();
    for index in 0..32_u8 {
        let mut mask = [if index % 2 == 0 { 0 } else { 255 }; 32];
        for (i, b) in mask.iter_mut().take(16).enumerate() {
            *b = (i as u8).wrapping_mul(13 ^ index) ^ index;
        }
        group.push(Check::new(Query::Count, mask));
    }
    let input: Vec<u8> = (0..=255).rev().cycle().take(32929).collect();
    for n in [1, 2, 3, 4, 7, 24, 32] {
        let mut checks = group[..n].to_vec();
        for (i, part) in input.chunks(16391).enumerate() {
            extend(&mut checks, part, i * 16391);
        }
        for c in checks {
            assert_eq!(c.value, c.query.scalar(&c.mask, &input));
        }
    }
}

#[test]
fn shared_scans_recheck_the_last_byte_and_keep_each_chunks_positions() {
    use super::group::{Check, extend};
    let mut group = Vec::new();
    for i in 0..32_u8 {
        let kind = i % 7;
        let mut mask = [0; 32];
        mask[1] = 1 << kind;
        mask[16] = [1, 0x55, 0xff, 0, 3, 5, 0xaa][usize::from(kind)];
        mask[24] = 1 << kind;
        let op = [4, 4, 4, 16, 18, 17, 19][usize::from(kind)];
        group.push(Check::new(Query::try_from(op).unwrap(), mask));
    }
    let mut input = Vec::new();
    for (n, last) in [
        (511, 128),
        (512, 196),
        (1023, 10),
        (1024, 195),
        (1025, 128),
        (8161, 10),
        (8192, 128),
        (4097, 196),
        (4096, 195),
        (65539, 129),
    ] {
        let start = input.len();
        input.extend((8_u8..=10).cycle().take(n - 1));
        input.push(last);
        extend(&mut group, &input[start..], start);
        for c in &group {
            assert_eq!(c.value, c.query.scalar(&c.mask, &input));
        }
    }
}
