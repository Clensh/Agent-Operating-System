//! Jump to a literal occurrence before splitting or counting lines.
//! Validated queries never contain a line break and cannot be empty.
use super::{ascii_word, word};
use memchr::{memchr, memchr_iter, memmem::Finder, memrchr};

/// Zero-based line, complete line text, and byte column of the first hit.
/// Match str::lines exactly, including CRLF and an unterminated final line.
pub(super) fn matching_lines<'a>(
    text: &'a str,
    needle: &Finder<'_>,
    skip: usize,
    whole: bool,
) -> impl Iterator<Item = (usize, &'a str, usize)> {
    let at = if skip == 0 {
        0
    } else {
        memchr_iter(b'\n', text.as_bytes())
            .nth(skip - 1)
            .map_or(text.len(), |i| i + 1)
    };
    let mut tail = &text[at..];
    let mut index = skip;
    std::iter::from_fn(move || {
        let bytes = tail.as_bytes();
        let first = if whole {
            identifier(tail, needle)?
        } else {
            needle.find(bytes)?
        };
        let before = &bytes[..first];
        let start = memrchr(b'\n', before).map_or(0, |i| i + 1);
        let number = if start == 0 {
            index
        } else {
            index + 1 + memchr_iter(b'\n', &before[..start - 1]).count()
        };
        let line = if let Some(after) = memchr(b'\n', &bytes[first..]) {
            let end = first + after;
            let raw = &tail[start..end];
            tail = &tail[end + 1..];
            raw.strip_suffix('\r').unwrap_or(raw)
        } else {
            let raw = &tail[start..];
            tail = "";
            raw
        };
        index = number + 1;
        Some((number, line, first - start))
    })
}

fn identifier(text: &str, needle: &Finder<'_>) -> Option<usize> {
    let mut at = 0;
    loop {
        let start = at + needle.find(&text.as_bytes()[at..])?;
        let after = start + needle.needle().len();
        let tail = &text[after..];
        if !text[..start].ends_with(word) && !tail.starts_with(word) {
            return Some(start);
        }
        // This is a fragment of a word. No other hit inside it can be a whole name.
        let stop = tail.as_bytes().iter().position(|&b| !ascii_word(b))?;
        at = after + stop;
        // The first non-ASCII byte must begin a UTF-8 scalar. Continue from
        // that boundary when the word or its delimiter is non-ASCII.
        if !tail.as_bytes()[stop].is_ascii() {
            at += tail[stop..].find(|c| !word(c))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_lines_keep_byte_columns_and_original_line_numbers() {
        let lots = format!(
            "{}// π needle one needle\n\nneedle\r\nlast π\r",
            "x\r\n".repeat(72)
        );
        let long = format!(
            "{}\n{}\r\nneedle π\n{}",
            "π".repeat(800),
            "λ".repeat(229),
            "\n".repeat(93)
        );
        for text in [
            "",
            "needle",
            "needle\r",
            "\r\nneedle\r\nπneedle\n",
            "απππ\n$needle!\r\nπ\n",
            "aπneedle π;needleøπ🎵needle();needle7\n",
            "_needle one needle;needle();\nππππ π",
            &lots,
            &long,
        ] {
            for q in ["needle", "π", "ππ", "needle one", "$needle", "absent", "x"] {
                let needle = Finder::new(q);
                for skip in [0, 1, 2, 72, 73, 180] {
                    let matched = text
                        .lines()
                        .enumerate()
                        .skip(skip)
                        .filter_map(|(i, line)| line.find(q).map(|p| (i, line, p)));
                    assert!(
                        matching_lines(text, &needle, skip, false).eq(matched),
                        "{q} after {skip}"
                    );
                    if q.chars().all(word) {
                        let expected =
                            text.lines().enumerate().skip(skip).filter_map(|(i, line)| {
                                line.match_indices(q)
                                    .find(|(p, _)| {
                                        !line[..*p].ends_with(word)
                                            && !line[*p + q.len()..].starts_with(word)
                                    })
                                    .map(|(p, _)| (i, line, p))
                            });
                        assert!(
                            matching_lines(text, &needle, skip, true).eq(expected),
                            "{q} after {skip}"
                        );
                    }
                }
            }
        }
    }
}
