//! One bounded pass for compiler fingerprints, reflinks and ordinary copies.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};

pub(super) fn hash_exact(
    mut source: impl Read,
    mut dest: impl Write,
    mut remaining: u64,
    hash: &mut Sha256,
) -> Result<()> {
    let mut buffer = vec![0; remaining.clamp(1, 128 * 1024) as usize];
    loop {
        let n = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(n as u64 <= remaining, "file grew during hashing");
        remaining -= n as u64;
        dest.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
    }
    ensure!(remaining == 0, "file shrank during hashing");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct Interrupted<'a>(&'a [u8], bool);
    impl Read for Interrupted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.1 = !self.1;
            if self.1 {
                return Err(ErrorKind::Interrupted.into());
            }
            let width = buf.len().min(211);
            self.0.read(&mut buf[..width])
        }
    }

    #[test]
    fn exact_copy_retries_interruptions_and_rejects_growth_or_truncation() {
        let src = b"abc\0def".repeat(20_000);
        let len = src.len() as u64;
        for expected in [len, len - 1, len + 1] {
            let mut out = Vec::new();
            let mut hash = Sha256::new();
            let result = hash_exact(Interrupted(&src, false), &mut out, expected, &mut hash);
            assert_eq!(result.is_ok(), expected == len);
            assert!(out.len() as u64 <= expected);
            if expected == len {
                assert_eq!(out, src);
                assert_eq!(hash.finalize(), Sha256::digest(&src));
            }
        }
    }
}
