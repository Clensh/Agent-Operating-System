//! A read-only mode prevents accidental writes. Separately observe the file
//! and its directory because a test runs as the owner and can chmod, replace
//! or add a sidecar to the input. This is a check for trusted test programs.
use super::{Input, NAME};
use crate::project::files;
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags as W};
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
    pub input: Input,
}

impl Guard {
    /// Acquire both watches before the first consumer can see the path.
    /// No other process needs an inherited descriptor or a special file API.
    pub fn watch(input: Input, bytes: u64) -> Option<Self> {
        let dir = files::directory(input.0.path()).ok()?;
        let file = files::open_relative(&dir, NAME, false).ok()?;
        let events = IDLE
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .or_else(|| inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).ok())?;
        let changes = W::ATTRIB | W::MODIFY | W::CLOSE_WRITE | W::DELETE_SELF | W::MOVE_SELF;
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
        Some(Self {
            events,
            watches,
            input,
        })
    }

    /// Called only after all consumers exit and the last clean check.
    /// Require both detach acknowledgements and a completely empty queue.
    /// A failed or cancelled run drops its descriptor instead.
    pub fn retire(self) -> bool {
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
        let mut buf = [MaybeUninit::uninit(); 512];
        matches!(
            Reader::new(&self.events, &mut buf).next(),
            Err(rustix::io::Errno::AGAIN)
        )
    }
}
