//! Fallback for filesystems without reflinks. Preserve zero-filled holes
//! and inspect a pinned, read-only source at most once.
use crate::run::ci::inputs::{Identity, file_identity};
use anyhow::{Result, ensure};
use std::{
    fs::File,
    ops::Range,
    os::unix::fs::FileExt,
    sync::{Arc, OnceLock},
    time::{Instant, SystemTime},
};

pub(super) struct SeedFile {
    pub file: Arc<File>,
    stamp: (Identity, SystemTime),
    pub bytes: u64,
    repeated_in_ram: bool,
    ranges: OnceLock<Vec<Range<u64>>>,
}

impl SeedFile {
    pub fn new(file: File, bytes: u64, repeated_in_ram: bool) -> Result<Self> {
        let meta = file.metadata()?;
        ensure!(meta.len() == bytes, "fixture size changed");
        Ok(Self {
            stamp: (file_identity(&meta), meta.modified()?),
            file: Arc::new(file),
            bytes,
            repeated_in_ram,
            ranges: OnceLock::new(),
        })
    }

    // Unlinking the producer's file prevents any new opens by name, but
    // a producer can accidentally leave an existing writer open.
    pub fn check(&self) -> Result<()> {
        let meta = self.file.metadata()?;
        ensure!(
            (file_identity(&meta), meta.modified()?) == self.stamp,
            "fixture changed after setup"
        );
        Ok(())
    }

    fn ranges(&self, deadline: Instant) -> &[Range<u64>] {
        self.ranges.get_or_init(|| {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let Some(extents) = self.data_ranges() {
                return extents;
            }
            if self.repeated_in_ram
                && let Some(spans) = super::zeros::data(&self.file, self.bytes, deadline)
            {
                return spans;
            }
            std::iter::once(0..self.bytes).collect()
        })
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn data_ranges(&self) -> Option<Vec<Range<u64>>> {
        use rustix::{
            fs::{SeekFrom, seek},
            io::Errno,
        };
        use std::os::unix::fs::MetadataExt;
        // Block count only gates the probe. It never tells us which bytes
        // are zero. Unsupported or highly fragmented files copy in full.
        if self.bytes < 128 * 1024
            || self.file.metadata().ok()?.blocks().saturating_mul(512) >= self.bytes
        {
            return None;
        }
        let mut spans = Vec::new();
        let mut at = 0;
        while at < self.bytes {
            let begin = match seek(&self.file, SeekFrom::Data(at)) {
                Err(Errno::NXIO) => break,
                other => other.ok()?,
            };
            let end = seek(&self.file, SeekFrom::Hole(begin)).ok()?;
            if begin < at || end <= begin || end > self.bytes || spans.len() >= 512 {
                return None;
            }
            spans.push(begin..end);
            at = end;
        }
        Some(spans)
    }

    /// The caller owns a different, newly created empty file per group.
    /// Always use explicit offsets, including after a partial kernel copy.
    pub fn copy_to(&self, dest: &File, deadline: Instant) -> Result<u64> {
        ensure!(Instant::now() < deadline, "fixture copy timed out");
        let mut skipped = self.bytes;
        let mut buffer = Vec::new();
        #[cfg(target_os = "linux")]
        let mut kernel = true;
        for span in self.ranges(deadline) {
            let mut offset = span.start;
            skipped -= span.end - offset;
            while offset < span.end {
                ensure!(Instant::now() < deadline, "fixture copy timed out");
                let left = (span.end - offset) as usize;
                #[cfg(target_os = "linux")]
                if kernel {
                    use rustix::{fs::copy_file_range, io::Errno};
                    let mut from = offset;
                    let mut to = offset;
                    match copy_file_range(
                        &self.file,
                        Some(&mut from),
                        dest,
                        Some(&mut to),
                        left.min(1024 * 1024),
                    ) {
                        Ok(0) => kernel = false,
                        Ok(n) => {
                            offset += n as u64;
                            continue;
                        }
                        Err(Errno::INTR) => continue,
                        Err(
                            Errno::NOSYS
                            | Errno::OPNOTSUPP
                            | Errno::INVAL
                            | Errno::XDEV
                            | Errno::PERM,
                        ) => kernel = false,
                        Err(error) => return Err(error.into()),
                    }
                }
                let n = left.min(128 * 1024);
                buffer.resize(n, 0);
                self.file.read_exact_at(&mut buffer, offset)?;
                dest.write_all_at(&buffer, offset)?;
                offset += n as u64;
            }
        }
        self.check()?;
        // Preserve the logical length of a trailing hole or a fully sparse file.
        if skipped > 0 {
            dest.set_len(self.bytes)?;
        }
        Ok(skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_late_write_through_an_open_producer_file_invalidates_the_copy() {
        let writer = tempfile::tempfile().unwrap();
        writer.write_all_at(b"first", 0).unwrap();
        // Make the change observable even on filesystems with coarse timestamps.
        writer
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let seed = SeedFile::new(writer.try_clone().unwrap(), 5, true).unwrap();
        let dest = tempfile::tempfile().unwrap();
        writer.write_all_at(b"other", 0).unwrap();
        assert!(
            seed.copy_to(&dest, Instant::now() + Duration::from_secs(2))
                .is_err()
        );
    }

    #[test]
    fn preserve_unwritten_regions_partial_pages_and_independent_writes() {
        let deadline = Instant::now() + Duration::from_secs(10);
        let bytes = 384 * 1024 + 19;
        for starts in [vec![], vec![8191, 200_019], vec![0, bytes - 7]] {
            let file = tempfile::tempfile().unwrap();
            file.set_len(bytes as u64).unwrap();
            let mut expected = vec![0; bytes];
            for start in starts {
                file.write_all_at(b"payload", start as u64).unwrap();
                expected[start..start + 7].copy_from_slice(b"payload");
            }
            let seed = SeedFile::new(file, bytes as u64, true).unwrap();
            let check = || {
                let private = tempfile::tempfile().unwrap();
                let skipped = seed.copy_to(&private, deadline).unwrap();
                assert!(skipped <= bytes as u64);
                assert_eq!(private.metadata().unwrap().len(), bytes as u64);
                let mut actual = vec![0xff; bytes];
                private.read_exact_at(&mut actual, 0).unwrap();
                assert!(actual == expected, "fixture content changed");
                private.write_all_at(b"local", 0).unwrap();
            };
            std::thread::scope(|scope| {
                scope.spawn(check);
                check();
            });
            let private = tempfile::tempfile().unwrap();
            assert!(seed.copy_to(&private, Instant::now()).is_err());
            seed.file.set_len(0).unwrap();
            assert!(seed.copy_to(&private, deadline).is_err());
        }
    }
}
