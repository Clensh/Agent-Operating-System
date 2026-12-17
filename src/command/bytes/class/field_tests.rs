use super::super::band::all;
use super::super::{Mask, Query, contains};
use super::Field;

fn table(mask: u8, value: u8) -> Mask {
    let mut bits = [0; 32];
    for b in 0..=u8::MAX {
        if b & mask == value {
            bits[usize::from(b >> 3)] |= 1 << (b & 7);
        }
    }
    bits
}

#[test]
fn all_fixed_and_free_bit_combinations_have_the_same_truth_table() {
    // Every bit can be fixed to zero, fixed to one or ignored.
    for mask in 0..=u8::MAX {
        for value in (0..=mask).filter(|v| v & !mask == 0) {
            let yes = table(mask, value);
            for bitmap in [yes, yes.map(|b| !b)] {
                let field = Field::recognize(&bitmap).unwrap();
                for b in 0..=u8::MAX {
                    assert_eq!(field.matches(b) != field.inverted, contains(&bitmap, b));
                }
            }
        }
    }
}

#[test]
fn extremal_values_and_population_alone_cannot_certify_a_field() {
    let mut bitmap = table(0x55, 0x11);
    bitmap[2] ^= 0b0001_1000; // exchange values 0x13 and 0x14
    for bits in [bitmap, bitmap.map(|b| !b)] {
        assert!(Field::recognize(&bits).is_none());
        assert!(all([&table(3, 0), &bits]).is_none());
    }
}

#[test]
fn mixed_fields_handle_misalignment_tails_and_full_byte_accumulators() {
    let masks = [
        table(3, 0),
        table(0x8c, 4),
        table(0x94, 0x10).map(|b| !b),
        [255; 32],
    ];
    let input: Vec<_> = (0..34_000u32)
        .map(|i| (i.wrapping_mul(733) >> 3) as u8)
        .collect();
    for size in [
        4096, 4097, 8191, 8192, 8193, 16_319, 16_320, 16_321, 16_383, 16_384, 16_385, 32_639,
        32_640, 32_641, 33_317,
    ] {
        let data = &input[3..][..size];
        let expected = masks.map(|mask| Query::Count.scalar(&mask, data));
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        if super::super::vector::use_for(data.len()) {
            // SAFETY: See the CPU and OS feature check above.
            let got = unsafe { super::super::vector::counts(masks.each_ref(), data) };
            assert_eq!(got, expected);
        }
        assert_eq!(Query::Count.run(&masks[2], data), expected[2]);
    }
}

#[test]
fn late_matches_and_absence_survive_an_early_probe_from_either_end() {
    // The mask has two separated fixed bits so a single byte range
    // cannot describe it. Also exercise the complementary encoding.
    let set = table(0x84, 0x04);
    let mut storage = [0u8; 16655];
    for len in [16383, 16384, 16385, 16511] {
        let data = &mut storage[1..][..len];
        for reverse in [false, true] {
            for i in [
                0,
                3,
                5,
                65,
                127,
                128,
                129,
                4095,
                4096,
                4097,
                len - 2,
                len - 1,
                len,
            ] {
                data.fill(0x80);
                let mut expected = 0;
                if i < len {
                    let at = if reverse { len - i - 1 } else { i };
                    data[at] = 4;
                    expected = at as u64 + 1;
                }
                for (outside, mask) in [(false, set), (true, set.map(|b| !b))] {
                    let query = Query::Find { outside, reverse };
                    assert_eq!(query.run(&mask, data), expected);
                }
            }
        }
    }
}
