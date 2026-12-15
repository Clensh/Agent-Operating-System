//! A read-only mode prevents accidental writes. Separately observe the file
//! and its directory because a test runs as the owner and can chmod, replace
//! or add a sidecar to the input. This is a check for trusted test programs.
use super::{Input, NAME};
use crate::{
    project::files,
    run::ci::inputs::{Identity, file_identity},
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags as W},
};
use std::{
    fs::File,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    sync::Mutex,
};

// Closing a used inotify instance can block for several milliseconds. Keep
// at most one spare per process, with no watches, events or fixture handles.
static IDLE: Mutex<Option<OwnedFd>> = Mutex::new(None);

pub(super) struct Guard {
    events: OwnedFd,
    watches: [i32; 2],
    initial: Identity,
    pub input: Input,
}

impl Guard {
    /// Acquire both watches before the first consumer can see the path.
    /// No other process needs an inherited descriptor or a special file API.
    pub fn watch(input: Input, bytes: u64) -> Option<(Self, File)> {
        let dir = files::directory(input.0.path()).ok()?;
        let file = files::open_relative(&dir, NAME, false).ok()?;
        let events = IDLE
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .or_else(|| inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).ok())?;
        // A concurrent fork may keep the copy's write descriptor alive
        // until exec. CLOSE_WRITE alone says nothing about a new write.
        let changes = W::ATTRIB | W::MODIFY | W::DELETE_SELF | W::MOVE_SELF;
        let add = |fd: &File, flags| {
            inotify::add_watch(&events, format!("/proc/self/fd/{}", fd.as_raw_fd()), flags).ok()
        };
        let watches = [
            add(&dir, changes | W::ONLYDIR | W::CREATE | W::MOVE | W::DELETE)?,
            add(&file, changes)?,
        ];
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.mode() & 0o7777 != 0o400
            || meta.nlink() != 1
            || meta.len() != bytes
            || input.0.path().read_dir().ok()?.count() != 1
        {
            return None;
        }
        Some((
            Self {
                events,
                watches,
                initial: file_identity(&meta),
                input,
            },
            file,
        ))
    }

    /// Called only after all consumers exit and the last clean check.
    /// Require both detach acknowledgements and a completely empty queue.
    /// A failed or cancelled run drops its descriptor instead.
    pub fn retire(self) -> bool {
        // Recheck the name, inode, size and change time before detaching.
        if !self
            .input
            .path()
            .symlink_metadata()
            .is_ok_and(|meta| file_identity(&meta) == self.initial)
        {
            return false;
        }
        let mut buf = [MaybeUninit::uninit(); 512];
        let mut reader = Reader::new(&self.events, &mut buf);
        for wd in self.watches {
            if inotify::remove_watch(&self.events, wd).is_err()
                || !matches!(reader.next(), Ok(ev) if ev.wd() == wd && ev.events() == ReadFlags::IGNORED)
            {
                return false;
            }
        }
        if !matches!(reader.next(), Err(rustix::io::Errno::AGAIN)) {
            return false;
        }
        if let Ok(mut slot) = IDLE.try_lock()
            && slot.is_none()
        {
            *slot = Some(self.events);
        }
        true
    }

    /// The first notification, including a lost watch or queue overflow,
    /// invalidates the suite. No event parsing or polling thread is needed.
    pub fn unchanged(&self) -> bool {
        // Do not drain a notification here. A copy can check before
        // dispatch does, and both must see the same failure.
        let mut fds = [PollFd::new(&self.events, PollFlags::IN)];
        matches!(poll(&mut fds, Some(&Timespec::default())), Ok(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::Permissions,
        os::unix::fs::{FileExt, PermissionsExt},
        sync::Arc,
    };

    #[test]
    fn closing_an_inherited_writer_is_harmless_but_real_writes_are_not() {
        for write in [false, true] {
            let input = Input(Arc::new(tempfile::tempdir().unwrap()));
            let dest = File::create_new(input.path()).unwrap();
            dest.write_all_at(b"first", 0).unwrap();
            dest.set_permissions(Permissions::from_mode(0o400)).unwrap();
            // A sibling fork can hold a duplicate until exec. The watch
            // may already be active by the time the last writer closes.
            let inherited = dest.try_clone().unwrap();
            drop(dest);
            let (guard, _) = Guard::watch(input, 5).unwrap();
            assert!(guard.unchanged());
            if write {
                inherited.write_all_at(b"other", 0).unwrap();
                inherited.write_all_at(b"first", 0).unwrap();
            }
            drop(inherited);
            assert_eq!(guard.unchanged(), !write);
            // A copy in progress can notice a change before the scheduler.
            // Every check after that must still fail.
            assert_eq!(guard.unchanged(), !write);
            if write {
                assert!(!guard.retire());
            } else {
                assert!(guard.retire());
            }
        }
    }
}
