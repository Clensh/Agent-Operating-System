//! Plan exact, SHA-pinned edits against original bytes. Only the terminal
//! can apply a plan. Never interpret replacements as shell or regex syntax.
mod stage;
use super::{
    Index,
    files::{self, MAX_FILE_BYTES},
};
use anyhow::{Context, Result, ensure};
use rustix::fs;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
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

pub(crate) const MAX_EDITS: usize = 12;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    edits: Vec<Edit>,
}

pub fn edit_file(root: &Path, input: Value, apply: bool) -> Result<Value> {
    let path = input["path"].as_str().context("path is required")?;
    Index::for_file(root, path)?.edit(input, apply)
}

pub fn patch(root: &Path, input: Value, apply: bool) -> Result<Value> {
    let Patch { edits } = serde_json::from_value(input)?;
    let (index, changes) = prepare_patch(root, &edits)?;
    publish(&index, &changes, apply)?;
    let files = changes
        .iter()
        .map(|change| change.receipt(apply))
        .collect::<Vec<_>>();
    Ok(json!({"applied":apply,"files":files,
        "note":"Checks all targets before changing any. Each replacement is atomic. Other processes can observe intermediate states. Inspect the worktree after an interruption."}))
}

/// Validate exactly as patch application would, but transfer the proposed bytes
/// to the disposable build snapshot without acquiring any publication locks.
pub(crate) type Overlay = std::collections::BTreeMap<String, (String, Vec<u8>)>;

pub(crate) fn proposed(root: &Path, input: Value) -> Result<Overlay> {
    let Patch { edits } = serde_json::from_value(input)?;
    let (_, changes) = prepare_patch(root, &edits)?;
    Ok(changes
        .into_iter()
        .map(|c| {
            (
                c.edit.path.clone(),
                (c.edit.expected_sha256.clone(), c.text.into_bytes()),
            )
        })
        .collect())
}

fn prepare_patch<'a>(root: &Path, edits: &'a [Edit]) -> Result<(Index, Vec<Prepared<'a>>)> {
    ensure!(
        (1..=MAX_EDITS).contains(&edits.len()),
        "expected 1–{MAX_EDITS} files"
    );
    let mut paths = Vec::new();
    for edit in edits {
        let path = edit.path.as_str();
        ensure!(files::visible_path(path), "path excluded");
        ensure!(!paths.contains(&path), "duplicate path");
        paths.push(path);
    }
    let index = Index::for_files(root, &paths)?;
    let changes = edits
        .iter()
        .map(|edit| {
            index
                .prepare(edit)
                .with_context(|| format!("cannot prepare {}", edit.path))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((index, changes))
}

struct Prepared<'a> {
    edit: &'a Edit,
    parent: File,
    name: &'a str,
    original: File,
    before: Metadata,
    text: String,
    lines: Vec<usize>,
}

impl Prepared<'_> {
    fn receipt(&self, applied: bool) -> Value {
        json!({"path":self.edit.path,"applied":applied,"before_sha256":self.edit.expected_sha256,
        "after_sha256":files::digest(&self.text),"original_lines":self.lines,"bytes":self.text.len()})
    }
}

fn publish(index: &Index, changes: &[Prepared<'_>], apply: bool) -> Result<()> {
    if !apply {
        return Ok(());
    }
    let _locks = changes
        .iter()
        .map(|c| EditLock::acquire(&c.original))
        .collect::<Result<Vec<_>>>()?;
    stage::commit(index, changes)
}

impl Index {
    pub fn edit(&self, input: Value, apply: bool) -> Result<Value> {
        let edit: Edit = serde_json::from_value(input)?;
        let change = self.prepare(&edit)?;
        publish(self, std::slice::from_ref(&change), apply)?;
        Ok(change.receipt(apply))
    }

    fn prepare<'a>(&self, edit: &'a Edit) -> Result<Prepared<'a>> {
        let path = edit.path.as_str();
        ensure!(self.contains(path), "file is not in the project inventory");
        let (parent, name) = match path.rsplit_once('/') {
            Some((parent, name)) => (files::open_relative(&self.root, parent, true)?, name),
            None => (self.root.try_clone()?, path),
        };
        let original = files::open_relative(&parent, name, false)?;
        let before = original.metadata()?;
        ensure!(
            before.is_file() && before.len() <= MAX_FILE_BYTES as u64 && before.nlink() == 1,
            "requires a regular source file with one link"
        );
        ensure!(
            before.mode() & 0o7200 == 0o200,
            "special mode or read-only file"
        );
        let source = read(&original)?;
        ensure!(
            files::digest(&source) == edit.expected_sha256,
            "file changed, refresh file_context"
        );
        let (text, lines) = replace(&source, &edit.changes)?;
        Ok(Prepared {
            edit,
            parent,
            name,
            original,
            before,
            text,
            lines,
        })
    }
}
