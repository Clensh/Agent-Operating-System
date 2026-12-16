//! Substitute only validated argument positions. Commands are never reparsed.
use anyhow::{Context, Result, ensure};

pub(super) fn position(argv: &[String], marker: &str) -> Result<usize> {
    let mut found = None;
    for (index, value) in argv.iter().enumerate().filter(|(_, s)| s.contains(marker)) {
        let valid = value == marker
            || value
                .strip_suffix(marker)
                .and_then(|v| v.strip_suffix('='))
                .and_then(|v| v.strip_prefix("--").or_else(|| v.strip_prefix('-')))
                .is_some_and(|flag| {
                    flag.starts_with(|c: char| c.is_ascii_alphabetic())
                        && flag
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
                });
        ensure!(
            index > 0 && valid && found.is_none(),
            "expected one {marker} argument or -flag={marker} after the program"
        );
        found = Some(index);
    }
    found.with_context(|| format!("expected a {marker} argument after the program"))
}
