//! Parse locations only. A log is untrusted and may contain terminal escapes,
//! absolute paths outside this project, environment values or arbitrary prose.
use std::borrow::Cow;

pub(super) fn clean(raw: &str) -> Cow<'_, str> {
    if !raw.contains('\x1b') {
        return Cow::Borrowed(raw);
    }
    let mut clean = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.next_if_eq(&'[').is_some() {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        } else if !c.is_control() {
            clean.push(c);
        }
    }
    Cow::Owned(clean)
}

fn number(s: &str) -> Option<(usize, &str)> {
    let end = s.bytes().take_while(u8::is_ascii_digit).count();
    let n: usize = s[..end].parse().ok()?;
    (n > 0 && n <= 1_000_000).then_some((n, &s[end..]))
}

fn path_prefix(prefix: &str) -> &str {
    let path = prefix
        .strip_prefix("-->")
        .or_else(|| prefix.strip_prefix(":::"))
        .unwrap_or(prefix)
        .trim_start();
    let path = path.rsplit_once(" at ").map_or(path, |(_, p)| p);
    let path = path.strip_prefix("at ").unwrap_or(path).trim_start();
    path.rsplit_once(" (")
        .or_else(|| path.rsplit_once(":["))
        .map_or(path, |(_, p)| p)
}

pub(super) struct Location<'a> {
    pub path: &'a str,
    pub line: usize,
    pub column: Option<usize>,
    pub style: &'static str,
}

pub(super) fn parse(text: &str) -> Option<Location<'_>> {
    if let Some(frame) = text.strip_prefix("File \"") {
        let (path, rest) = frame.split_once("\", line ")?;
        let (line, _) = number(rest)?;
        return Some(Location {
            path,
            line,
            column: None,
            style: "frame",
        });
    }
    for (offset, delimiter) in text.match_indices([':', '(']) {
        let Some((line, rest)) = number(&text[offset + 1..]) else {
            continue;
        };
        let prefix = &text[..offset];
        let column = rest
            .strip_prefix(if delimiter == "(" { ',' } else { ':' })
            .and_then(number)
            .map(|p| p.0);
        if delimiter == "(" && !rest.contains(')') {
            continue;
        }
        if delimiter == ":" && !rest.is_empty() && !rest.starts_with([':', ')', ',', ' ']) {
            continue;
        }
        return Some(Location {
            path: path_prefix(prefix),
            line,
            column,
            style: "location",
        });
    }
    None
}

pub(super) fn severity(text: &str) -> Option<&'static str> {
    let s = if text.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(text.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    for (severity, colon, space) in [
        ("error", ": error:", ": error "),
        ("warning", ": warning:", ": warning "),
        ("note", ": note:", ": note "),
        ("help", ": help:", ": help "),
    ] {
        let first = s.starts_with(severity) && s[severity.len()..].starts_with([':', '[', ' ']);
        if first || s.contains(colon) || s.contains(space) {
            return Some(severity);
        }
    }
    None
}
