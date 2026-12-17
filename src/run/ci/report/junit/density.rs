//! Bound duplicate attribute checks before allocating a DOM. XML validity
//! stays with roxmltree. Equals signs inside a log or a parameter are data.
use memchr::{memchr, memchr_iter, memchr3, memchr3_iter, memmem};

const PER_TAG: usize = 1024;
const TOTAL: usize = 300_000;
const NAMESPACES: usize = 1024;

pub(super) fn allowed(mut data: &[u8]) -> bool {
    // Every attribute requires '=' and at least four bytes. Most reports
    // are provably within both limits without looking inside any tag.
    // Long text nodes (such as >4 KiB <system-out> logs) still stay on the
    // fast path whenever the opening tag closes without quotes inside the cap.
    let mut previous = 0;
    if memchr_iter(b'=', data).count() <= TOTAL
        && memmem::find_iter(data, b"xmlns").nth(NAMESPACES).is_none()
        && memchr_iter(b'<', data).chain([data.len()]).all(|end| {
            let start = previous;
            previous = end;
            let width = end - start;
            if width <= 4 * PER_TAG {
                return true;
            }
            if data.get(start) != Some(&b'<') {
                return true;
            }
            let prefix = &data[start + 1..end.min(start + 1 + 4 * PER_TAG)];
            matches!(memchr3(b'\'', b'"', b'>', prefix), Some(i) if prefix[i] == b'>')
        })
    {
        return true;
    }

    let mut total = 0;
    let mut bindings = 0;
    while let Some(open) = memchr(b'<', data) {
        data = &data[open + 1..];
        let skip = match data {
            [b'!', b'-', b'-', ..] => Some((3, b"-->".as_slice())),
            [b'?', ..] => Some((1, b"?>".as_slice())),
            s if s.starts_with(b"![CDATA[") => Some((8, b"]]>".as_slice())),
            [b'!', ..] => return false,
            _ => None,
        };
        if let Some((offset, end)) = skip {
            let Some(i) = memmem::find(&data[offset..], end) else {
                return false;
            };
            data = &data[offset + i + end.len()..];
            continue;
        }

        // Every attribute value opens exactly one pair of quotes. Do not
        // mistake a '>' or the other kind of quote inside it for markup.
        let mut quote = None;
        let mut count = 0;
        let mut start = 0;
        let mut closed = false;
        for i in memchr3_iter(b'\'', b'"', b'>', data) {
            let ch = data[i];
            if let Some(q) = quote {
                if ch == q {
                    start = i + 1;
                    quote = None;
                }
            } else if ch == b'>' {
                data = &data[i + 1..];
                closed = true;
                break;
            } else {
                count += 1;
                total += 1;
                // Each declaration can make the parser copy names from its
                // ancestors. Count names outside values, comments and logs.
                let head = data[start..i].trim_ascii_end();
                let attr = head
                    .strip_suffix(b"=")
                    .unwrap_or(head)
                    .trim_ascii_end()
                    .rsplit(u8::is_ascii_whitespace)
                    .next()
                    .unwrap_or_default();
                if attr == b"xmlns" || attr.starts_with(b"xmlns:") {
                    bindings += 1;
                }
                if count > PER_TAG || total > TOTAL || bindings > NAMESPACES {
                    return false;
                }
                quote = Some(ch);
            }
        }
        if !closed {
            return false;
        }
    }
    true
}
