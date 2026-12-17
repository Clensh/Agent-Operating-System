//! Jump past contiguous runs of validated array elements. A common byte
//! prefix may end in the middle of any token, including a longer number.
//! Resume at a complete child and let the normal matcher check its delimiter.
use super::{Cursor, Item, PREFIX_MIN, Pass, Plan};

impl Plan {
    pub(super) fn array_runs<const SPACED: bool>(
        &self,
        id: usize,
        item: Item,
        check: &mut Cursor,
        pass: &mut Pass,
    ) -> Option<usize> {
        let mut next = id + 1;
        let mut from = item.begin as usize + 1;
        let end = item.end as usize;
        while next < item.next as usize && end - from >= PREFIX_MIN {
            // The first pass typically reuses the mismatch found while
            // comparing the parent. Later runs may have different offsets.
            let common = pass.common(from, &self.text[from..end], check);
            if common == end - from {
                check.pos += common - 1; // Leave the closing bracket to array.
                return Some(item.next as usize);
            }
            // Try one short lead-in. Repeated searches need longer runs
            // to pay for looking up a boundary and realigning cursors.
            if common >= 1024 || (next == id + 1 && common >= 128) {
                let (after, covered) = self.covered_end(id, next, item, from + common);
                if after != next {
                    check.pos += covered - from;
                    next = after;
                    if next == item.next as usize {
                        break;
                    }
                }
            } else if next != id + 1 {
                // A different layout throughout favors the separator loop.
                break;
            }
            if next != id + 1 && !check.at(b',') {
                return None;
            }
            if !self.matches::<SPACED>(next, check, pass) {
                return None;
            }
            let child = self.items[next];
            // A reformatted child may also have changed the whitespace
            // that follows it. Re-align on the next delimiter without
            // assuming that it is the comma or closing bracket we need.
            let mut reference = Cursor {
                doc: &self.text,
                pos: child.end as usize,
            };
            reference.skip();
            check.skip();
            from = reference.pos;
            next = child.next as usize;
        }
        Some(next)
    }
}
