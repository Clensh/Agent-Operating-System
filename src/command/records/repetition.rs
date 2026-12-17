//! Test data may replay an entire sequence many times. A bounded search
//! suggests a cycle. Only exact equality at a whole-row boundary proves it.
use crate::command::bytes::difference;
use std::time::Instant;

pub(super) fn period(data: &[u8], delimiter: u8, until: Instant) -> Option<usize> {
    let n = (data.len() / 4).min(256 << 10);
    let prefix = data.get(..48)?;
    let interval = 1 + memchr::memmem::find(&data[1..n], prefix)?;
    if data[interval - 1] != delimiter {
        return None;
    }
    let rest = &data[interval..];
    for (a, b) in data[..rest.len()].chunks(1 << 20).zip(rest.chunks(1 << 20)) {
        if Instant::now() >= until || difference(a, b).is_some() {
            return None;
        }
    }
    Some(interval)
}

#[cfg(test)]
mod tests {
    use crate::command::records::{Index, Separator};
    use std::time::{Duration, Instant};

    #[test]
    fn interleaved_rows_share_space_without_rounding_up_the_final_cycle() {
        let until = Instant::now() + Duration::from_secs(8);
        for (sep, d) in [(Separator::Lf, b'\n'), (Separator::Nul, 0)] {
            let period: Vec<_> = (0..83)
                .map(|i| {
                    let mut row = format!("group-{i}/value-{}", i % 7).into_bytes();
                    row.push(d);
                    row
                })
                .collect();
            let copies = 100;
            let mut rows: Vec<_> = period
                .iter()
                .cycle()
                .take(period.len() * copies + 51)
                .cloned()
                .collect();
            let index = Index::build(rows.concat(), sep, until).unwrap();
            assert!(index.buckets.len() <= 16 * period.len());
            assert_eq!(index.counts[50], 101);
            assert_eq!(index.counts[51], 100);
            rows.reverse();
            assert_eq!(index.check_bytes(&rows.concat(), until).unwrap(), None);
            rows.sort_unstable();
            let i = rows.iter().rposition(|r| r == &period[50]).unwrap();
            let mut other = rows.clone();
            other[i] = period[51].clone();
            let offset = other.iter().rposition(|r| r == &period[51]).unwrap();
            assert_eq!(
                index.check_bytes(&other.concat(), until).unwrap(),
                Some(other[..offset].concat().len())
            );
            let mut altered = index.text.clone();
            let last = altered.len() - 2;
            altered[last] ^= 1;
            let changed = Index::build(altered.clone(), sep, until).unwrap();
            assert_ne!(changed.unique.len(), index.unique.len());
            assert_eq!(changed.check_bytes(&altered, until).unwrap(), None);
            assert!(changed.check_bytes(&index.text, until).unwrap().is_some());
        }
    }
}
