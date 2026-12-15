//! A test harness owns this child and both of its pipes. One reference
//! followed by exactly COUNT length-prefixed documents. Nothing persists
//! beyond the session. A later success cannot erase an earlier failure.
use super::{MAX_MIB, MIB, Plan, WINDOW};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{self, Read, Write},
    time::Instant,
};

const MAX_COUNT: u32 = 1 << 20;

fn read_frame(reader: &mut impl Read, buffer: &mut Vec<u8>, limit: usize) -> Result<usize> {
    let mut header = [0; 4];
    reader
        .read_exact(&mut header)
        .context("incomplete frame header")?;
    let len = u32::from_be_bytes(header) as usize;
    ensure!(len <= limit, "JSON frame exceeds max_mib");
    if buffer.len() < len {
        buffer.try_reserve_exact(len - buffer.len())?;
        buffer.resize(len, 0);
    }
    reader
        .read_exact(&mut buffer[..len])
        .context("incomplete JSON frame")?;
    Ok(len)
}

pub(crate) fn session(args: &[String]) -> Result<()> {
    let (count, max_mib, sequence) = match args {
        [count, limit] => (count, limit, false),
        [count, limit, flag] if flag == "--sequence" => (count, limit, true),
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
    let plan = Plan::build(gold, max_mib, Instant::now() + WINDOW)?;
    let mut nodes = sequence.then(|| plan.sequence(count)).transpose()?;
    writeln!(output, "ready 1")?;
    output.flush()?;

    let mut data = Vec::new();
    let mut failed = 0;
    for id in 1..=count {
        let n = read_frame(&mut input, &mut data, limit)
            .with_context(|| format!("reading assertion {id}"))?;
        let deadline = Instant::now() + WINDOW;
        let node = match &mut nodes {
            Some(nodes) => nodes.next().context("missing sequence entry")? as usize,
            None => 0,
        };
        let result = plan.compare_at(node, &data[..n], deadline);
        ensure!(Instant::now() < deadline, "comparison {id} timed out");
        match result {
            Ok(()) => writeln!(output, "ok {id}")?,
            Err(pos) => {
                failed += 1;
                writeln!(output, "different {id} {}", pos + 1)?;
            }
        }
        output.flush()?;
    }
    ensure!(
        input.read(&mut [0])? == 0,
        "extra input after {count} assertions"
    );
    ensure!(failed == 0, "{failed} of {count} JSON assertions failed");
    Ok(())
}
