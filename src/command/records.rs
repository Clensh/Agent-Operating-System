//! Match unordered, delimiter-terminated byte records. Only the reference
//! and its index are shared. Every command consumes its own copy of counts.
mod ends;
mod repetition;
mod stream;
use anyhow::{Result, ensure};
use memchr::memchr_iter;
use serde::Serialize;
use std::{
    fs::File,
    hash::{BuildHasher, Hasher},
    time::Instant,
};

const MAX_COUNT: usize = 1 << 20;
// Id 0 is vacant. The high 11 bits store a hash tag, saving a random
// read of the reference on most collisions without increasing the budget.
const ID_MASK: u32 = ((MAX_COUNT as u32) << 1) - 1;
const MAX_LENGTH: usize = 64 << 10;
// At MAX_COUNT the table uses 16 MiB of buckets, 4 MiB of
// offsets and 4 MiB of counts. The fixture bytes are separate.
pub(crate) const TABLE_MIB: u64 = 24;
// Each stream holds at most 4 MiB of counters plus its bounded buffers.
pub(crate) const STREAM_MIB: u64 = 5;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Separator {
    Lf,
    Nul,
}
impl Separator {
    fn byte(self) -> u8 {
        match self {
            Self::Lf => b'\n',
            Self::Nul => 0,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Summary {
    separator: Separator,
    expected: usize,
    matched: usize,
}

#[derive(Clone, Copy, Default)]
struct Entry {
    begin: u32,
    tagged_id: u32,
}
pub(crate) struct Index {
    text: Vec<u8>,
    separator: Separator,
    hash: foldhash::fast::RandomState,
    buckets: Vec<Entry>,
    unique: Vec<u32>,
    counts: Vec<u32>,
    total: usize,
    // A repeated key outside its first span requires individual lookups.
    grouped: bool,
    // Includes the separator. Zero when any reference record differs.
    width: usize,
}

// Static Linux executables cannot assume that libc dispatches memcmp
// to a vector implementation. Small paths fit in two overlapping loads.
#[inline]
fn same_key(left: &[u8], right: &[u8]) -> bool {
    debug_assert_eq!(left.len(), right.len());
    #[inline]
    fn edges<const N: usize>(a: &[u8], b: &[u8]) -> bool {
        a.first_chunk::<N>() == b.first_chunk::<N>() && a.last_chunk::<N>() == b.last_chunk::<N>()
    }
    if cfg!(any(test, target_env = "musl")) {
        match left.len() {
            4..8 => return edges::<4>(left, right),
            8..16 => return edges::<8>(left, right),
            16..32 => return edges::<16>(left, right),
            32.. => return super::bytes::difference(left, right).is_none(),
            _ => {}
        }
    }
    left == right
}

#[test]
fn short_keys_and_vector_tails_compare_every_byte() {
    for width in 0..=96 {
        let key = (0..width as u8).collect::<Vec<_>>();
        let mut candidate = key.clone();
        assert!(same_key(&key, &candidate));
        for offset in 0..width {
            candidate[offset] ^= 0x80;
            assert!(
                !same_key(&key, &candidate),
                "width {width}, offset {offset}"
            );
            candidate[offset] ^= 0x80;
        }
    }
}

fn reserved<T>(count: usize) -> Result<Vec<T>> {
    let mut list = Vec::new();
    list.try_reserve_exact(count)?;
    Ok(list)
}

// An adjacent copy of a complete record must repeat its delimiter too.
// Compare overlapping ranges to prove the whole run in one pass. Bound
// every comparison so a long sequence still reaches deadline checks.
fn groups(
    text: &[u8],
    delimiter: u8,
    compact: bool,
) -> impl Iterator<Item = (usize, usize, u32)> + '_ {
    let mut raw = ends::Ends::new(delimiter, text);
    let mut at = 0;
    std::iter::from_fn(move || {
        if !compact {
            let end = raw.next()?;
            return Some((std::mem::replace(&mut at, end + 1), end, 1));
        }
        let start = at;
        let data = &text[start..];
        let width = memchr::memchr(delimiter, data)? + 1;
        let mut count = 1;
        if data.get(2 * width - 1) == Some(&delimiter) {
            let n = (data.len() - width).min(1 << 20);
            let equal = super::bytes::difference(&data[..n], &data[width..][..n]).unwrap_or(n);
            count += equal / width;
        }
        at += count * width;
        Some((start, start + width - 1, count as u32))
    })
}

impl Index {
    pub(crate) fn load(
        file: &File,
        bytes: u64,
        separator: Separator,
        deadline: Instant,
    ) -> Result<Self> {
        let text = super::compare::reference(file, bytes, deadline)?;
        Self::build(text, separator, deadline)
    }

    pub(super) fn build(text: Vec<u8>, separator: Separator, deadline: Instant) -> Result<Self> {
        let delimiter = separator.byte();
        ensure!(
            text.last() == Some(&delimiter),
            "unterminated fixture record"
        );
        let total = memchr_iter(delimiter, &text).count();
        ensure!(
            total <= MAX_COUNT,
            "expected at most {MAX_COUNT} fixture records"
        );
        // A sample only selects a strategy. Always count the actual groups
        // before sizing the table, even when repeats fill the sample.
        let compact = total >= 4096
            && groups(&text, delimiter, true)
                .take(128)
                .any(|(_, _, n)| n > 1);
        let cycle = if !compact && total >= 4096 {
            repetition::period(&text, delimiter, deadline)
        } else {
            None
        };
        let span = cycle.unwrap_or(text.len());
        let copies = (text.len() / span) as u32;
        let extra = text.len() % span;
        let entries = if cycle.is_some() {
            memchr_iter(delimiter, &text[..span]).count()
        } else if compact {
            groups(&text, delimiter, true).count()
        } else {
            total
        };
        ensure!(Instant::now() < deadline, "record setup timed out");
        // A proven period leaves room for fewer collisions even in a
        // smaller table. Never exceed the normal full-reference budget.
        let slots = if cycle.is_some() { 8 } else { 2 };
        let capacity = (entries * slots).min(total * 2).next_power_of_two();
        let mut buckets = reserved(capacity)?;
        buckets.resize(
            capacity,
            Entry {
                begin: 0,
                tagged_id: 0,
            },
        );
        let width = text.len() / total;
        let mut uniform = true;
        let mut index = Self {
            width: 0,
            text,
            separator,
            hash: foldhash::fast::RandomState::default(),
            buckets,
            unique: reserved(entries)?,
            counts: reserved(entries)?,
            total,
            grouped: cycle.is_none(),
        };
        for (i, (begin, end, count)) in groups(&index.text[..span], delimiter, compact).enumerate()
        {
            // A partial final cycle ends on a record boundary. Cycle
            // compression never coalesces adjacent copies into a group.
            let count = count * copies + u32::from(begin < extra);
            if i % 4096 == 0 {
                ensure!(Instant::now() < deadline, "record setup timed out");
            }
            ensure!(
                end - begin <= MAX_LENGTH,
                "fixture record exceeds {MAX_LENGTH} bytes"
            );
            uniform &= end - begin + 1 == width;
            let piece = &index.text[begin..end];
            match index.find(piece) {
                Slot::Match(id) => {
                    index.counts[id] += count;
                    index.grouped = false;
                }
                Slot::Open(slot, tag) => {
                    index.unique.push(begin as u32);
                    index.counts.push(count);
                    index.buckets[slot] = Entry {
                        begin: begin as u32,
                        tagged_id: tag | index.unique.len() as u32,
                    };
                }
                Slot::Full => anyhow::bail!("fixture record index too crowded"),
            }
        }
        if uniform {
            index.width = width;
        }
        if index.total == index.unique.len() {
            // Every stream can start with one byte per item. Once built, a
            // distinct inventory needs no shared count table either.
            index.counts = Vec::new();
        }
        Ok(index)
    }
    pub(crate) fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "separator": self.separator, "records": self.total, "distinct": self.unique.len()
        })
    }

    pub(super) fn len(&self) -> u64 {
        self.text.len() as u64
    }

    #[inline]
    fn matches(&self, start: u32, piece: &[u8]) -> bool {
        // Callers supply delimiter-free pieces. An earlier separator in
        // this slice would itself be a mismatch.
        let start = start as usize;
        let end = start + piece.len();
        self.text.get(end) == Some(&self.separator.byte())
            && same_key(&self.text[start..end], piece)
    }
    #[inline]
    fn find(&self, piece: &[u8]) -> Slot {
        self.resolve(piece, self.lookup(piece))
    }
    #[inline]
    fn lookup(&self, piece: &[u8]) -> Probe {
        // One complete byte string, never a concatenation. Foldhash already
        // mixes the byte count in write. Avoid hashing the length twice.
        let mut state = self.hash.build_hasher();
        state.write(piece);
        let hash = state.finish();
        let tag = (hash >> 32) as u32 & !ID_MASK;
        let slot = hash as usize & (self.buckets.len() - 1);
        Probe {
            tagged_slot: slot as u32 | tag,
            entry: self.buckets[slot],
        }
    }

    #[inline]
    fn resolve(&self, piece: &[u8], probe: Probe) -> Slot {
        let mask = self.buckets.len() - 1;
        let mut slot = (probe.tagged_slot & ID_MASK) as usize;
        let mut entry = probe.entry;
        let tag = probe.tagged_slot & !ID_MASK;
        for step in 1..=64 {
            if entry.tagged_id == 0 {
                return Slot::Open(slot, tag);
            }
            if entry.tagged_id & !ID_MASK == tag && self.matches(entry.begin, piece) {
                return Slot::Match(((entry.tagged_id & ID_MASK) - 1) as usize);
            }
            slot = (slot + step) & mask;
            entry = self.buckets[slot];
        }
        Slot::Full
    }
}

#[derive(Clone, Copy, Default)]
struct Probe {
    // At most 2 * MAX_COUNT buckets. Hash tag and slot together
    // fit in a word even when the table is full size.
    tagged_slot: u32,
    entry: Entry,
}

enum Slot {
    Match(usize),
    Open(usize, u32),
    Full,
}
