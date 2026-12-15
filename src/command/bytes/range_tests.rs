use super::Op;

#[test]
fn searches_preserve_direction_boundaries_and_relative_offsets() {
    for pair in [(15, 0), (20, 0), (16, 0x10000), (17, 0x0100), (19, 0xfffe)] {
        assert!(Op::try_from(pair).is_err());
    }
    let mut data = vec![90; 8197];
    for pos in [17, 34, 128, 132, 514, 5141, 8195] {
        data[pos] = if pos % 2 == 0 { 0 } else { 255 };
    }
    for (lo, hi) in [
        (0, 0),
        (255, 255),
        (91, 254),
        (1, 255),
        (0, 254),
        (90, 90),
        (0, 255),
    ] {
        for code in 16..=19 {
            let op = Op::try_from((code, u32::from_be_bytes([0, 0, lo, hi]))).unwrap();
            let matches = |b: &u8| (lo..=hi).contains(b) ^ (code & 1 != 0);
            for start in [0, 1, 17, 18, 123, 463, 4097] {
                for n in (0..=68).chain([127, 128, 255, 256, 511, 512, 2047, data.len() - start]) {
                    let bytes = &data[start..start + n];
                    let expected = if code < 18 {
                        bytes.iter().position(matches)
                    } else {
                        bytes.iter().rposition(matches)
                    };
                    assert_eq!(
                        op.run(bytes),
                        expected.map_or(0, |i| i as u64 + 1),
                        "{code} {lo}..{hi} at +{start} length {n}"
                    );
                }
            }
        }
    }
}
