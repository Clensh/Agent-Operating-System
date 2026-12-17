//! Count regular-file storage below fixed output roots. Never return child
//! names or open file contents. A measurement is not a deletion policy.
use super::{Index, files};
use anyhow::{Result, ensure};
use foldhash::{HashSet, HashSetExt};
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    ffi::CStr,
    fs::File,
    time::{Duration, Instant},
};

pub(crate) const AREAS: &[&str] = &[
    "target",
    "node_modules",
    ".venv",
    "build",
    "dist",
    ".build",
    ".cache",
    ".gradle",
    ".next",
    ".zig-cache",
    "zig-out",
    "coverage",
    "__pycache__",
    ".git",
];
const AREA_CSTRS: &[(&str, &CStr)] = &[
    ("target", c"target"),
    ("node_modules", c"node_modules"),
    (".venv", c".venv"),
    ("build", c"build"),
    ("dist", c"dist"),
    (".build", c".build"),
    (".cache", c".cache"),
    (".gradle", c".gradle"),
    (".next", c".next"),
    (".zig-cache", c".zig-cache"),
    ("zig-out", c"zig-out"),
    ("coverage", c"coverage"),
    ("__pycache__", c"__pycache__"),
    (".git", c".git"),
];
const MAX_DEPTH: usize = 24;
const MAX_ENTRIES: usize = 32_768;

#[derive(Default, Serialize)]
struct Usage {
    area: &'static str,
    files: usize,
    logical_bytes: u64,
    allocated_bytes: u64,
    repeated_links: usize,
    skipped: usize,
    incomplete: bool,
}

struct Budget {
    device: fs::Dev,
    seen: HashSet<u64>,
    entries: usize,
    until: Instant,
}

fn open_dir(parent: &File, name: &CStr, device: fs::Dev) -> rustix::io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    #[cfg(target_os = "linux")]
    {
        use fs::ResolveFlags as R;
        match fs::openat2(
            parent,
            name,
            flags,
            Mode::empty(),
            R::NO_XDEV | R::BENEATH | R::NO_SYMLINKS | R::NO_MAGICLINKS,
        ) {
            Ok(fd) => return Ok(fd.into()),
            Err(rustix::io::Errno::NOSYS) => {}
            Err(e) => return Err(e),
        }
    }
    let dir = fs::openat(parent, name, flags, Mode::empty())?;
    if fs::fstat(&dir)?.st_dev != device {
        return Err(rustix::io::Errno::XDEV);
    }
    Ok(dir.into())
}

impl Budget {
    fn walk(&mut self, dir: File, depth: usize, usage: &mut Usage) -> rustix::io::Result<()> {
        for entry in Dir::read_from(&dir)? {
            let item = entry?;
            let name = item.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            if self.entries == MAX_ENTRIES
                || (self.entries & 63 == 0 && Instant::now() >= self.until)
            {
                usage.incomplete = true;
                break;
            }
            self.entries += 1;
            match item.file_type() {
                FileType::Directory => {
                    if depth == MAX_DEPTH
                        || open_dir(&dir, name, self.device)
                            .and_then(|d| self.walk(d, depth + 1, usage))
                            .is_err()
                    {
                        usage.incomplete = true;
                        usage.skipped += 1;
                    }
                    continue;
                }
                FileType::RegularFile | FileType::Unknown => {}
                _ => {
                    usage.skipped += 1;
                    continue;
                }
            }
            let info = match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) if stat.st_dev == self.device => stat,
                _ => {
                    usage.incomplete = true;
                    usage.skipped += 1;
                    continue;
                }
            };
            match FileType::from_raw_mode(info.st_mode) {
                FileType::RegularFile => {
                    if info.st_nlink > 1 && !self.seen.insert(info.st_ino) {
                        usage.repeated_links += 1;
                        continue;
                    }
                    usage.files += 1;
                    usage.logical_bytes = usage
                        .logical_bytes
                        .saturating_add(info.st_size.max(0) as u64);
                    let allocated = (info.st_blocks.max(0) as u64).saturating_mul(512);
                    usage.allocated_bytes = usage.allocated_bytes.saturating_add(allocated);
                }
                FileType::Directory => {
                    if depth == MAX_DEPTH
                        || open_dir(&dir, name, self.device)
                            .and_then(|d| self.walk(d, depth + 1, usage))
                            .is_err()
                    {
                        usage.incomplete = true;
                        usage.skipped += 1;
                    }
                }
                _ => usage.skipped += 1,
            }
        }
        Ok(())
    }
}

impl Index {
    pub(crate) fn storage(&self, directory: &str, area: Option<&str>) -> Result<Value> {
        ensure!(
            area.is_none_or(|a| AREAS.contains(&a)),
            "unknown output area"
        );
        let (prefix, _) = self.subtree(directory)?;
        let parent = match prefix.strip_suffix('/') {
            Some(path) => files::open_relative(&self.root, path, true)?,
            None => self.root.try_clone()?,
        };
        let mut budget = Budget {
            device: fs::fstat(&parent)?.st_dev,
            seen: HashSet::new(),
            entries: 0,
            until: Instant::now() + Duration::from_millis(250),
        };
        let mut usage = vec![];
        for &(name, fixed) in AREA_CSTRS
            .iter()
            .filter(|&&(name, _)| area.is_none_or(|a| name == a))
        {
            let mut row = Usage {
                area: name,
                ..Usage::default()
            };
            match open_dir(&parent, fixed, budget.device) {
                Ok(dir) => {
                    if budget.walk(dir, 1, &mut row).is_err() {
                        row.incomplete = true;
                        row.skipped += 1;
                    }
                }
                Err(rustix::io::Errno::NOENT) => continue,
                Err(_) => {
                    row.incomplete = true;
                    row.skipped += 1;
                }
            }
            usage.push(row);
        }
        usage.sort_by_key(|row| std::cmp::Reverse(row.allocated_bytes));
        Ok(json!({
            "directory": directory, "areas":usage, "entries": budget.entries,
            "partial":usage.iter().any(|row| row.incomplete),
            "note":"Regular files in known output directories only. Links and special files are skipped. Hard links count once per request. Shared blocks, snapshots and compression affect recoverable space. No files are removed."
        }))
    }
}
