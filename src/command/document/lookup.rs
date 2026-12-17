//! Use a byte window shared by the keys of this object. A hint can only
//! choose an exact comparison. Unfamiliar layouts take the ordinary path.
use super::{Cursor, DECODED, Item, Member, Plan, SHORT};
use anyhow::{Result, ensure};
use std::time::Instant;

const SMALL: usize = 255;
const SLOTS: usize = 4;
const MIX: [u32; 6] = [
    0x9e3779b1, 0x85ebca6b, 0xc2b2ae35, 0x1b873593, 0x27d4eb2f, 0x7feb352d,
];

#[inline]
fn slot(key: u32, salt: u32, n: usize) -> usize {
    let mix = key.wrapping_mul(salt) >> 16;
    2 + ((mix as usize * (n - 2)) >> 16)
}

fn encode(table: &mut [u8], keys: &[Member], doc: &[u8], names: &[u8]) {
    let min = keys
        .iter()
        .map(|m| m.name(doc, names).len())
        .min()
        .unwrap_or_default();
    // Start from the opening quote. Even a one-byte key can supply
    // four stable bytes without reading the first byte of its value.
    let skip = min.saturating_sub(1).min(255);
    let mut nums = [0; SMALL];
    for (out, key) in nums.iter_mut().zip(keys) {
        let Some(key) = doc
            .get(key.key as usize - 1 + skip..)
            .and_then(|b| b.first_chunk::<4>())
        else {
            continue;
        };
        *out = u32::from_le_bytes(*key);
    }
    let mut best = 0;
    let mut trial = [255; SMALL * SLOTS];
    for (choice, salt) in MIX.into_iter().enumerate() {
        if choice != 0 {
            trial[..table.len()].fill(255);
        }
        let mut distinct = 0;
        for (i, &word) in nums[..keys.len()].iter().enumerate() {
            let at = slot(word, salt, table.len());
            if trial[at] == 255 {
                distinct += 1;
                trial[at] = i as u8;
            }
        }
        if distinct > best {
            best = distinct;
            table.copy_from_slice(&trial[..table.len()]);
            table[0] = skip as u8;
            table[1] = choice as u8;
            if best == keys.len() {
                break;
            }
        }
    }
}

impl Plan {
    pub(super) fn index(&mut self, deadline: Instant) -> Result<()> {
        if self.keys.is_empty() {
            return Ok(());
        }
        // Four punctuation bytes belong to each field (two quotes,
        // a colon and either a comma or the opening brace). An escape
        // saves at least one byte. Its value has at least one more,
        // even if it is just the closing brace of a nested object.
        // Array indexes use four bytes per 64 children. The 63 or more
        // commas in each such block belong to none of these field counts.
        self.directory = self.names.len();
        self.stride = SLOTS.min((self.text.len() - self.directory) / self.keys.len());
        ensure!(self.stride >= 2, "invalid JSON key table");
        let size = self.keys.len() * self.stride;
        self.names.try_reserve_exact(size)?;
        self.names.resize(self.directory + size, 255);
        let (names, hints) = self.names.split_at_mut(self.directory);
        // Repeated rows often share their key set. A coincidence only
        // changes which field we try first. Direct always checks its bytes.
        const RECENT: usize = 32;
        let mut recent = [None; RECENT];
        for (i, item) in self.items.iter().enumerate() {
            if i.is_multiple_of(2048) {
                ensure!(Instant::now() < deadline, "JSON setup timed out");
            }
            if item.size <= 1 || self.text[item.begin as usize] != b'{' {
                continue;
            }
            let start = item.first as usize;
            let size = item.size as usize;
            self.wide |= size > 64;
            if size > SMALL {
                continue;
            }
            let end = start + size;
            let keys = &self.keys[start..end];
            let shape = (size, keys[0].tag, keys[size - 1].tag);
            let last = &mut recent[size % RECENT];
            if let Some((prior, position)) = *last
                && prior == shape
            {
                hints.copy_within(position..position + size * self.stride, start * self.stride);
            } else {
                encode(
                    &mut hints[start * self.stride..end * self.stride],
                    keys,
                    &self.text,
                    names,
                );
                *last = Some((shape, start * self.stride));
            }
        }
        Ok(())
    }

