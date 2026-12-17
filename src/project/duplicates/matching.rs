//! Find complete copies without a window allocation for each file.
use super::MAX_LINES;
use memchr::{memchr, memchr_iter, memmem::Finder, memrchr_iter};

/// Failure links for the selected lines. Preserve overlapping copies and
/// avoid repeatedly comparing a long common prefix on dense input.
pub(super) fn prefixes<S: Eq>(lines: &[S]) -> [u8; MAX_LINES] {
    let mut prefix = [0; MAX_LINES];
    let mut matched = 0;
    for (i, line) in lines.iter().enumerate().skip(1) {
        while matched != 0 && *line != lines[matched] {
            matched = prefix[matched - 1] as usize;
        }
        matched += usize::from(*line == lines[matched]);
        prefix[i] = matched as u8;
    }
    prefix
}

/// Jump to the earliest possible start when no prefix is in progress.
/// Close hits switch to a linear scan for a short run of lines.
pub(super) fn starts<'a>(
    body: &'a str,
    finder: &'a Finder<'_>,
    pattern: &'a [String],
    prefix: &'a [u8; MAX_LINES],
    anchor: usize,
    skip: usize,
) -> impl Iterator<Item = usize> + 'a {
    let bytes = body.as_bytes();
    let begin = if skip == 0 {
        0
    } else {
        memchr_iter(b'\n', bytes)
            .nth(skip - 1)
            .map_or(bytes.len(), |i| i + 1)
    };
    let mut at = begin;
    let mut number = skip;
    let mut remaining = 0usize;
    let mut matched = 0;
    std::iter::from_fn(move || {
        while at < bytes.len() {
            if remaining == 0 && matched == 0 {
                let hit = at + finder.find(&bytes[at..])?;
                // No earlier start can put the anchor on a whole line.
                // With nearby hits it costs less to test a run of starts.
                remaining = if hit - at > 256 { 1 } else { 32 };
                if let Some(i) = memrchr_iter(b'\n', &bytes[at..hit]).nth(anchor) {
                    let step = i + 1;
                    number += memchr_iter(b'\n', &bytes[at..at + step]).count();
                    at += step;
                }
            }
            remaining = remaining.saturating_sub(1);
            let start = at;
            at = memchr(b'\n', &bytes[start..]).map_or(bytes.len(), |i| start + i + 1);
            number += 1;
            let line = body[start..at].trim();
            while matched != 0 && pattern[matched] != line {
                matched = prefix[matched - 1] as usize;
            }
            matched += usize::from(pattern[matched] == line);
            if matched == pattern.len() {
                matched = prefix[matched - 1] as usize;
                return Some(number + 1 - pattern.len());
            }
        }
        None
    })
}
