//! Scan complete source lines near candidate hits. Both sparse and dense
//! regions use the same token comparison and line numbering.
use super::{MAX_SYMBOLS, search};
use memchr::{memchr, memchr_iter, memmem::Finder, memrchr};

const _: () = assert!(MAX_SYMBOLS <= u16::BITS as usize);

/// Bucket by the first byte and low length byte. Collisions only add a
/// comparison. Every match checks the entire token against the original.
pub(super) struct Tokens<'a> {
    names: &'a [&'a str],
    slots: [u16; 256],
}

impl<'a> Tokens<'a> {
    pub(super) fn new(names: &'a [&'a str]) -> Self {
        let mut lookup = Self {
            names,
            slots: [0; 256],
        };
        for (i, &name) in names.iter().enumerate() {
            lookup.slots[Self::key(name.as_bytes())] |= 1 << i;
        }
        lookup
    }

    fn key(name: &[u8]) -> usize {
        (name[0] ^ name.len() as u8) as usize
    }

    fn bit(&self, word: &[u8]) -> u16 {
        if word.is_empty() {
            return 0;
        }
        let mut bits = self.slots[Self::key(word)];
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            if self.names[i].as_bytes() == word {
                return 1 << i;
            }
            bits &= bits - 1;
        }
        0
    }

    pub(super) fn line_mask(&self, line: &str) -> u16 {
        if line.is_ascii() {
            line.as_bytes()
                .split(|b| !search::ascii_word(*b))
                .fold(0, |bits, word| bits | self.bit(word))
        } else {
            line.split(|c| !search::word(c))
                .fold(0, |bits, word| bits | self.bit(word.as_bytes()))
        }
    }
}

/// Keep the next hit of each needle until its line is consumed. Nearby hits
/// grow the lookahead from 64 bytes to 8 KiB. A gap over 128 bytes resets it.
/// Sizes only affect how many extra complete lines get tokenized.
pub(super) fn matching_spans<'a>(
    body: &'a str,
    needles: &[Finder<'_>],
) -> impl Iterator<Item = (usize, &'a str)> {
    let bytes = body.as_bytes();
    let mut at = 0;
    let mut next = [0; MAX_SYMBOLS];
    let mut index = 0;
    let mut extra = 0;
    std::iter::from_fn(move || {
        if at == bytes.len() {
            return None;
        }
        let mut first = bytes.len();
        for (q, pos) in needles.iter().zip(&mut next) {
            if at == 0 || *pos < at {
                *pos = q.find(&bytes[at..]).map_or(bytes.len(), |i| i + at);
            }
            first = first.min(*pos);
        }
        if first == bytes.len() {
            return None;
        }
        let start = memrchr(b'\n', &bytes[at..first]).map_or(at, |i| at + i + 1);
        let number = index + memchr_iter(b'\n', &bytes[at..start]).count();
        extra = if start - at > 128 {
            0
        } else {
            (extra * 4).clamp(64, 8192)
        };
        // Only the ASCII newline positions become string boundaries.
        let cut = (first + extra).min(bytes.len());
        let end = memchr(b'\n', &bytes[cut..]).map_or(bytes.len(), |i| cut + i + 1);
        if end < bytes.len() {
            index = number + memchr_iter(b'\n', &bytes[start..end]).count();
        }
        at = end;
        Some((number, &body[start..end]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_mask_counts_each_name_once_and_keeps_unicode_boundaries() {
        let names = [
            "aXz",
            "aYz",
            "πράξη",
            "puts",
            "πx",
            "alpha",
            "b",
            "a",
            "a$z",
            "a_z",
            "_name",
            "aZz",
        ];
        let lookup = Tokens::new(&names);
        for (i, &name) in names.iter().enumerate() {
            assert_eq!(lookup.line_mask(name), 1 << i);
        }
        let all = (1 << MAX_SYMBOLS) - 1;
        assert_eq!(lookup.line_mask(&names.join("; ")), all);
        for line in ["", "a2z π$πx aπ", "aXa !puts2!", "a_$z…ΩaXz", "aXYZ"] {
            assert_eq!(lookup.line_mask(line), 0);
        }
        for line in ["a;a;aYz a$z, a$z", "aYz🌿a$z; a", "a$z…a aYz"] {
            assert_eq!(lookup.line_mask(line), (1 << 7) | (1 << 1) | (1 << 8));
        }
    }

    #[test]
    fn matching_spans_include_whole_lines_in_source_order() {
        let terms = ["open", "read", "write", "close", "πρακτικός"];
        let needles = terms.iter().map(Finder::new).collect::<Vec<_>>();
        let mut body = "// file header\n".repeat(900);
        body.push_str("open(); read(); write(); close();\r\n\n");
        body.push_str(&"open(); read(); write(); close();\n".repeat(920));
        body.push_str(&"other\n".repeat(1200));
        body.push_str(&"πρακτικός".repeat(620));
        body.push_str("\n\nlast read\r");
        let matches = |line: &&str| terms.iter().any(|q| line.contains(q));
        let want = body.lines().enumerate().filter(|(_, l)| matches(l));
        let got = matching_spans(&body, &needles)
            .flat_map(|(first, block)| {
                block
                    .lines()
                    .enumerate()
                    .map(move |(offset, line)| (first + offset, line))
            })
            .filter(|(_, l)| matches(l));
        assert!(got.eq(want));
    }
}
