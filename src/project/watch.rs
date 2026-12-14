//! One nonblocking descriptor for a warm inventory. No watcher thread and no
//! persistent index files. Any lost event, watch failure or overflow falls back
//! to a fresh Git scan or a short expiry.
use super::Index;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Monitor {
    #[cfg(target_os = "linux")]
    fd: Option<std::os::fd::OwnedFd>,
}

impl Monitor {
    pub fn fresh(&self, index: &Index) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            use rustix::event::{PollFd, PollFlags, Timespec, poll};
            let mut fds = [PollFd::new(fd, PollFlags::IN)];
            return index.built.elapsed() < Duration::from_secs(30)
                && matches!(poll(&mut fds, Some(&Timespec::default())), Ok(0));
        }
        index.built.elapsed() < Duration::from_secs(3)
    }

    pub fn start(_index: &Index) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            fd: observe(_index).ok(),
        }
    }
}

#[cfg(target_os = "linux")]
fn observe(index: &Index) -> anyhow::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{
        Mode, OFlags,
        inotify::{self, CreateFlags, WatchFlags as W},
        openat,
    };
    use std::{collections::BTreeSet, os::fd::AsRawFd};
    let descriptor = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    let register = |fd| {
        inotify::add_watch(
            &descriptor,
            format!("/proc/self/fd/{fd}"),
            W::ONLYDIR
                | W::CREATE
                | W::DELETE
                | W::DELETE_SELF
                | W::MOVE
                | W::MOVE_SELF
                | W::CLOSE_WRITE,
        )
    };
    register(index.root.as_raw_fd())?;
    // Linked worktrees have a .git file. Never follow pointers outside the
    // requested root. Use the same short expiry as other partial inventories.
    let git = openat(
        &index.root,
        ".git",
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    register(git.as_raw_fd())?;
    let mut seen = BTreeSet::new();
    let mut last = "";
    for path in &index.paths {
        let Some((parent, _)) = path.rsplit_once('/') else {
            continue;
        };
        if parent == last {
            continue;
        }
        last = parent;
        let mut directory = parent;
        loop {
            if !seen.insert(directory) {
                break;
            }
            anyhow::ensure!(seen.len() <= 1024, "watch budget exhausted");
            let file = super::files::open_relative(&index.root, directory, true)?;
            register(file.as_raw_fd())?;
            let Some((next, _)) = directory.rsplit_once('/') else {
                break;
            };
            directory = next;
        }
    }
    Ok(descriptor)
}
