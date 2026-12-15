use super::*;

// Use the ordinary results as a second implementation. Hit the accumulator
// boundary (255 wide stripes), both sides of vector tails and stream blocks.
#[test]
fn no_lane_wrap_or_cross_frame_state_with_mixed_checks() {
    // All 255s or all zeros overflow a byte counter if even one extra
    // stripe is added. A partial tail exercises the count after widening.
    let count = [0, 1, 10, 32, 127, 254, 255].map(Op::Count);
    let common = [
        Op::And,
        Op::Or,
        Op::Min,
        Op::Max,
        Op::Sum,
        Op::Xor,
        Op::Sum,
        Op::try_from((16, 0x2023)).unwrap(),
        Op::try_from((18, 0x2023)).unwrap(),
        Op::try_from((19, 127)).unwrap(),
        Op::try_from((17, 127)).unwrap(),
    ];
    let mut all = common.to_vec();
    all.extend(count);
    let mut input = vec![255; 65539];
    for (ops, n) in [
        (&count[..], 40800),
        (&count[..2], 40801),
        (&count[..4], 40799),
        (&count[..6], 65537),
        (&all, 65536),
        (&all[..common.len() + 1], 40817),
        (&all[..common.len() + 2], 40803),
        (&all[4..], 65535),
        (&[Op::Count(255), Op::Sum], 40831),
        (&[Op::Count(0), Op::Count(0)], 40897),
    ] {
        let mut checks: Vec<_> = ops.iter().copied().map(Check::new).collect();
        let data = &mut input[1..=n];
        if ops.len() == 2 {
            data.fill(0);
        } else if ops.len() <= count.len() {
            data.fill(255);
        } else {
            for (j, b) in data.iter_mut().enumerate() {
                *b = (j % 91 + 32) as u8;
            }
            data[n - 17] = 128;
        }
        // State from a preceding, different buffer must be discarded.
        extend(&mut checks, &[0, 255, 32, 1, 1], 0);
        for c in &mut checks {
            c.reset();
        }
        let split = if n > 60000 { 137 } else { 0 };
        extend(&mut checks, &data[..split], 0);
        extend(&mut checks, &data[split..], split);
        for check in &checks {
            assert_eq!(check.value, check.op.run(data), "{:?} len {n}", check.op);
        }
    }
}

#[test]
fn bounds_only_exclude_a_predicate_if_no_possible_byte_matches() {
    for lo in 0..=255_u32 {
        for hi in lo..=255 {
            for code in [16, 17] {
                let Op::Search(search) = Op::try_from((code, lo * 256 + hi)).unwrap() else {
                    unreachable!()
                };
                for (a, b) in [(0, 0), (0, 127), (1, 254), (128, 255), (255, 255), (0, 255)] {
                    let none = if code == 16 {
                        hi < a || lo > b
                    } else {
                        lo <= a && b <= hi
                    };
                    assert_eq!(
                        search.excludes(a as u8, b as u8),
                        none,
                        "{lo} {hi} {code} {a} {b}"
                    );
                }
            }
        }
    }
}

#[test]
fn empty_counts_and_bitwise_bounds_are_local_to_a_chunk() {
    // All bytes are submasks of OR, and all contain the bits of AND.
    let queries = [Op::Or, Op::And, Op::Count(71), Op::Count(64)];
    for data in [[64, 69, 73, 72], [255, 0, 71, 0], [64; 4]] {
        let mut known = Domain::ALL;
        for check in queries {
            known.observe(check, check.run(&data), data.len());
        }
        for b in 0..=u8::MAX {
            let Op::Search(single) = Op::try_from((18, u32::from(b) * 257)).unwrap() else {
                unreachable!()
            };
            let excluded = known.excludes(single);
            if excluded {
                assert!(!data.contains(&b));
            }
            if b == 71 {
                assert_eq!(excluded, !data.contains(&b));
            }
            if data[0] == 64 && !(64..=77).contains(&b) {
                assert!(excluded);
            }
        }
    }
}
