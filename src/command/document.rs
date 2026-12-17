//! Match test output against one bounded, validated JSON reference.
//! The array order and exact number tokens belong to the contract. A key
//! lookup always compares decoded bytes, even after a matching hash.
mod array;
mod compare;
mod lookup;
mod output;
mod scan;
#[cfg(test)]
mod tests;
use super::assertions::{MAX_MIB, MIB};
use anyhow::{Context, Result, bail, ensure};
use scan::Cursor;
use serde_json::{Value, json};
use std::{hash::BuildHasher, time::Instant};

const MAX_VALUES: usize = 1 << 20;
const MAX_OPEN_KEYS: usize = 1 << 16;
const MAX_DEPTH: usize = 64;

// The high bit of a key's end selects a length-prefixed decoded spelling. Both pools
// are bounded by the maximum encoded document length.
const DECODED: u32 = 1 << 31;
const _: () = assert!(MAX_MIB * (MIB as u64) < DECODED as u64);

// Items form a flat preorder traversal. next jumps over the full subtree,
// so an array never needs child pointers. Every object owns a sorted range
// in keys. Names and sparse indexes share one bounded byte pool.
#[derive(Default, Copy, Clone)]
struct Item {
    begin: u32,
    end: u32,
    next: u32,
    // Start of this object's keys or this array's block index.
    first: u32,
    size: u32,
}

#[derive(Copy, Clone)]
struct Member {
    tag: u32,
    key: u32,
    stop: u32,
    value: u32,
}

/// Avoid repeatedly comparing long, nearly identical nested values.
const SHORT: usize = 512;
const _: () =
    assert!(MAX_VALUES.is_power_of_two() && MAX_VALUES <= (u32::MAX as usize) / (SHORT + 1));
impl Member {
    // All item offsets fit in the low bits. Keeping the span of a
    // short member here avoids another dependent read per match.
    fn item(self) -> usize {
        self.value as usize & (MAX_VALUES - 1)
    }

    fn span(self) -> usize {
        self.value as usize / MAX_VALUES
    }

    fn finish(&mut self, pos: usize) {
        let span = pos + 1 - self.key as usize;
        if span <= SHORT {
            self.value |= (span * MAX_VALUES) as u32;
        }
    }

    // Keep the original position even when the name contains escapes.
    // The usual case only needs the reference and an end position.
    fn name<'a>(self, doc: &'a [u8], names: &'a [u8]) -> &'a [u8] {
        if self.stop & DECODED == 0 {
            &doc[self.key as usize..self.stop as usize]
        } else {
            let at = (self.stop & !DECODED) as usize;
            let (len, data) = names[at..].split_first_chunk::<4>().unwrap();
            &data[..u32::from_le_bytes(*len) as usize]
        }
    }
}

#[derive(Default)]
pub(crate) struct Plan {
    limit: usize,
    text: Vec<u8>,
    hash: foldhash::fast::RandomState,
    names: Vec<u8>,
    directory: usize,
    stride: usize,
    wide: bool,
    items: Vec<Item>,
    keys: Vec<Member>,
}

// A value plus its separator needs at least two bytes. An empty quoted
// key, colon, shortest value and separator need at least five. Reserve
// space for the final item too. The byte limit is checked before use.
fn capacities(len: usize) -> (usize, usize) {
    (MAX_VALUES.min(len / 2 + 1), MAX_VALUES.min(len / 5 + 1))
}

pub(crate) fn memory(max_mib: u64) -> (u64, u64) {
    let (items, keys) = capacities(max_mib as usize * MIB);
    let arrays = items * size_of::<Item>() + keys * size_of::<Member>();
    // Shared text and key storage, item and field arrays, and scratch for open
    // keys and escaped strings. A stream has its own output buffer, one
    // bit per item, a pipe and bounded escaped-string scratch space.
    (2 * max_mib + arrays.div_ceil(MIB) as u64 + 6, max_mib + 7)
}

impl Plan {
    pub(crate) fn load(
        file: &std::fs::File,
        bytes: u64,
        max_mib: u64,
        deadline: Instant,
    ) -> Result<Self> {
        Self::build(
            super::compare::reference(file, bytes, deadline)?,
            max_mib,
            deadline,
        )
    }

    pub(crate) fn report(&self) -> Value {
        json!({"values":self.items.len(),"fields":self.keys.len(),"max_output_bytes":self.limit})
    }

