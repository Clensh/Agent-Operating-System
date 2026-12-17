use super::equivalent;
use crate::command::records::{Index, Separator};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

fn row_start(bytes: &[u8], d: u8, at: usize) -> usize {
    bytes[..at]
        .iter()
        .rposition(|b| *b == d)
        .map_or(0, |p| p + 1)
}

fn expected(gold: &[u8], actual: &[u8], delimiter: u8) -> Option<usize> {
    let by = |s: &u8| *s == delimiter;
    let mut left = BTreeMap::new();
    for row in gold.split_inclusive(by) {
        *left.entry(row).or_insert(0_u32) += 1;
    }
    let mut at = 0;
    for row in actual.split_inclusive(by) {
        match left.get_mut(row) {
            Some(remaining) if *remaining > 0 => *remaining -= 1,
            _ => return Some(at),
        }
        at += row.len();
    }
    (at != gold.len()).then_some(at)
}

#[test]
fn exact_record_changes_do_not_cancel_nonmatching_bytes() {
    let controls = [
        b"a\n".as_slice(),
        b"\n",
        b"a\n",
        b"alpha\n",
        b"ab\n",
        b"a\0\n",
        b"\xff\n",
    ];
    let end = Instant::now() + Duration::from_secs(8);
    for separator in [Separator::Lf, Separator::Nul] {
        let d = separator.byte();
        let rows: Vec<_> = (0..6300)
            .map(|i| {
                let mut row = controls[i % controls.len()].to_vec();
                for b in &mut row {
                    if d == 0 && matches!(*b, b'\n' | 0) {
                        *b ^= b'\n';
                    }
                }
                row
            })
            .collect();
        let data = rows.concat();
        assert!(data.len() >= 16 << 10);
        let plan = Index::build(data.clone(), separator, end).unwrap();
        assert!(!plan.grouped);
        for (a, b) in [(0, 6298), (0, 1), (3, 4610), (34, 126), (6298, 6299)] {
            let mut other = rows.clone();
            other.swap(a, b);
            let mut changed = other.concat();
            assert_ne!(data, changed);
            assert!(equivalent(&data, &changed, d));
            assert_eq!(plan.check_bytes(&changed, end).unwrap(), None);
            for i in [
                0,
                1,
                2,
                3,
                7,
                30,
                31,
                32,
                63,
                64,
                127,
                550,
                changed.len() / 2,
                changed.len() - 2,
                changed.len() - 1,
            ] {
                changed[i] ^= 31;
                // XOR 31 cannot produce any observed payload or separator.
                let want = Some(row_start(&changed, d, i));
                assert!(!equivalent(&data, &changed, d));
                assert_eq!(plan.check_bytes(&changed, end).unwrap(), want);
                changed[i] ^= 31;
            }
        }
    }
}

#[test]
fn equal_length_and_the_same_distinct_rows_do_not_prove_equal_counts() {
    let a = b"yes\nno!\n".repeat(2800);
    let mut b = a.clone();
    b[..4].copy_from_slice(b"no!\n");
    assert!(!equivalent(&a, &b, b'\n'));
    b[4..8].copy_from_slice(b"yes\n");
    assert!(equivalent(&a, &b, b'\n'));
    *b.last_mut().unwrap() = b'!';
    assert!(!equivalent(&a, &b, b'\n'));
}

#[test]
fn expired_budget_does_not_allow_a_permutation() {
    let data = b"a\nb\nc\n".repeat(4_000);
    let end = Instant::now() + Duration::from_secs(8);
    let plan = Index::build(data.clone(), Separator::Lf, end).unwrap();
    let mut changed = data;
    changed.swap(0, 2);
    let deadline = Instant::now();
    assert_eq!(
        plan.check_bytes(&changed, deadline).unwrap_err().kind(),
        std::io::ErrorKind::TimedOut
    );
}

#[test]
fn a_rotated_section_must_have_a_complete_record_on_both_sides_of_each_cut() {
    let data = (0..1500)
        .map(|id| format!("block-{:04}\n", id % 97))
        .collect::<String>()
        .into_bytes();
    let end = Instant::now() + Duration::from_secs(8);
    let plan = Index::build(data.clone(), Separator::Lf, end).unwrap();
    for (start, split, last) in [(0, 33, 1500), (0, 690, 1500), (6, 60, 1060)] {
        let mut other = data.clone();
        let part = &mut other[start * 11..last * 11];
        part.rotate_left((split - start) * 11);
        assert!(super::moved(&plan, &other, start * 11));
        for i in [
            0,
            start * 11,
            (last - split + start) * 11 - 1,
            other.len() - 1,
        ] {
            other[i] ^= 7;
            if i >= start * 11 {
                assert!(!super::moved(&plan, &other, start * 11));
            }
            assert_eq!(
                plan.check_bytes(&other, end).unwrap(),
                expected(&data, &other, b'\n')
            );
            other[i] ^= 7;
        }
    }
    let mut fractured = data.clone();
    fractured.rotate_left(21);
    assert!(!super::moved(&plan, &fractured, 0));
}
