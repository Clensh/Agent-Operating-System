//! Keep the compact, fused numeric checks contiguous. A set of bytes
//! needs its own 32-byte mask only when the caller requests one.
use crate::command::bytes::{
    batch::{self, Check, MAX_CHECKS},
    class::{Mask, Query, group},
    reduce::Op,
};
use anyhow::{Context, Result, bail, ensure};
use std::io::Write;

// One bit per requested position is enough to merge the two result streams.
const _: () = assert!(MAX_CHECKS <= u32::BITS as usize);

#[derive(Clone, Default)]
pub(super) struct Checks {
    plain: Vec<Check>,
    sets: Vec<group::Check>,
    set_positions: u32,
}

impl Checks {
    pub fn parse(spec: &str) -> Result<Self> {
        ensure!(spec.len() <= 1024, "operation list exceeds 1024 bytes");
        let mut checks = Self::default();
        for (i, s) in spec.split(',').enumerate() {
            ensure!(i < MAX_CHECKS, "at most {MAX_CHECKS} operations per buffer");
            if let Some((kind, terms)) = s.split_once('=')
                && is_set(kind, terms)
            {
                let query = match kind {
                    "count-in" | "count-out" => Query::Count,
                    _ => Query::try_from(search(kind)?)
                        .map_err(|_| anyhow::anyhow!("unknown byte query"))?,
                };
                let mut mask = mask(terms)?;
                if kind == "count-out" {
                    for byte in &mut mask {
                        *byte = !*byte;
                    }
                }
                checks.set_positions |= 1 << i;
                checks.sets.push(group::Check::new(query, mask));
            } else {
                checks.plain.push(Check::new(operation(s)?));
            }
        }
        Ok(checks)
    }

    pub fn reset(&mut self) {
        for check in &mut self.plain {
            check.reset()
        }
        for s in &mut self.sets {
            s.value = 0
        }
    }

    pub fn extend(&mut self, data: &[u8], offset: usize) {
        batch::extend(&mut self.plain, data, offset);
        group::extend(&mut self.sets, data, offset);
    }

    pub fn len(&self) -> usize {
        self.plain.len() + self.sets.len()
    }

    pub fn values(&self) -> impl Iterator<Item = u64> + '_ {
        let mut plain = self.plain.iter();
        let mut sets = self.sets.iter();
        let mut flags = self.set_positions;
        std::iter::from_fn(move || {
            let from_set = flags & 1 != 0;
            flags >>= 1;
            if from_set {
                sets.next().map(|s| s.value)
            } else {
                plain.next().map(|s| s.value)
            }
        })
    }

    pub fn reply(&self, output: &mut impl Write, id: u32) -> std::io::Result<()> {
        if let [one] = self.plain.as_slice()
            && self.sets.is_empty()
        {
            return writeln!(output, "{id} {}", one.value);
        }
        write!(output, "{id}")?;
        for value in self.values() {
            write!(output, " {value}")?;
        }
        writeln!(output)
    }
}

fn is_set(kind: &str, terms: &str) -> bool {
    // Older single-byte and range arguments accepted a leading plus.
    // A plus between decimal terms separates members of a set.
    match kind {
        "count-in" | "count-out" => true,
        "count" => false,
        _ => terms
            .split("..")
            .any(|n| n.strip_prefix('+').unwrap_or(n).contains('+')),
    }
}

fn mask(terms: &str) -> Result<Mask> {
    let mut mask = [0; 32];
    for term in terms.split('+') {
        ensure!(
            term.split("..").all(|n| n.len() <= 3),
            "expected at most three decimal digits per byte"
        );
        let (lo, hi) = interval(term)?;
        for b in lo..=hi {
            mask[usize::from(b >> 3)] |= 1 << (b & 7);
        }
    }
    Ok(mask)
}

fn interval(s: &str) -> Result<(u8, u8)> {
    let (a, b) = s.split_once("..").unwrap_or((s, s));
    let (lo, hi) = (byte(a)?, byte(b)?);
    ensure!(lo <= hi, "expected LO <= HI");
    Ok((lo, hi))
}

fn byte(s: &str) -> Result<u8> {
    s.parse::<u8>().context("expected a byte from 0 to 255")
}

fn search(kind: &str) -> Result<u32> {
    match kind {
        "first-in" => Ok(16),
        "first-out" => Ok(17),
        "last-in" => Ok(18),
        "last-out" => Ok(19),
        _ => bail!("unknown byte search"),
    }
}

fn operation(s: &str) -> Result<Op> {
    Ok(match s {
        "sum" => Op::Sum,
        "xor" => Op::Xor,
        "or" => Op::Or,
        "and" => Op::And,
        "min" => Op::Min,
        "max" => Op::Max,
        _ => {
            let (code, range) = match s.split_once('=') {
                Some(("count", n)) => return Ok(Op::Count(byte(n)?)),
                Some((kind, range)) => (search(kind)?, range),
                _ => bail!("expected a byte operation, count-in=SET or a range search"),
            };
            let (lo, hi) = interval(range)?;
            let arg = u16::from_be_bytes([lo, hi]);
            Op::try_from((code, u32::from(arg)))
                .map_err(|_| anyhow::anyhow!("expected LO <= HI"))?
        }
    })
}