    // The first value in a top-level array immediately follows its parent.
    // Its next offset skips the entire subtree, regardless of nesting.
    pub(super) fn sequence(&self, count: u32) -> Result<impl Iterator<Item = u32> + '_> {
        let root = self.items[0];
        ensure!(
            self.text[root.begin as usize] == b'[' && root.size == count,
            "reference must be an array of exactly {count} documents"
        );
        let mut next = 1;
        Ok((0..count).map(move |_| {
            let here = next;
            next = self.items[here as usize].next;
            here
        }))
    }

    fn tag(&self, s: &[u8]) -> u32 {
        self.hash.hash_one(s) as u32
    }

    pub(super) fn build(text: Vec<u8>, max_mib: u64, deadline: Instant) -> Result<Self> {
        ensure!(
            (1..=MAX_MIB).contains(&max_mib) && text.len() <= max_mib as usize * MIB,
            "JSON fixture exceeds max_mib"
        );
        // Validate UTF-8 once. The bounded index walk checks the syntax
        // and token limits together, before a byte can be used as evidence.
        std::str::from_utf8(&text).context("invalid JSON fixture")?;
        let (items, keys) = capacities(text.len());
        let mut plan = Plan {
            limit: max_mib as usize * MIB,
            ..Plan::default()
        };
        plan.items.try_reserve_exact(items)?;
        plan.keys.try_reserve_exact(keys)?;
        let mut pending = Vec::new();
        pending.try_reserve_exact(MAX_OPEN_KEYS.min(keys))?;
        let mut p = Cursor { doc: &text, pos: 0 };
        plan.visit(&mut p, 0, &mut pending, deadline)?;
        p.skip();
        ensure!(p.pos == text.len(), "trailing output");
        drop(pending);
        plan.text = text;
        plan.index(deadline)?;
        Ok(plan)
    }

    fn reserve_index(&mut self, len: usize) -> Result<()> {
        if self.names.capacity() == 0 {
            self.names.try_reserve_exact(len)?;
        }
        Ok(())
    }

    // Each pending key stays until its owning object closes. Sorting a
    // suffix leaves all enclosing objects untouched. Bound equal-hash runs
    // before comparing exact names to avoid quadratic work.
    fn object(
        &mut self,
        p: &mut Cursor,
        depth: usize,
        pending: &mut Vec<Member>,
        deadline: Instant,
        item: &mut Item,
    ) -> Result<()> {
        let start = pending.len();
        while !p.at(b'}') {
            if pending.len() > start {
                ensure!(p.at(b','), "missing JSON comma");
                p.skip();
            }
            ensure!(pending.len() < MAX_OPEN_KEYS, "too many open keys");
            let start_byte = p.pos + 1;
            let name = p
                .string::<true>()
                .context("invalid or oversized JSON key")?;
            let stop = if matches!(name, std::borrow::Cow::Borrowed(_)) {
                (start_byte + name.len()) as u32
            } else {
                self.reserve_index(p.doc.len())?;
                let index = self.names.len() as u32;
                self.names
                    .extend_from_slice(&(name.len() as u32).to_le_bytes());
                self.names.extend_from_slice(&name);
                DECODED | index
            };
            pending.push(Member {
                tag: self.tag(&name),
                key: start_byte as u32,
                stop,
                value: self.items.len() as u32,
            });
            // Escaped names own a decoding buffer. The pool holds the
            // permanent copy, so release the temporary before recursion.
            drop(name);
            ensure!(p.at(b':'), "missing JSON colon");
            self.visit(p, depth + 1, pending, deadline)?;
            pending.last_mut().unwrap().finish(p.pos);
        }
        let keys = &mut pending[start..];
        keys.sort_unstable_by_key(|m| m.tag);
        for i in 1..keys.len() {
            let k = keys[i];
            for j in (0..i).rev() {
                let prev = keys[j];
                if k.tag != prev.tag {
                    break;
                }
                ensure!(i - j < 32, "too many JSON key hash collisions");
                ensure!(
                    k.name(p.doc, &self.names) != prev.name(p.doc, &self.names),
                    "duplicate JSON field"
                );
            }
        }
        item.first = self.keys.len() as u32;
        item.size = keys.len() as u32;
        self.keys.extend_from_slice(keys);
        pending.truncate(start);
        Ok(())
    }

    fn visit(
        &mut self,
        p: &mut Cursor,
        depth: usize,
        pending: &mut Vec<Member>,
        deadline: Instant,
    ) -> Result<()> {
        p.skip();
        let id = self.items.len();
        ensure!(id < MAX_VALUES, "JSON fixture exceeds {MAX_VALUES} values");
        if id.is_multiple_of(2048) {
            ensure!(Instant::now() < deadline, "JSON setup timed out");
        }
        ensure!(
            depth < MAX_DEPTH || !matches!(p.doc.get(p.pos), Some(b'{' | b'[')),
            "JSON fixture exceeds {MAX_DEPTH} levels"
        );
        self.items.push(Item::default());
        let mut item = Item {
            begin: p.pos as u32,
            ..Item::default()
        };
        match p.doc.get(p.pos) {
            Some(b'{') => {
                p.pos += 1;
                self.object(p, depth, pending, deadline, &mut item)?;
            }
            Some(b'[') => {
                p.pos += 1;
                while !p.at(b']') {
                    if self.items.len() > id + 1 {
                        ensure!(p.at(b','), "missing JSON comma")
                    }
                    self.visit(p, depth + 1, pending, deadline)?;
                    item.size += 1;
                }
            }
            Some(b'"') => {
                p.string::<true>()
                    .context("invalid or oversized JSON string")?;
            }
            Some(_) => ensure!(p.scalar(), "invalid JSON literal"),
            None => bail!("missing token"),
        }
        item.end = p.pos as u32;
        item.next = self.items.len() as u32;
        if item.indexed_array() && p.doc[item.begin as usize] == b'[' && !item.flat(id) {
            self.reserve_index(p.doc.len())?;
            self.index_array(id, &mut item);
        }
        self.items[id] = item;
        Ok(())
    }
}
