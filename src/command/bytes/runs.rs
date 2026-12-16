//! Fold long runs of equal patterns without saving input between calls.
//! Sampling can miss an opportunity. Every span we do fold has to pass an
//! exact comparison against its own repeated prefix, including the last copy.
use super::{batch, class::group, difference};

#[path = "tally.rs"]
mod tally;
pub(super) use tally::Table;

const MIN_RUN: usize = 2048;
const PREFIX: usize = 32;
const WIDTH: usize = 64;

struct Run<'a> {
    prefix: &'a [u8],
    unit: &'a [u8],
    copies: usize,
    tail: &'a [u8],
}

// Skip a short, possibly changing record header. Only a small constant
// amount of work is spent on a sample of nonrepeating input.
fn width(data: &[u8]) -> Option<usize> {
    let start = data.first_chunk::<{ WIDTH + 8 }>()?;
    let key = *start.first_chunk::<8>()?;
    let shift = start.windows(8).skip(1).position(|w| w == key)? + 1;
    // Reject a repeated word with no continued pattern cheaply.
    let at = MIN_RUN - 16;
    (data.get(at..at + 8)? == data.get(at + shift..at + shift + 8)?).then_some(shift)
}

// A period dividing 128 leaves a whole tile at the same phase. Compare
// each subsequent tile to that proved prefix, keeping it hot across loads.
#[inline(always)]
fn tile_copies(pattern: &[u8; 128], mut next: &[u8], stride: usize) -> usize {
    let mut matched = 128;
    while let Some((part, rest)) = next.split_first_chunk::<128>() {
        if super::differ(pattern, part) {
            break;
        }
        matched += 128;
        next = rest;
    }
    // Resolve only the first differing block or the final partial one.
    let end = super::scan(pattern, next).unwrap_or(next.len());
    (matched + end).checked_div(stride).unwrap_or_default()
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn wide(pattern: &[u8; 128], tail: &[u8], stride: usize) -> usize {
    tile_copies(pattern, tail, stride)
}

fn count(rest: &[u8], stride: usize) -> Option<usize> {
    let right = rest.get(stride..)?;
    if 128_usize.is_multiple_of(stride) {
        let (pattern, tail) = rest.split_first_chunk::<128>()?;
        if super::differ(pattern, right.first_chunk::<128>()?) {
            return None;
        }
        #[cfg(target_arch = "x86_64")]
        if super::cpu::packed(rest.len()) {
            // SAFETY: Host and OS support for AVX2 were checked above.
            return Some(unsafe { wide(pattern, tail, stride) });
        }
        return Some(tile_copies(pattern, tail, stride));
    }
    let left = rest.get(..right.len())?;
    // Induction over the exact overlapping comparison extends equality
    // all the way back to the first occurrence of the pattern.
    let matched = difference(left, right).unwrap_or(right.len());
    Some(1 + matched.checked_div(stride)?)
}

// A changing header may occupy only a few bytes of the sample. Find
// the last unequal byte before the probe so the gap stays small.
fn header(data: &[u8], stride: usize) -> Option<usize> {
    let (a, _) = data.first_chunk::<PREFIX>()?.as_chunks::<8>();
    let (b, _) = data
        .get(stride..)?
        .first_chunk::<PREFIX>()?
        .as_chunks::<8>();
    for (i, (x, y)) in a.iter().zip(b).enumerate().rev() {
        let diff = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if diff != 0 {
            return Some((i + 1) * 8 - diff.leading_zeros() as usize / 8);
        }
    }
    Some(0)
}

fn probe(data: &[u8], at: usize) -> Option<Run<'_>> {
    let sample = data.get(at..)?;
    let stride = width(sample.get(PREFIX..)?)?;
    let start = at + header(sample, stride)?;
    let (prefix, rest) = data.split_at_checked(start)?;
    let unit = rest.get(..stride)?;
    let copies = count(rest, stride)?;
    let length = copies * stride;
    if length < MIN_RUN {
        return None;
    }
    Some(Run {
        prefix,
        unit,
        copies,
        tail: rest.get(length..)?,
    })
}

fn find(data: &[u8]) -> Option<Run<'_>> {
    let mut at = 0;
    let mut step = 4096;
    while data.len().saturating_sub(at) >= MIN_RUN + PREFIX + WIDTH {
        if let Some(run) = probe(data, at) {
            return Some(run);
        }
        at = at.saturating_add(step);
        step = (step * 2).min(65536);
    }
    None
}

