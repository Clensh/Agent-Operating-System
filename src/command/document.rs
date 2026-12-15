//! Match test output against one bounded, validated JSON reference.
//! The array order and exact number tokens belong to the contract. A key
//! lookup always compares decoded bytes, even after a matching hash.
#[cfg(any(test, feature = "json-sdk"))]
mod abi;
mod compare;
mod output;
mod scan;
mod session;
pub(crate) use session::session;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, bail, ensure};
use scan::Cursor;
use serde_json::{Value, json};
use std::{
    hash::BuildHasher,
    time::{Duration, Instant},
};

pub(crate) const MAX_MIB: u64 = 16;
const MIB: usize = 1 << 20;
const MAX_VALUES: usize = 1 << 20;
const MAX_OPEN_KEYS: usize = 1 << 16;
const MAX_DEPTH: usize = 64;
const WINDOW: Duration = Duration::from_secs(60);

// Items form a flat preorder traversal. next jumps over the full subtree,
// so an array never needs child pointers. Every object owns a sorted range
// in keys. Names are decoded once into a separate byte pool.
#[derive(Default, Copy, Clone)]
struct Item {
    begin: u32,
    end: u32,
    next: u32,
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

#[derive(Default)]
pub(crate) struct Plan {
    limit: usize,
    text: Vec<u8>,
    hash: foldhash::fast::RandomState,
    names: Vec<u8>,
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
    // Shared text and names, item and field arrays, and scratch for open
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
    fn sequence(&self, count: u32) -> Result<impl Iterator<Item = u32> + '_> {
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

    fn name(&self, key: Member) -> &[u8] {
        &self.names[key.key as usize..key.stop as usize]
    }

    fn build(text: Vec<u8>, max_mib: u64, deadline: Instant) -> Result<Self> {
        ensure!(
            (1..=MAX_MIB).contains(&max_mib) && text.len() <= max_mib as usize * MIB,
            "JSON fixture exceeds max_mib"
        );
        // RawValue validates syntax and UTF-8 without rounding numbers
        // through f64 or discarding a repeated object member.
        serde_json::from_slice::<&serde_json::value::RawValue>(&text)
            .context("invalid JSON fixture")?;
        let (items, keys) = capacities(text.len());
        let mut plan = Plan {
            limit: max_mib as usize * MIB,
            ..Plan::default()
        };
        plan.items.try_reserve_exact(items)?;
        plan.names.try_reserve_exact(text.len())?;
        plan.keys.try_reserve_exact(keys)?;
        let mut pending = Vec::new();
        pending.try_reserve_exact(MAX_OPEN_KEYS.min(keys))?;
        let mut p = Cursor { doc: &text, pos: 0 };
        plan.visit(&mut p, 0, &mut pending, deadline)?;
        p.skip();
        ensure!(p.pos == text.len(), "trailing output");
        plan.text = text;
        Ok(plan)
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
            let name = p
                .string::<false>()
                .context("invalid or oversized JSON key")?;
            let key = self.names.len() as u32;
            self.names.extend_from_slice(&name);
            pending.push(Member {
                tag: self.tag(&name),
                key,
                stop: self.names.len() as u32,
                value: self.items.len() as u32,
            });
            // Escaped names own a decoding buffer. The pool holds the
            // permanent copy, so release the temporary before recursion.
            drop(name);
            ensure!(p.at(b':'), "missing JSON colon");
            self.visit(p, depth + 1, pending, deadline)?;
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
                ensure!(self.name(k) != self.name(prev), "duplicate JSON field");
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
                p.string::<false>()
                    .context("invalid or oversized JSON string")?;
            }
            Some(_) => {
                let left = &p.doc[p.pos..];
                let width = left
                    .iter()
                    .position(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}' | b']'))
                    .unwrap_or(left.len());
                ensure!(width > 0, "invalid scalar");
                p.pos += width;
            }
            None => bail!("missing token"),
        }
        item.end = p.pos as u32;
        item.next = self.items.len() as u32;
        self.items[id] = item;
        Ok(())
    }
}
