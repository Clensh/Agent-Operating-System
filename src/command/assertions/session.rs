//! A test harness owns this child and both of its pipes. Assertions take
//! one reference before the length-prefixed outputs. Reductions take just
//! the outputs. A later success cannot erase an earlier failure.
use super::{MAX_MIB, MIB, Reference, Separator};
use crate::command::bytes::{
    batch::{self, Check, MAX_CHECKS},
    reduce::Op,
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Write};

const MAX_COUNT: u32 = 1 << 20;

fn frame_size(reader: &mut impl Read, limit: usize) -> Result<usize> {
    let mut header = [0; 4];
    reader
        .read_exact(&mut header)
        .context("incomplete frame header")?;
    let len = u32::from_be_bytes(header) as usize;
    ensure!(len <= limit, "frame exceeds max_mib");
    Ok(len)
}

fn read_frame(reader: &mut impl Read, buffer: &mut Vec<u8>, limit: usize) -> Result<usize> {
    let len = frame_size(reader, limit)?;
    if buffer.len() < len {
        buffer.try_reserve_exact(len - buffer.len())?;
        buffer.resize(len, 0);
    }
    reader
        .read_exact(&mut buffer[..len])
        .context("incomplete frame")?;
    Ok(len)
}

fn bounds(count: &str, max_mib: &str) -> Result<(u32, u64)> {
    let count = count.parse::<u32>().context("invalid count")?;
    let max_mib = max_mib.parse::<u64>().context("invalid max_mib")?;
    ensure!(
        (1..=MAX_COUNT).contains(&count),
        "count must be 1–{MAX_COUNT}"
    );
    ensure!(
        (1..=MAX_MIB).contains(&max_mib),
        "max_mib must be 1–{MAX_MIB}"
    );
    Ok((count, max_mib))
}

// A terminal result can stop one search. Every other operation and
// the framing checks still need the complete input.
fn read_values(reader: &mut impl io::BufRead, size: usize, checks: &mut [Check]) -> Result<()> {
    let mut consumed = 0;
    for check in checks.iter_mut() {
        check.reset();
    }
    while consumed < size {
        let chunk = match reader.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        ensure!(!chunk.is_empty(), "incomplete frame");
        let n = (size - consumed).min(chunk.len());
        batch::extend(checks, &chunk[..n], consumed);
        reader.consume(n);
        consumed += n;
    }
    Ok(())
}

fn operation(s: &str) -> Result<Op> {
    let byte = |s: &str| s.parse::<u8>().context("expected a byte from 0 to 255");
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
                Some(("first-in", range)) => (16, range),
                Some(("first-out", range)) => (17, range),
                Some(("last-in", range)) => (18, range),
                Some(("last-out", range)) => (19, range),
                _ => bail!(
                    "expected sum, xor, or, and, min, max, count=BYTE, or first-in, first-out, last-in or last-out with =LO..HI"
                ),
            };
            let (lo, hi) = range.split_once("..").unwrap_or((range, range));
            let arg = u16::from_be_bytes([byte(lo)?, byte(hi)?]);
            Op::try_from((code, u32::from(arg)))
                .map_err(|_| anyhow::anyhow!("expected LO <= HI"))?
        }
    })
}

// Send one reply per frame with decimal values in request order. Flush
// before reading the next frame so callers can check each result immediately.
fn reduce(args: &[String]) -> Result<()> {
    let [name, count, limit] = args else {
        bail!("expected aos ci reduce OP[,OP...] COUNT MAX_MIB")
    };
    let mut checks = Vec::new();
    for op in name.split(',') {
        ensure!(
            checks.len() < MAX_CHECKS,
            "at most {MAX_CHECKS} operations per buffer"
        );
        checks.push(Check::new(operation(op)?));
    }
    let (count, limit) = bounds(count, limit)?;
    let mut input = io::BufReader::with_capacity(64 << 10, io::stdin().lock());
    let mut output = io::stdout().lock();
    #[cfg(target_os = "linux")]
    let mut tune_pipe = true;
    for id in 1..=count {
        let context = || format!("reading buffer {id}");
        let size = frame_size(&mut input, limit as usize * MIB).with_context(context)?;
        // Let the writer fill another block while checks run. Small frames
        // never request a larger pipe. A refused hint costs just one try.
        #[cfg(target_os = "linux")]
        if tune_pipe && size >= 128 << 10 {
            tune_pipe = false;
            if rustix::thread::sched_getaffinity(None).is_ok_and(|set| set.count() > 1) {
                super::super::pipe::enlarge(input.get_ref(), size.min(256 << 10));
            }
        }
        read_values(&mut input, size, &mut checks).with_context(context)?;
        if let [one] = checks.as_slice() {
            writeln!(output, "{id} {}", one.value)?;
        } else {
            write!(output, "{id}")?;
            for check in &checks {
                write!(output, " {}", check.value)?;
            }
            writeln!(output)?;
        }
        output.flush()?;
    }
    ensure!(
        input.read(&mut [0])? == 0,
        "extra input after {count} buffers"
    );
    Ok(())
}

