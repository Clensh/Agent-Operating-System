//! A persistent project inventory can reuse parsed links, never source text.
//! Slot numbers refer to the same immutable, sorted path list. Every caller
//! first opens and reads the file again, including after a missed watch event.
use super::Links;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, sync::OnceLock};

// Bound both the table and all the Vec allocations it retains. Contended
// slots, edits and high fan-out files simply use the freshly parsed links.
const SLOTS: usize = 4096;
const MAX_LINKS: usize = 8;

struct Entry {
    file: usize,
    digest: [u8; 32],
    links: Links,
}

#[derive(Default)]
pub(in crate::project) struct Memo(OnceLock<Box<[OnceLock<Entry>]>>);

impl Memo {
    pub(super) fn check(
        &self,
        paths: usize,
        file: usize,
        text: &str,
        parse: impl FnOnce() -> Links,
    ) -> Cow<'_, Links> {
        if file >= paths {
            return Cow::Owned(parse());
        }
        let table = self
            .0
            .get_or_init(|| (0..paths.min(SLOTS)).map(|_| OnceLock::new()).collect());
        let slot = &table[file % table.len()];
        if let Some(row) = slot.get() {
            if row.file == file && row.digest == <[u8; 32]>::from(Sha256::digest(text)) {
                return Cow::Borrowed(&row.links);
            }
            return Cow::Owned(parse());
        }
        let links = parse();
        if links.found.capacity() > MAX_LINKS {
            return Cow::Owned(links);
        }
        let row = Entry {
            file,
            digest: Sha256::digest(text).into(),
            links,
        };
        match slot.set(row) {
            Ok(()) => Cow::Borrowed(&slot.get().expect("initialized above").links),
            Err(other) => Cow::Owned(other.links),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::dependencies::{Form, Link};

    #[test]
    fn unchanged_contents_share_links_only_for_the_same_path_in_one_index() {
        let table = Memo::default();
        let parse = |file| Links {
            found: vec![Link {
                line: 1,
                file,
                kind: Form::Js,
            }],
            ..Default::default()
        };
        assert!(matches!(table.check(0, 0, "", || parse(0)), Cow::Owned(_)));
        let row = |file, txt, link| table.check(SLOTS + 1, file, txt, || parse(link)).found[0].file;
        assert_eq!(row(0, "./a", 1), 1);
        assert_eq!(row(0, "./b", 2), 2);
        // Same relative import from a different directory and a colliding slot.
        assert_eq!(row(SLOTS, "./a", 3), 3);
        assert_eq!(
            table.check(SLOTS + 1, 0, "./a", || unreachable!()).found[0].file,
            1
        );
        let fresh = Memo::default();
        assert_eq!(
            fresh.check(SLOTS + 1, 0, "./a", || parse(4)).found[0].file,
            4
        );
        for id in 0..2 {
            let full = table.check(SLOTS + 1, 1, "many", || Links {
                found: vec![
                    Link {
                        line: 1,
                        file: id,
                        kind: Form::Js
                    };
                    MAX_LINKS + 1
                ],
                ..Default::default()
            });
            assert_eq!(full.found[0].file, id);
        }
    }
}
