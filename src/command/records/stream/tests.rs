use super::*;
use crate::command::records::Separator;
use std::{
    io::Write,
    time::{Duration, Instant},
};

#[tokio::test]
async fn every_four_record_export_agrees_with_sort_including_duplicates_and_empty_rows() {
    let words: [&[u8]; 4] = [b"\0", b"a\0", b"aa\0", b"\xff\0"];
    let expected = [words[1], words[0], words[2], words[1]];
    let mut file = tempfile::tempfile().unwrap();
    let data = expected.concat();
    file.write_all(&data).unwrap();
    let index = Index::load(
        &file,
        data.len() as u64,
        Separator::Nul,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    let mut sorted = expected;
    sorted.sort_unstable();
    for n in 0..256 {
        let mut rows: [&[u8]; 4] = std::array::from_fn(|i| words[(n >> (2 * i)) & 3]);
        let actual = rows.concat();
        rows.sort_unstable();
        let (left, right) = actual.split_at(n % actual.len());
        let check = index.check(left.chain(right)).await.unwrap();
        assert_eq!(
            check.first_difference.is_none(),
            rows == sorted,
            "{actual:?}"
        );
        assert_eq!(check.actual_bytes, actual.len() as u64);
    }
}

#[tokio::test]
async fn matched_runs_can_end_at_any_byte_and_never_consume_a_record_twice() {
    let mut file = tempfile::tempfile().unwrap();
    let data = b"a\nb\nc\nd\ne\nf\ng\nhh\ni\nj\nk\nl\n";
    file.write_all(data).unwrap();
    let index = Index::load(
        &file,
        data.len() as u64,
        Separator::Lf,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    for bytes in [
        data.as_slice(),
        b"g\nhh\ni\nj\nk\nl\na\nb\nc\nd\ne\nf\n",
        b"a\nb\nc\nd\ng\nhh\ni\nj\nk\nl\ne\nf\n",
    ] {
        for cut in 0..=bytes.len() {
            let (a, b) = bytes.split_at(cut);
            let good = index.check(a.chain(b)).await.unwrap();
            assert_eq!(good.first_difference, None);
        }
        let bad = index.check(bytes.chain(b"j\n".as_slice())).await.unwrap();
        assert_eq!(bad.first_difference, Some(1 + data.len() as u64));
    }
    let duplicated = b"g\nhh\ni\nj\na\nb\nc\nd\ne\nf\ng\nhh\ni\nj\nk\nl\n";
    let bad = index.check(duplicated.as_slice()).await.unwrap();
    assert_eq!(bad.first_difference, Some(22));
}

#[tokio::test]
async fn scattered_records_preserve_first_bad_offset_on_every_batch_boundary() {
    let mut file = tempfile::tempfile().unwrap();
    let data = (0..16411)
        .map(|i| format!("item-{i:05}\n"))
        .collect::<String>();
    file.write_all(data.as_bytes()).unwrap();
    let index = Index::load(
        &file,
        data.len() as u64,
        Separator::Lf,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    let reordered = (0..16411)
        .map(|i| format!("item-{:05}\n", (i * 169) % 16411))
        .collect::<String>();
    assert_eq!(
        index
            .check(reordered.as_bytes())
            .await
            .unwrap()
            .first_difference,
        None
    );
    let width = reordered.find('\n').unwrap() + 1;
    for n in 1..=40 {
        let mut changed = reordered.clone().into_bytes();
        changed.copy_within(0..width, n * width);
        let (a, b) = changed.split_at(1 + (n * 13) % 500);
        let bad = index.check(a.chain(b)).await.unwrap();
        assert_eq!(bad.first_difference, Some((n * width) as u64 + 1));
        assert_eq!(bad.actual_bytes, changed.len() as u64);
    }
}

#[test]
fn a_repeated_record_at_the_end_does_not_rescan_every_prefix() {
    let mut file = tempfile::tempfile().unwrap();
    let data = b"a\nb\nc\nd\ne\nf\ng\nh\n";
    file.write_all(data).unwrap();
    let index = Index::load(
        &file,
        data.len() as u64,
        Separator::Lf,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    let mut cursor = Cursor {
        index: &index,
        counts: vec![1_u8; 8],
        next: 0,
        matched: 0,
        bytes: 0,
    };
    assert!(cursor.take(b"h"));
    // The first seven rows are known matches. Skip them as one
    // contiguous run, then reject the already consumed final row.
    assert!(cursor.take(b"a"));
    assert_eq!(cursor.advance(&data[2..]), 12);
    assert!(!cursor.take(b"h"));
    assert_eq!(cursor.matched, 8);
}

#[tokio::test]
async fn repeated_values_use_a_small_index_and_charge_only_the_copies_left() {
    let a = b"\0".repeat(3072);
    let b = b"\xffx\0".repeat(29);
    let c = b"directory/lib/\0".repeat(2048);
    let d = b"end\0";
    let moved = 557 * b"directory/lib/\0".len();
    let mut data = [a.as_slice(), &b, &c, d].concat();
    for split_key in [false, true] {
        let mut file = tempfile::tempfile().unwrap();
        if split_key {
            data.extend_from_slice(&b);
        }
        file.write_all(&data).unwrap();
        let index = Index::load(
            &file,
            data.len() as u64,
            Separator::Nul,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(index.unique.len(), 4);
        assert!(index.buckets.len() <= 16, "table grew with duplicate count");

        let mut valid = [&c[..moved], &a, &b, &c[moved..], d].concat();
        if split_key {
            valid.extend_from_slice(&b);
        }
        // Already spent part of c, then reached it again in the reference.
        // Overdraw at the first extra c even when one comparison spans d.
        let excess = [&c[..moved], &data].concat();
        let first = (a.len() + b.len() + c.len()) as u64 + 1;
        for split in [0, 1, moved - 1, moved, moved + 1, first as usize - 2] {
            let (left, right) = valid.split_at(split);
            let good = index.check(left.chain(right)).await.unwrap();
            assert_eq!(good.first_difference, None);
            let (left, right) = excess.split_at(split);
            let bad = index.check(left.chain(right)).await.unwrap();
            assert_eq!(bad.first_difference, Some(first));
            assert_eq!(bad.actual_bytes, excess.len() as u64);
        }
    }
}

#[test]
fn overdraw_in_a_run_reports_the_first_unavailable_copy() {
    let gold = (0..257)
        .map(|id| format!("k-{id:03}\n"))
        .collect::<Vec<_>>();
    let data = gold.concat().repeat(53);
    let deadline = Instant::now() + Duration::from_secs(8);
    let index = Index::build(data.into_bytes(), Separator::Lf, deadline).unwrap();
    let groups = gold
        .into_iter()
        .rev()
        .map(|s| s.repeat(53))
        .collect::<Vec<_>>();
    let sorted = groups.concat();
    assert_eq!(
        index.check_bytes(sorted.as_bytes(), deadline).unwrap(),
        None
    );
    for id in [0, 14, 140, 255] {
        let at = (id + 1) * 53 * 6;
        let mut bad = sorted.as_bytes().to_vec();
        bad.copy_within(at - 6..at, at);
        let mut stream = index.counted().unwrap();
        assert_eq!(stream.repeat_prefix(&bad), None);
        assert_eq!(stream.bytes as usize, at);
        assert_eq!(stream.matched, at / 6);
        for cut in [
            0,
            1,
            7,
            30,
            31,
            32,
            at - 2,
            at,
            at + 1,
            at + 6,
            at + 7,
            at + 9,
        ] {
            let mut cursor = index.counted().unwrap();
            let mut partial = Vec::new();
            assert!(
                !cursor.consume(&bad[..cut], &mut partial)
                    || !cursor.consume(&bad[cut..], &mut partial)
            );
            assert_eq!(cursor.bytes as usize, at);
        }
    }
}

#[test]
fn a_short_burst_cannot_disable_the_random_record_path_for_an_entire_block() {
    let gold = (0..640)
        .map(|i| format!("v-{i:03}\n"))
        .collect::<String>()
        .repeat(16)
        .into_bytes();
    let end = Instant::now() + Duration::from_secs(8);
    let mut mixed = b"v-000\n".repeat(4);
    mixed.extend_from_slice(&gold[6..]);
    let index = Index::build(gold, Separator::Lf, end).unwrap();
    let mut cursor = index.counted().unwrap();
    let consumed = cursor.repeat_prefix(&mixed).unwrap();
    assert!((24..=6 * 16).contains(&consumed));
    assert_eq!(cursor.matched * 6, consumed);
    assert_eq!(
        index.check_bytes(&mixed, end).unwrap(),
        Some((13 * 640 + 3) * 6)
    );
}

#[tokio::test]
async fn split_records_preserve_exact_offsets_on_truncation_or_corruption() {
    let gold = b"one\ntw0\none\nabc\n".repeat(9_000);
    let mut altered = gold.clone();
    altered[..8].copy_from_slice(b"tw0\none\n");
    let end = Instant::now() + Duration::from_secs(8);
    let index = Index::build(gold, Separator::Lf, end).unwrap();
    // Swapping the suffixes of two rows across a cut is not a valid permutation.
    let split = b"one\nbc\nabc\none\n".repeat(2200);
    let partial = Index::build(split.clone(), Separator::Lf, end).unwrap();
    let mut swapped_tails = split;
    swapped_tails[..7].copy_from_slice(b"obc\nne\n");
    let (a, b) = swapped_tails.split_at(1);
    assert_eq!(
        partial.check(a.chain(b)).await.unwrap().first_difference,
        Some(1)
    );
    for at in [
        0,
        1,
        2,
        3,
        7,
        9,
        10,
        15,
        16,
        4095,
        65534,
        131071,
        131072,
        131073,
        altered.len() - 1,
    ] {
        let (a, b) = altered.split_at(at);
        let same = index.check(a.chain(b)).await.unwrap();
        assert_eq!(same.first_difference, None);
        let short = index.check(a).await.unwrap();
        assert_eq!(short.first_difference, Some(1 + (at / 4 * 4) as u64));
        assert_eq!(short.records.unwrap().matched, at / 4);
        let mut bad = altered.clone();
        bad[at] ^= 0x40;
        let (a, b) = bad.split_at(at);
        let result = index.check(a.chain(b)).await.unwrap();
        assert_eq!(result.actual_bytes as usize, bad.len());
        assert_eq!(result.first_difference, Some(1 + (at / 4 * 4) as u64));
        assert_eq!(result.records.unwrap().matched, at / 4);
    }
    let extra = index
        .check(altered.as_slice().chain(b"one\n".as_slice()))
        .await
        .unwrap();
    assert_eq!(extra.first_difference, Some(1 + altered.len() as u64));
}

#[tokio::test]
async fn reverse_traversal_stops_before_a_spent_or_incomplete_key() {
    let source = (0..410)
        .map(|i| format!("{}-row-{i}\n", "x".repeat(i % 82)))
        .collect::<Vec<_>>();
    let end = Instant::now() + Duration::from_secs(8);
    let gold = source.concat().into_bytes();
    let index = Index::build(gold, Separator::Lf, end).unwrap();
    let mut reversed = source.iter().rev().map(String::as_str).collect::<Vec<_>>();
    let good = reversed.concat().into_bytes();
    assert_eq!(index.check_bytes(&good, end).unwrap(), None);
    let at = reversed[..109].iter().map(|s| s.len()).sum::<usize>();
    reversed[109] = reversed[19];
    let bad = reversed.concat().into_bytes();
    for cut in [1, 11, 101, at - 1, at, at + 1, good.len() - 1] {
        let (a, b) = good.split_at(cut);
        assert!(
            index
                .check(a.chain(b))
                .await
                .unwrap()
                .first_difference
                .is_none()
        );
        let (a, b) = bad.split_at(cut.min(bad.len()));
        let result = index.check(a.chain(b)).await.unwrap();
        assert_eq!(result.first_difference, Some(at as u64 + 1));
        assert_eq!(result.records.unwrap().matched, 109);
    }
}
