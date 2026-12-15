//! An exact subtree can be consumed in one byte comparison. Otherwise
//! punctuation and primitive tokens follow the validated reference. Object
//! members are the only tokens that can move relative to one another.
use super::super::bytes;
use super::{Cursor, Item, Plan};
use std::time::Instant;

const PREFIX_MIN: usize = 4096;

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
    prefix: Option<Prefix>,
    root: usize,
    used: Vec<u64>,
    deadline: Instant,
    visits: usize,
}

impl Pass {
    #[inline]
    fn exact(&mut self, pos: usize, original: &[u8], check: &Cursor<'_>) -> bool {
        let bytes = &check.doc[check.pos..];
        if original.len() < PREFIX_MIN {
            return bytes.starts_with(original);
        }
        if let Some(prior) = &self.prefix
            && let Some(offset) = pos.checked_sub(prior.expected)
            && offset <= prior.len
            && prior.actual + offset == check.pos
        {
            return original.len() <= prior.len - offset;
        }
        let candidate = &bytes[..bytes.len().min(original.len())];
        if let Some(len) = bytes::difference(original, candidate) {
            self.prefix = Some(Prefix {
                expected: pos,
                actual: check.pos,
                len,
            });
            false
        } else {
            true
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
        if actual.len() < PREFIX_MIN && &self.text[item.begin as usize..item.end as usize] == actual
        {
            return Ok(());
        }
        let mut check = Cursor {
            doc: actual,
            pos: 0,
        };
        let mut pass = Pass {
            prefix: None,
            // The whole subtree occupies a contiguous range in preorder.
            // Charge just one bit per value in this particular comparison.
            root,
            used: vec![0; (item.next as usize - root).div_ceil(64)],
            deadline,
            visits: 0,
        };
        if !self.matches(root, &mut check, &mut pass) {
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
        for &m in &entries[at..] {
            if m.tag > tag {
                return None;
            }
            if m.tag == tag && self.name(m) == key {
                return Some(m.value as usize);
            }
        }
        None
    }

    fn matches(&self, id: usize, check: &mut Cursor, pass: &mut Pass) -> bool {
        pass.visits += 1;
        if pass.visits.is_multiple_of(2048) && Instant::now() >= pass.deadline {
            return false;
        }
        check.skip();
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
                for n in 0..item.size {
                    if n != 0 && !check.at(b',') {
                        return false;
                    }
                    check.skip();
                    let before = check.pos;
                    let Some(name) = check.string::<true>() else {
                        return false;
                    };
                    let Some(slot) = self.key(item, &name) else {
                        check.pos = before;
                        return false;
                    };
                    // Release an escaped name before descending into its value.
                    drop(name);
                    // Consume exactly size different keys from this object.
                    // This rejects both omissions and duplicate aliases.
                    let at = slot - pass.root;
                    let seen = &mut pass.used[at / 64];
                    let bit = 1u64 << (at % 64);
                    if *seen & bit != 0 {
                        check.pos = before;
                        return false;
                    }
                    *seen |= bit;
                    if !check.at(b':') || !self.matches(slot, check, pass) {
                        return false;
                    }
                }
                check.at(b'}')
            }
            b'[' => {
                if !check.at(b'[') {
                    return false;
                }
                let mut next = id + 1;
                while next < item.next as usize {
                    if next > id + 1 && !check.at(b',') {
                        return false;
                    }
                    if !self.matches(next, check, pass) {
                        return false;
                    }
                    next = self.items[next].next as usize
                }
                check.at(b']')
            }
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
