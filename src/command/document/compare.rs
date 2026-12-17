//! An exact subtree can be consumed in one byte comparison. Otherwise
//! punctuation and primitive tokens follow the validated reference. Object
//! members are the only tokens that can move relative to one another.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod layout;
mod runs;
use super::super::bytes;
use super::{Cursor, Item, Plan};
use std::time::Instant;

use super::array::PREFIX_MIN;

// Remember a proven byte prefix and the unequal byte immediately after it.
// A nested value at the same relative offset is either wholly inside the
// equal part or contains that mismatch. Reordered keys can change the
// alignment, so compare both offsets before reusing this evidence.
struct Prefix {
    expected: usize,
    actual: usize,
    len: usize,
}

struct Pass {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    verified: usize,
    prefix: Option<Prefix>,
    root: usize,
    used: Vec<u64>,
    deadline: Instant,
    visits: usize,
}

impl Pass {
    #[inline]
    fn visit(&mut self) -> bool {
        self.visits += 1;
        !self.visits.is_multiple_of(2048) || Instant::now() < self.deadline
    }

    #[inline]
    fn exact(&mut self, pos: usize, original: &[u8], check: &Cursor<'_>) -> bool {
        if original.len() < PREFIX_MIN {
            return check.doc[check.pos..].starts_with(original);
        }
        self.common(pos, original, check) == original.len()
    }

    #[inline]
    fn common(&mut self, pos: usize, original: &[u8], check: &Cursor<'_>) -> usize {
        if let Some(prior) = &self.prefix
            && let Some(offset) = pos.checked_sub(prior.expected)
            && offset <= prior.len
            && prior.actual + offset == check.pos
        {
            return original.len().min(prior.len - offset);
        }
        let bytes = &check.doc[check.pos..];
        let candidate = &bytes[..bytes.len().min(original.len())];
        if let Some(len) = bytes::difference(original, candidate) {
            self.prefix = Some(Prefix {
                expected: pos,
                actual: check.pos,
                len,
            });
            len
        } else {
            original.len()
        }
    }
}

impl Plan {
    pub(super) fn compare(&self, actual: &[u8], deadline: Instant) -> Result<(), usize> {
        self.compare_at(0, actual, deadline)
    }

    pub(in crate::command) fn compare_at(
        &self,
        root: usize,
        actual: &[u8],
        deadline: Instant,
    ) -> Result<(), usize> {
        let item = self.items[root];
        let original = &self.text[item.begin as usize..item.end as usize];
        if actual.len() < PREFIX_MIN && original == actual {
            return Ok(());
        }
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        let verified = match layout::compare(original, actual, deadline) {
            layout::Layout::Equal => return Ok(()),
            layout::Layout::Prefix(len) => len,
            layout::Layout::Unknown => 0,
        };
        let mut check = Cursor {
            doc: actual,
            pos: 0,
        };
        let mut pass = Pass {
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            verified,
            prefix: None,
            // The whole subtree occupies a contiguous range in preorder.
            // Charge just one bit per value in this particular comparison.
            root,
            used: if self.wide {
                vec![0; (item.next as usize - root).div_ceil(64)]
            } else {
                Vec::new()
            },
            deadline,
            visits: 0,
        };
        // Formatting is only a prediction. Both paths still recognize
        // every legal layout and have the same failure positions.
        let matched = if actual.len() >= 64 && actual[..64].contains(&b'\n') {
            self.matches::<true>(root, &mut check, &mut pass)
        } else {
            self.matches::<false>(root, &mut check, &mut pass)
        };
        if !matched {
            return Err(check.pos);
        }
        check.skip();
        if check.pos != actual.len() {
            return Err(check.pos);
        }
        Ok(())
    }

    fn key(&self, item: Item, key: &[u8]) -> Option<usize> {
        let start = item.first as usize;
        let entries = &self.keys[start..start + item.size as usize];
        let tag = self.tag(key);
        let at = if entries.len() <= 12 {
            0
        } else {
            entries.partition_point(|m| m.tag < tag)
        };
        for (i, &m) in entries[at..].iter().enumerate() {
            if m.tag > tag {
                return None;
            }
            if m.tag == tag && m.name(&self.text, &self.names) == key {
                return Some(at + i);
            }
        }
        None
    }