fn once(plain: &mut [batch::Check], sets: &mut [group::Check], data: &[u8], offset: usize) {
    batch::extend(plain, data, offset);
    group::extend(sets, data, offset);
}

pub(crate) fn extend(
    plain: &mut [batch::Check],
    sets: &mut [group::Check],
    mut data: &[u8],
    mut offset: usize,
) {
    // Numeric checks already share a vector scan. It takes a longer run
    // and more work per byte to justify building the table in that case.
    let (floor, scans) = if sets.is_empty() {
        (16_384, 3)
    } else {
        (MIN_RUN, 2)
    };
    if data.len() >= floor.max(8192)
        && plain.len() + sets.len() >= scans
        && plain.iter().filter(|c| c.full_scan()).count()
            + sets.iter().filter(|c| c.full_scan()).count()
            >= scans
    {
        while let Some(run) = find(data) {
            if run.unit.len() * run.copies < floor {
                break;
            }
            if !run.prefix.is_empty() {
                once(plain, sets, run.prefix, offset);
                offset += run.prefix.len();
            }
            let start = data.len() - run.prefix.len();
            data = tally::fold(plain, sets, run, offset);
            offset += start - data.len();
        }
    }
    if !data.is_empty() {
        once(plain, sets, data, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{class::Query, reduce::Op};
    use super::*;

    #[test]
    fn only_a_byte_for_byte_match_can_supply_a_repeated_span() {
        let mut bytes = vec![3; 65_551];
        for size in [1, 2, 3, 5, 16, 29, 47, 64] {
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = (i % size) as u8;
            }
            for at in [0, 1, 65, 192, 1024, 2047, 8191, 16_384, 65_550] {
                bytes[at] ^= 128;
                let mut rest = bytes.as_slice();
                let mut covered = 0;
                while let Some(found) = find(rest) {
                    let span = found.unit.len() * found.copies;
                    assert!(span >= MIN_RUN);
                    assert_eq!(found.prefix, &rest[..found.prefix.len()]);
                    let body = &rest[found.prefix.len()..][..span];
                    let width = found.unit.len();
                    assert_eq!(&body[..width], found.unit);
                    assert_eq!(&body[width..], &body[..span - width]);
                    assert_eq!(&rest[found.prefix.len() + span..], found.tail);
                    covered += span;
                    rest = found.tail;
                }
                assert!(covered > bytes.len() / 2);
                bytes[at] ^= 128;
            }
        }
    }

    #[test]
    fn ordered_counts_xor_and_positions_survive_gaps_and_separate_writes() {
        let mut data = b"prefix".to_vec();
        for n in [511, 512, 3333, 10_000] {
            data.extend([1, 0, 255, 13, 1, 1, 7].repeat(n));
            data.extend_from_slice(b"END");
        }
        let mut numeric = vec![
            Op::Sum,
            Op::Count(1),
            Op::Count(13),
            Op::Xor,
            Op::And,
            Op::Or,
            Op::Min,
            Op::Max,
        ];
        for code in 16..=19 {
            for arg in [0x0101, 0x0202, 0x4444, 0x00ff] {
                numeric.push(Op::try_from((code, arg)).unwrap());
            }
        }
        let mut mask = [0; 32];
        mask[0] = 2;
        mask[31] = 128;
        let queries = [4, 16, 17, 18, 19].map(|code| Query::try_from(code).unwrap());
        let ordinary = numeric.iter().map(|op| op.run(&data)).collect::<Vec<_>>();
        let classified = queries.map(|q| q.run(&mask, &data));
        for width in [4096, 8_777, 32_768, 65_535, data.len()] {
            let mut plain = numeric
                .iter()
                .copied()
                .map(batch::Check::new)
                .collect::<Vec<_>>();
            let mut sets = queries.map(|q| group::Check::new(q, mask));
            for (i, chunk) in data.chunks(width).enumerate() {
                extend(&mut plain, &mut sets, chunk, i * width);
            }
            assert_eq!(
                plain.iter().map(|c| c.value).collect::<Vec<_>>(),
                ordinary,
                "{width}"
            );
            assert_eq!(sets.map(|c| c.value), classified, "{width}");
        }
    }
}
