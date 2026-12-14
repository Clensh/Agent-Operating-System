//! A guarded replacement of one ordinary text file. Only the local CLI may
//! commit changes. Never evaluate edits as shell, patch or regular expressions.
use super::{
    Index,
    files::{self, MAX_FILE_BYTES},
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata, Permissions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    old: String,
    new: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: String,
    expected_sha256: String,
    changes: Vec<Change>,
}

// A concurrent fork may keep a duplicate descriptor until the next exec.
// Unlock our open file description explicitly, including on rejected edits.
struct EditLock<'a>(&'a File);

impl<'a> EditLock<'a> {
    fn acquire(file: &'a File) -> Result<Self> {
        file.try_lock().context("another edit is in progress")?;
        Ok(Self(file))
    }
}

impl Drop for EditLock<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
#[test]
fn rejected_edit_releases_its_lock_even_if_a_child_inherited_the_descriptor() {
    let temp = tempfile::NamedTempFile::new().unwrap();
    let original = temp.reopen().unwrap();
    let inherited = {
        let _lock = EditLock::acquire(&original).unwrap();
        original.try_clone().unwrap()
    };
    drop(original);
    let retry = temp.reopen().unwrap();
    retry.try_lock().unwrap();
    drop(inherited);
}

fn replace(source: &str, changes: &[Change]) -> Result<(String, Vec<usize>)> {
    ensure!(
        (1..=64).contains(&changes.len()),
        "expected 1–64 replacements"
    );
    let mut ranges = Vec::new();
    for (i, c) in changes.iter().enumerate() {
        ensure!(
            !c.old.is_empty() && c.old != c.new && !c.new.contains('\0'),
            "invalid replacement {}",
            i + 1
        );
        let at = source
            .find(&c.old)
            .with_context(|| format!("replacement {} did not match", i + 1))?;
        // rfind also detects overlapping duplicates, such as aa in aaa.
        ensure!(
            source.rfind(&c.old) == Some(at),
            "replacement {} is ambiguous",
            i + 1
        );
        ranges.push((at, at + c.old.len(), &c.new));
    }
    ranges.sort_unstable_by_key(|r| r.0);
    let mut text = String::with_capacity(source.len());
    let mut lines = Vec::new();
    let (mut cursor, mut line) = (0, 1);
    let breaks = |s: &str| memchr::memchr_iter(b'\n', s.as_bytes()).count();
    for (start, end, new) in ranges {
        ensure!(cursor <= start, "replacements overlap");
        line += breaks(&source[cursor..start]);
        lines.push(line);
        line += breaks(&source[start..end]);
        text.push_str(&source[cursor..start]);
        text.push_str(new);
        cursor = end;
    }
    text.push_str(&source[cursor..]);
    ensure!(
        text.len() <= MAX_FILE_BYTES && text != source,
        "unchanged or oversized result"
    );
    Ok((text, lines))
}

fn read(file: &File) -> Result<String> {
    let mut text = String::new();
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() <= MAX_FILE_BYTES && !text.contains('\0'),
        "expected a small text file"
    );
    Ok(text)
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mode() == b.mode()
        && a.nlink() == b.nlink()
        && a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.modified().ok() == b.modified().ok()
}

fn plain_file(file: &File) -> Result<bool> {
    if fs::flistxattr_query(file)? == 0 {
        return Ok(true);
    }
    // macOS stamps files created by sandboxed tools. The OS assigns its own
    // provenance to the successor. Never copy or replace a provenance value.
    #[cfg(target_os = "macos")]
    {
        let mut names = [0u8; 256];
        let len = fs::flistxattr(file, &mut names[..])?;
        Ok(&names[..len] == b"com.apple.provenance\0")
    }
    #[cfg(not(target_os = "macos"))]
    Ok(false)
}

pub fn edit_file(root: &std::path::Path, input: Value, apply: bool) -> Result<Value> {
    let path = input["path"].as_str().context("path is required")?;
    Index::for_file(root, path)?.edit(input, apply)
}

impl Index {
    pub fn edit(&self, input: Value, apply: bool) -> Result<Value> {
        let edit: Edit = serde_json::from_value(input)?;
        let path = edit.path.as_str();
        ensure!(self.contains(path), "file is not in the project inventory");
        let (dir, name) = match path.rsplit_once('/') {
            Some((parent, name)) => (files::open_relative(&self.root, parent, true)?, name),
            None => (self.root.try_clone()?, path),
        };
        let original = files::open_relative(&dir, name, false)?;
        let _original_lock = apply.then(|| EditLock::acquire(&original)).transpose()?;
        let meta = original.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64 && meta.nlink() == 1,
            "requires a regular source file with one link"
        );
        ensure!(
            meta.mode() & 0o7200 == 0o200,
            "special mode or read-only file"
        );
        let source = read(&original)?;
        ensure!(
            files::digest(&source) == edit.expected_sha256,
            "file changed, refresh file_context"
        );
        let (text, lines) = replace(&source, &edit.changes)?;
        if apply {
            ensure!(plain_file(&original)?, "file has extended attributes");
            let temp = format!("{}{}", files::EDIT_PREFIX, uuid::Uuid::new_v4());
            let file = File::from(fs::openat(
                &dir,
                &temp,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o600),
            )?);
            let publish = || -> Result<EditLock<'_>> {
                let lock = EditLock::acquire(&file)?;
                ensure!(plain_file(&file)?, "new file inherited extended attributes");
                let dest = file.metadata()?;
                ensure!(
                    meta.uid() == dest.uid() && meta.gid() == dest.gid(),
                    "cannot preserve ownership"
                );
                (&file).write_all(text.as_bytes())?;
                file.set_permissions(Permissions::from_mode(meta.mode() & 0o777))?;
                file.sync_all()?;
                let current = files::open_relative(&self.root, path, false)?;
                ensure!(
                    same(&meta, &current.metadata()?) && read(&current)? == source,
                    "file changed during edit"
                );
                fs::renameat_with(&dir, &temp, &dir, name, RenameFlags::EXCHANGE)?;
                Ok(lock)
            };
            let _successor_lock = publish().inspect_err(|_| {
                let _ = fs::unlinkat(&dir, &temp, AtFlags::empty());
            })?;
            // An uncooperative writer may have raced the final check. Keep its
            // displaced bytes for recovery rather than deleting the other edit.
            let check = || -> Result<()> {
                let old = File::from(fs::openat(
                    &dir,
                    &temp,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                    Mode::empty(),
                )?);
                let current = files::open_relative(&self.root, path, false)?;
                ensure!(
                    same(&meta, &old.metadata()?)
                        && read(&old)? == source
                        && same(&file.metadata()?, &current.metadata()?)
                        && read(&current)? == text,
                    "concurrent edit"
                );
                dir.sync_all()?;
                fs::unlinkat(&dir, &temp, AtFlags::empty())?;
                Ok(())
            };
            check().with_context(||format!("review {path} before continuing, displaced file retained as {temp} alongside it"))?;
            dir.sync_all()
                .context("file changed, directory sync failed")?;
        }
        Ok(
            json!({"path":path,"applied":apply,"before_sha256":edit.expected_sha256,
            "after_sha256":files::digest(&text),"original_lines":lines,"bytes":text.len()}),
        )
    }
}
