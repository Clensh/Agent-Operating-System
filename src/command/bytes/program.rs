//! The same packed program is used by Node, C clients and WebAssembly.
//! The caller supplies only raw records and prior numeric answers. Never
//! reconstruct typed Rust state from memory writable by another language.
use super::{
    batch,
    class::{Query, group},
    reduce::Op,
};

pub(super) const MASK: u8 = 0x80;
pub(super) const WIDTH: usize = 33;

pub(super) fn apply(
    data: &[u8],
    request: &[[u8; WIDTH]],
    offset: usize,
    previous: impl Fn(usize, u64) -> Option<u64>,
    mut store: impl FnMut(usize, u64),
) -> Option<()> {
    use batch::MAX_CHECKS;
    let mut simple = [batch::Check::new(Op::Sum); MAX_CHECKS];
    let mut sets = [group::Check::new(Query::Count, [0; 32]); MAX_CHECKS];
    let (mut n, mut m) = (0, 0);
    for (i, &[code, arg @ ..]) in request.iter().enumerate() {
        let (value, limit) = if code & MASK != 0 {
            let query = Query::try_from(u32::from(code & !MASK)).ok()?;
            let slot = sets.get_mut(m)?;
            *slot = group::Check::new(query, arg);
            m += 1;
            (&mut slot.value, offset as u64)
        } else {
            if arg[4..].iter().any(|&v| v != 0) {
                return None;
            }
            let arg = u32::from_le_bytes([arg[0], arg[1], arg[2], arg[3]]);
            let op = Op::try_from((u32::from(code), arg)).ok()?;
            let slot = simple.get_mut(n)?;
            *slot = batch::Check::new(op);
            n += 1;
            let limit = match op {
                Op::Sum => offset as u64 * 255,
                Op::Count(_) | Op::Search(_) => offset as u64,
                _ => 255,
            };
            (&mut slot.value, limit)
        };
        if offset != 0 {
            *value = previous(i, limit)?;
        }
    }

    // Validate the entire program before writing even the first answer.
    let simple = simple.get_mut(..n)?;
    let sets = sets.get_mut(..m)?;
    super::runs::extend(simple, sets, data, offset);
    let mut a = simple.iter();
    let mut b = sets.iter();
    for (i, op) in request.iter().enumerate() {
        let answer = if op[0] & MASK != 0 {
            b.next()?.value
        } else {
            a.next()?.value
        };
        store(i, answer);
    }
    Some(())
}
