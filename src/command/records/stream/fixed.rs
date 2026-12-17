//! Uniform-width references allow adjacent, independent reads without
//! scanning for each boundary. A real match proves the exact row bytes
//! and the position of its separator, including a possible earlier one.
use super::{Advance, Cursor};
use crate::command::records::Slot;

impl<N: Copy + PartialEq + From<u8> + std::ops::SubAssign> Cursor<'_, N>
where
    Self: Advance,
{
    pub(super) fn uniform(&mut self, data: &[u8]) -> Option<usize> {
        let width = self.index.width;
        let delimiter = self.index.separator.byte();
        let mut rows = data.chunks_exact(width);
        let consumed = data.len() - rows.remainder().len();
        for row in &mut rows {
            let (&last, piece) = row.split_last()?;
            if last != delimiter {
                return None;
            }
            let Slot::Match(slot) = self.index.find(piece) else {
                return None;
            };
            if !self.charge(slot, piece.len()) {
                return None;
            }
        }
        Some(consumed)
    }
}

#[cfg(test)]
mod tests {
    use crate::command::records::{Index, Separator};
    use std::time::{Duration, Instant};
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn uniform_width_is_proven_for_the_whole_reference_and_each_delimiter() {
        let until = Instant::now() + Duration::from_secs(8);
        for (sep, d) in [(Separator::Lf, b'\n'), (Separator::Nul, 0)] {
            let row = |i: usize| {
                let mut bytes = format!("{:08x}", i % 257).into_bytes();
                bytes.push(d);
                bytes
            };
            let mut rows: Vec<_> = (0..257 * 18).map(row).collect();
            let gold = rows.concat();
            let index = Index::build(gold.clone(), sep, until).unwrap();
            assert_eq!(index.width, 9);
            rows.reverse();
            let actual = rows.concat();
            for off in [0, 1, 7, 8, 9, 10, 31, 32, 33, 2078, actual.len() - 1] {
                let (p, q) = actual.split_at(off);
                let result = index.check(p.chain(q)).await.unwrap();
                assert_eq!(result.first_difference, None);
            }
            // One too-short and one too-long record preserve both the
            // length and the delimiter count. Neither may be accepted.
            for at in [0, 17, 1342, rows.len() - 2] {
                let start = at * 9;
                for change in [0, 3, 7, 9, 11, 16] {
                    let mut bad = actual.clone();
                    bad.swap(start + 8, start + change);
                    assert_eq!(index.check_bytes(&bad, until).unwrap(), Some(start));
                    let (p, q) = bad.split_at(start + 4);
                    let result = index.check(p.chain(q)).await.unwrap();
                    assert_eq!(result.first_difference, Some(start as u64 + 1));
                    assert_eq!(result.records.unwrap().matched, at);
                }
            }
            let mut uneven = gold;
            let n = uneven.len();
            uneven.swap(n - 10, n - 11);
            let mixed = Index::build(uneven, sep, until).unwrap();
            assert_eq!(mixed.width, 0);
        }
    }
}
