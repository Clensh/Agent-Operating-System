//! Small, kernel-generated counter files often report zero length.
//! Avoid stat and repeated small reads on every scheduling decision.
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

/// Pressure, memory and CPU reports may span several pages. Never treat a
/// prefix as a complete report, even when the kernel returns a short read.
pub(super) fn report(path: impl AsRef<Path>) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut data = Vec::with_capacity(4096);
    file.by_ref().take(4096).read_to_end(&mut data)?;
    if data.len() == 4096 {
        file.read_to_end(&mut data)?;
    }
    String::from_utf8(data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Only for single-line controllers such as cpu.max and pids.current.
/// The final newline tells us the whole value fit on the stack.
pub(super) fn value<T>(path: impl AsRef<Path>, parse: impl FnOnce(&str) -> Option<T>) -> Option<T> {
    parse_value(File::open(path).ok()?, parse)
}

fn parse_value<T>(mut file: impl Read, parse: impl FnOnce(&str) -> Option<T>) -> Option<T> {
    let mut buf = [0; 96];
    let n = loop {
        match file.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => break result.ok()?,
        }
    };
    let prefix = std::str::from_utf8(&buf[..n]).ok()?;
    if prefix.ends_with('\n') {
        return parse(prefix.trim());
    }
    let mut data = String::from(prefix);
    file.read_to_string(&mut data).ok()?;
    parse(data.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::ErrorKind};

    #[test]
    fn read_through_short_and_interrupted_controller_reads_and_long_reports() {
        struct Interrupted(bool);
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                if std::mem::take(&mut self.0) {
                    Err(ErrorKind::Interrupted.into())
                } else {
                    Ok(0)
                }
            }
        }
        let controller = Interrupted(true).chain(&b"42"[..]).chain(&b"70\n"[..]);
        assert_eq!(
            parse_value(controller, |n| n.parse::<u64>().ok()),
            Some(4270)
        );

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("memory.stat");
        let text = format!("{}file_writeback 512\n", "anon 2\n".repeat(900));
        fs::write(&path, &text).unwrap();
        assert_eq!(report(&path).unwrap(), text);
        fs::write(&path, "anon 1\n").unwrap();
        assert_eq!(report(&path).unwrap(), "anon 1\n");
    }
}
