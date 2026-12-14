//! A guarded edit swaps a new temporary file with a known destination, then
//! removes the old file. Linux reports two moves. Accept only the complete
//! same-directory sequence. Missing or interleaved events require a rescan.
use super::super::{Index, files};
use rustix::fs::inotify::{Event, ReadFlags as F, Reader};
use std::os::fd::AsFd;

// At most one coalesced write, two move pairs and deletion of the retired name.
pub(super) const AFTER_CREATE: usize = 6;

pub(super) fn rules(name: &str) -> bool {
    [
        ".git",
        ".gitignore",
        ".gitmodules",
        ".gitattributes",
        "exclude",
    ]
    .iter()
    .any(|rule| name.eq_ignore_ascii_case(rule))
}

pub(super) fn temporary(name: &str) -> bool {
    name.strip_prefix(files::EDIT_PREFIX)
        .is_some_and(|id| id.len() == 36 && uuid::Uuid::try_parse(id).is_ok())
}

fn step<'a>(reader: &'a mut Reader<'_, impl AsFd>, wd: i32, kind: F) -> Option<Event<'a>> {
    let event = reader.next().ok()?;
    (event.wd() == wd && event.events() == kind).then_some(event)
}

pub(super) fn complete(
    reader: &mut Reader<'_, impl AsFd>,
    wd: i32,
    parent: &str,
    temp: &str,
    index: &Index,
) -> Option<()> {
    // Empty replacements can go directly from creation to exchange.
    // Never consume an interleaved write to a different file or directory.
    let mut from = reader.next().ok()?;
    if from.events() == F::MODIFY
        && from.wd() == wd
        && from.file_name()?.to_bytes() == temp.as_bytes()
    {
        from = reader.next().ok()?;
    }
    let first = from.cookie();
    if from.wd() != wd
        || from.events() != F::MOVED_FROM
        || from.file_name()?.to_bytes() != temp.as_bytes()
        || first == 0
    {
        return None;
    }
    let to = step(reader, wd, F::MOVED_TO)?;
    let dest = to.file_name()?.to_str().ok()?;
    if to.cookie() != first || rules(dest) {
        return None;
    }
    let path = if parent.is_empty() {
        dest.to_owned()
    } else {
        format!("{parent}/{dest}")
    };
    let from = step(reader, wd, F::MOVED_FROM)?;
    let second = from.cookie();
    if second == 0
        || second == first
        || path.rsplit('/').next()? != from.file_name()?.to_str().ok()?
    {
        return None;
    }
    let to = step(reader, wd, F::MOVED_TO)?;
    if to.cookie() != second
        || to.file_name()?.to_bytes() != temp.as_bytes()
        || step(reader, wd, F::DELETE)?.file_name()?.to_bytes() != temp.as_bytes()
        || !index.contains(&path)
    {
        return None;
    }
    // Two independent renames can produce the same sequence but leave the
    // old path absent. Verify it relative to the pinned checkout descriptor.
    let file = files::open_relative(&index.root, &path, false).ok()?;
    file.metadata().ok()?.is_file().then_some(())
}