    pub(super) fn fields(&self, item: Item) -> Fields<'_> {
        let start = item.first as usize;
        let size = item.size as usize;
        Fields {
            keys: &self.keys[start..start + size],
            short: if (1..=SMALL).contains(&size) {
                &self.names[self.directory + start * self.stride
                    ..self.directory + (start + size) * self.stride]
            } else {
                &[]
            },
        }
    }
}

pub(super) struct Fields<'a> {
    pub keys: &'a [Member],
    short: &'a [u8],
}

// Compare short slices in two full windows. When the input is too
// short for a 32-byte load, compare the requested span directly.
#[inline]
fn same_member(current: &[u8], original: &[u8], span: usize) -> bool {
    if span <= 32
        && let Some(a) = current.first_chunk::<32>()
        && let Some(b) = original.first_chunk::<32>()
    {
        #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
        {
            use std::arch::x86_64::*;
            // SAFETY: Each input has 32 readable bytes and the target
            // guarantees SSE2. Both pairs of unaligned loads fit.
            let equal = unsafe {
                let x = a.as_ptr().cast::<__m128i>();
                let y = b.as_ptr().cast::<__m128i>();
                let lo = _mm_cmpeq_epi8(_mm_loadu_si128(x), _mm_loadu_si128(y));
                let hi = _mm_cmpeq_epi8(_mm_loadu_si128(x.add(1)), _mm_loadu_si128(y.add(1)));
                _mm_movemask_epi8(lo) as u32 | ((_mm_movemask_epi8(hi) as u32) << 16)
            };
            return equal.trailing_ones() as usize >= span;
        }
        #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
        {
            let lo = u128::from_le_bytes(*a.first_chunk::<16>().unwrap())
                ^ u128::from_le_bytes(*b.first_chunk::<16>().unwrap());
            let hi = u128::from_le_bytes(*a.last_chunk::<16>().unwrap())
                ^ u128::from_le_bytes(*b.last_chunk::<16>().unwrap());
            let offset = if lo != 0 {
                lo.trailing_zeros()
            } else {
                128 + hi.trailing_zeros()
            };
            return offset as usize >= span * 8;
        }
    }
    current.starts_with(&original[..span])
}

impl Fields<'_> {
    #[inline]
    pub fn direct<const SPACED: bool>(
        &self,
        plan: &Plan,
        check: &mut Cursor<'_>,
    ) -> Option<(usize, bool)> {
        let current = check.doc.get(check.pos..)?;
        let at = if self.keys.len() == 1 {
            0
        } else {
            let skip = *self.short.first()? as usize;
            let word = u32::from_le_bytes(*current.get(skip..)?.first_chunk::<4>()?);
            let bucket = slot(word, MIX[self.short[1] as usize], self.short.len());
            self.short[bucket] as usize
        };
        let m = self.keys.get(at)?;
        let start = m.key as usize - 1;
        let span = m.span();
        if (!SPACED || m.stop & DECODED != 0)
            && span != 0
            && same_member(current, &plan.text[start..], span)
        {
            check.pos += span;
            return Some((at, true));
        }
        if m.stop & DECODED != 0 {
            return None;
        }
        let width = m.stop as usize + 1 - start;
        if !same_member(current, &plan.text[start..], width) {
            return None;
        }
        let bytes = &current[width..];
        check.pos += width;
        let field = &plan.items[m.item()];
        let size = (field.end - field.begin) as usize;
        if size <= SHORT
            && bytes
                .strip_prefix(b": ")
                .is_some_and(|s| same_member(s, &plan.text[field.begin as usize..], size))
        {
            check.pos += 2 + size;
            return Some((at, true));
        }
        Some((at, false))
    }
}
