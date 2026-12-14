//! One nonblocking descriptor for a warm inventory. No watcher thread and no
//! persistent index files. Any lost event, watch failure or overflow falls back
//! to a fresh Git scan or a short expiry.
use super::Index;
use std::time::Duration;

#[cfg(target_os = "linux")]
mod exchange;

#[derive(Default)]
pub(crate) struct Monitor {
    #[cfg(target_os = "linux")]
    watches: Option<Watches>,
}

impl Monitor {
    pub fn lifetime(&self) -> Duration {
        #[cfg(target_os = "linux")]
        if self.watches.is_some() {
            return Duration::from_secs(30);
        }
        Duration::from_secs(3)
    }

    pub fn fresh(&self, index: &Index) -> bool {
        if index.built.elapsed() >= self.lifetime() {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Some(watches) = &self.watches {
            return watches.unchanged(index);
        }
        true
    }

    pub fn start(_index: &Index) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            watches: observe(_index).ok(),
        }
    }
}

#[cfg(target_os = "linux")]
struct Watches {
    descriptor: std::os::fd::OwnedFd,
    // Git metadata has no workspace prefix. Its events always invalidate.
    directories: std::collections::BTreeMap<i32, Option<Box<str>>>,
}

#[cfg(target_os = "linux")]
impl Watches {
    fn unchanged(&self, index: &Index) -> bool {
        use rustix::fs::inotify::{ReadFlags, Reader};
        use std::mem::MaybeUninit;
        // Only accept content changes. The next search reopens each file.
        let mut buf = [MaybeUninit::uninit(); 4096];
        let mut reader = Reader::new(&self.descriptor, &mut buf);
        let mut budget = 256;
        while budget > 0 {
            budget -= 1;
            let event = match reader.next() {
                Ok(event) => event,
                Err(rustix::io::Errno::AGAIN) => return true,
                Err(_) => return false,
            };
            let wd = event.wd();
            let Some(Some(parent)) = self.directories.get(&wd) else {
                return false;
            };
            let Some(name) = event.file_name().and_then(|n| n.to_str().ok()) else {
                return false;
            };
            if matches!(event.events(), ReadFlags::MODIFY | ReadFlags::CLOSE_WRITE)
                && !exchange::rules(name)
            {
                continue;
            }
            if event.events() != ReadFlags::CREATE
                || budget < exchange::AFTER_CREATE
                || !exchange::temporary(name)
            {
                return false;
            }
            budget -= exchange::AFTER_CREATE;
            let temp = name.to_owned();
            if exchange::complete(&mut reader, wd, parent, &temp, index).is_none() {
                return false;
            }
        }
        false
    }
}

#[cfg(target_os = "linux")]
fn observe(index: &Index) -> anyhow::Result<Watches> {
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
                // Git sees a write or truncation immediately. An inherited
                // or duplicated handle can delay CLOSE_WRITE indefinitely.
                | W::MODIFY
                | W::CLOSE_WRITE,
        )
    };
    let mut directories = std::collections::BTreeMap::new();
    directories.insert(
        register(index.root.as_raw_fd())?,
        Some(Box::<str>::from("")),
    );
    // Linked worktrees have a .git file. Never follow pointers outside the
    // requested root. Use the same short expiry as other partial inventories.
    let git = openat(
        &index.root,
        ".git",
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    directories.insert(register(git.as_raw_fd())?, None);
    match openat(
        &git,
        "info",
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    ) {
        Ok(info) => {
            directories.insert(register(info.as_raw_fd())?, None);
        }
        Err(rustix::io::Errno::NOENT) => {}
        Err(e) => return Err(e.into()),
    }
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
            let wd = register(file.as_raw_fd())?;
            anyhow::ensure!(
                directories.insert(wd, Some(directory.into())).is_none(),
                "aliased directory watch"
            );
            let Some((next, _)) = directory.rsplit_once('/') else {
                break;
            };
            directory = next;
        }
    }
    Ok(Watches {
        descriptor,
        directories,
    })
}