pub(crate) fn session(action: &str, args: &[String]) -> Result<()> {
    if action == "reduce" {
        return reduce(args);
    }
    let (count, max_mib, separator, sequence) = match (action, args) {
        ("assert-json", [count, limit]) => (count, limit, None, false),
        ("assert-json", [count, limit, flag]) if flag == "--sequence" => (count, limit, None, true),
        ("assert-records", [count, limit]) => (count, limit, Some(Separator::Lf), false),
        ("assert-records", [count, limit, flag]) if flag == "--nul" => {
            (count, limit, Some(Separator::Nul), false)
        }
        ("assert-records", _) => bail!("expected aos ci assert-records COUNT MAX_MIB [--nul]"),
        _ => bail!("expected aos ci assert-json COUNT MAX_MIB [--sequence]"),
    };
    let (count, max_mib) = bounds(count, max_mib)?;
    let limit = max_mib as usize * MIB;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut gold = Vec::new();
    read_frame(&mut input, &mut gold, limit).context("reading reference")?;
    #[cfg(target_os = "linux")]
    if gold.len() > 64 << 10 {
        super::super::pipe::enlarge(&input, gold.len().min(512 << 10));
    }
    let plan = Reference::build(gold, max_mib, separator)?;
    let mut nodes = sequence.then(|| plan.sequence(count)).transpose()?;
    writeln!(output, "ready 1")?;
    output.flush()?;

    let mut data = Vec::new();
    let mut failed = 0;
    for id in 1..=count {
        let n = read_frame(&mut input, &mut data, limit)
            .with_context(|| format!("reading assertion {id}"))?;
        let node = match &mut nodes {
            Some(nodes) => nodes.next().context("missing sequence entry")? as usize,
            None => 0,
        };
        match plan
            .check(node, &data[..n])
            .with_context(|| format!("assertion {id}"))?
        {
            0 => writeln!(output, "ok {id}")?,
            pos => {
                failed += 1;
                writeln!(output, "different {id} {pos}")?;
            }
        }
        output.flush()?;
    }
    ensure!(
        input.read(&mut [0])? == 0,
        "extra input after {count} assertions"
    );
    ensure!(failed == 0, "{failed} of {count} assertions failed");
    Ok(())
}

#[test]
fn short_reads_and_adjacent_frames_keep_each_reduction_independent() {
    let first = (0..=u8::MAX).cycle().take(387).collect::<Vec<_>>();
    let last = b"\x80\xff\xfe";
    let mut frames = Vec::new();
    for data in [&first[..], &[], last] {
        frames.extend((data.len() as u32).to_be_bytes());
        frames.extend(data);
    }
    for op in [
        Op::Sum,
        Op::Count(7),
        Op::Xor,
        Op::Or,
        Op::And,
        Op::Min,
        Op::Max,
    ] {
        for size in [1, 3, 64, 256, 4096] {
            let mut reader = io::BufReader::with_capacity(size, frames.as_slice());
            for data in [&first[..], &[], last] {
                let mut checks = [Check::new(op)];
                let n = frame_size(&mut reader, 512).unwrap();
                assert_eq!(n, data.len());
                read_values(&mut reader, n, &mut checks).unwrap();
                assert_eq!(checks[0].value, op.run(data));
            }
            assert!(frame_size(&mut reader, 512).is_err());
        }
    }
}
