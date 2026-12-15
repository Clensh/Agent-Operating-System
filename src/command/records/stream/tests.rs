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