    #[inline]
    fn array<const SPACED: bool>(
        &self,
        id: usize,
        item: Item,
        check: &mut Cursor,
        pass: &mut Pass,
    ) -> bool {
        if !check.at(b'[') {
            return false;
        }
        let mut next = id + 1;
        if item.indexed_array() {
            let Some(after) = self.array_runs::<SPACED>(id, item, check, pass) else {
                return false;
            };
            next = after;
        }
        let flat = item.flat(id);
        let learn = next.max(id + 2);
        let mut gap = None;
        while next < item.next as usize {
            // Learn the first comma and surrounding whitespace. Reuse
            // them only after checking the entire separator. Give up on
            // that prediction immediately when the layout changes.
            if let Some((word, len)) = gap
                && check.prefix(word, len)
            {
                check.pos += len;
            } else {
                gap = None;
                let start = check.pos;
                if next > id + 1 && !check.at(b',') {
                    return false;
                }
                check.leading::<SPACED>();
                if next == learn
                    && check.pos - start <= 8
                    && let Some(s) = check.doc[start..].first_chunk::<8>()
                {
                    gap = Some((u64::from_le_bytes(*s), check.pos - start));
                }
            }
            let value = self.items[next];
            let width = (value.end - value.begin) as usize;
            let original = &self.text[value.begin as usize..];
            let same = if width <= 8
                && let Some(a) = original.first_chunk::<8>()
            {
                check.prefix(u64::from_le_bytes(*a), width)
            } else {
                width <= super::SHORT && check.doc[check.pos..].starts_with(&original[..width])
            };
            if same {
                if !pass.visit() {
                    return false;
                }
                check.pos += width;
            } else {
                gap = None;
                if !self.matches::<SPACED>(next, check, pass) {
                    return false;
                }
            }
            next = if flat { next + 1 } else { value.next as usize };
        }
        check.at(b']')
    }

    fn matches<const SPACED: bool>(&self, id: usize, check: &mut Cursor, pass: &mut Pass) -> bool {
        if !pass.visit() {
            return false;
        }
        check.leading::<SPACED>();
        let item = self.items[id];
        let original = &self.text[item.begin as usize..item.end as usize];
        if pass.exact(item.begin as usize, original, check) {
            check.pos += original.len();
            return true;
        }
        match original[0] {
            b'{' => {
                if !check.at(b'{') {
                    return false;
                }
                let fields = self.fields(item);
                let mut local = 0u64;
                for n in 0..item.size {
                    if n != 0 && !check.at(b',') {
                        return false;
                    }
                    check.leading::<SPACED>();
                    let before = check.pos;
                    let (member, exact) = if let Some(value) = fields.direct::<SPACED>(self, check)
                    {
                        value
                    } else {
                        let Some(name) = check.string::<true>() else {
                            return false;
                        };
                        let Some(slot) = self.key(item, &name) else {
                            check.pos = before;
                            return false;
                        };
                        (slot, false)
                    };
                    // Consume exactly size different keys from this object.
                    // This rejects both omissions and duplicate aliases.
                    let slot = fields.keys[member].item();
                    let (seen, bit) = if item.size <= 64 {
                        (&mut local, 1u64 << member)
                    } else {
                        let at = slot - pass.root;
                        (&mut pass.used[at / 64], 1u64 << (at % 64))
                    };
                    if *seen & bit != 0 {
                        check.pos = before;
                        return false;
                    }
                    *seen |= bit;
                    if exact {
                        if !pass.visit() {
                            return false;
                        }
                    } else if !check.at(b':') || !self.matches::<SPACED>(slot, check, pass) {
                        return false;
                    }
                }
                check.at(b'}')
            }
            b'[' => self.array::<SPACED>(id, item, check, pass),
            b'"' => {
                let mut p = Cursor {
                    doc: original,
                    pos: 0,
                };
                let before = check.pos;
                if let Some(value) = check.string::<true>()
                    && p.string::<false>().is_some_and(|s| s == value)
                {
                    true
                } else {
                    check.pos = before;
                    false
                }
            }
            _ => false,
        }
    }
}
