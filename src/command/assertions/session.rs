//! A test harness owns this child and both of its pipes. One reference
//! followed by exactly COUNT length-prefixed outputs. Nothing persists
//! beyond the session. A later success cannot erase an earlier failure.
use super::{MAX_MIB, MIB, Reference, Separator};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Write};

const MAX_COUNT: u32 = 1 << 20;

fn read_frame(reader: &mut impl Read, buffer: &mut Vec<u8>, limit: usize) -> Result<usize> {
    let mut header = [0; 4];
    reader
        .read_exact(&mut header)
        .context("incomplete frame header")?;
    let len = u32::from_be_bytes(header) as usize;
    ensure!(len <= limit, "frame exceeds max_mib");
    if buffer.len() < len {
        buffer.try_reserve_exact(len - buffer.len())?;
        buffer.resize(len, 0);
    }
    reader
        .read_exact(&mut buffer[..len])
        .context("incomplete frame")?;
    Ok(len)
}

pub(crate) fn session(action: &str, args: &[String]) -> Result<()> {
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
