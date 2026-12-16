//! A test harness owns this child and both of its pipes. Assertions take
//! one reference before the length-prefixed outputs. Reductions take just
//! the outputs. A later success cannot erase an earlier failure.
use super::reductions::Checks;
use super::{MAX_MIB, MIB, Reference, Separator};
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
fn read_values(reader: &mut impl io::BufRead, size: usize, checks: &mut Checks) -> Result<()> {
    let mut consumed = 0;
    checks.reset();
    while consumed < size {
        let chunk = match reader.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        ensure!(!chunk.is_empty(), "incomplete frame");
        let n = (size - consumed).min(chunk.len());
        checks.extend(&chunk[..n], consumed);
        reader.consume(n);
        consumed += n;
    }
    Ok(())
}

// Send one reply per frame with decimal values in request order. Flush
// before reading the next frame so callers can check each result immediately.
fn reduce(args: &[String]) -> Result<()> {
    let [name, count, limit] = args else {
        bail!("expected aos ci reduce OP[,OP...] COUNT MAX_MIB")
    };
    let mut checks = Checks::parse(name)?;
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
        checks.reply(&mut output, id)?;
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
    use crate::command::bytes::reduce::Op;
    let mut checks = Checks::parse("sum,count=7,xor,or,and,min,max,count-in=3+5+7").unwrap();
    for size in [1, 3, 64, 256, 4096] {
        let mut reader = io::BufReader::with_capacity(size, frames.as_slice());
        for data in [&first[..], &[], last] {
            let n = frame_size(&mut reader, 512).unwrap();
            assert_eq!(n, data.len());
            read_values(&mut reader, n, &mut checks).unwrap();
            let mut reply = Vec::new();
            checks.reply(&mut reply, 1).unwrap();
            let mut expected = String::from("1");
            for op in [
                Op::Sum,
                Op::Count(7),
                Op::Xor,
                Op::Or,
                Op::And,
                Op::Min,
                Op::Max,
            ] {
                expected.push_str(&format!(" {}", op.run(data)));
            }
            let matches = data.iter().filter(|&&b| matches!(b, 3 | 5 | 7)).count();
            assert_eq!(reply, format!("{expected} {matches}\n").as_bytes());
        }
        assert!(frame_size(&mut reader, 512).is_err());
    }
}
