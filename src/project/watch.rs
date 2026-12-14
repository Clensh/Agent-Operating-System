//! One nonblocking descriptor for a warm inventory. No watcher thread and no
//! persistent index files. Any lost event, watch failure or overflow falls back
//! to a fresh Git scan or a short expiry.
use super::Index;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Monitor {
    #[cfg(target_os = "linux")]
    watches: Option<Watches>,
}

impl Monitor {
    pub fn fresh(&self, index: &Index) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(watches) = &self.watches {
            return index.built.elapsed() < Duration::from_secs(30) && watches.unchanged();
        }
        index.built.elapsed() < Duration::from_secs(3)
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
    git: i32,
}

#[cfg(target_os = "linux")]
impl Watches {
    fn unchanged(&self) -> bool {
        use rustix::fs::inotify::{ReadFlags, Reader};
        use std::mem::MaybeUninit;
        // An ordinary in-place source edit changes no paths. The next search
        // opens the file again. Git metadata and ignore rules can change the
        // inventory without a rename. Rebuild on every other event or error.
        let mut buf = [MaybeUninit::uninit(); 4096];
        let mut reader = Reader::new(&self.descriptor, &mut buf);
        for _ in 0..256 {
            let event = match reader.next() {
                Ok(event) => event,
                Err(rustix::io::Errno::AGAIN) => return true,
                Err(_) => return false,
            };
            if event.events() != ReadFlags::CLOSE_WRITE
                || event.wd() == self.git
                || event.file_name().is_none_or(|n| {
                    matches!(
                        n.to_bytes(),
                        b".gitignore" | b".gitmodules" | b".gitattributes" | b"exclude"
                    )
                })
            {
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
    let metadata = register(git.as_raw_fd())?;
    match openat(
        &git,
        "info",
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    ) {
        Ok(info) => {
            register(info.as_raw_fd())?;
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
            register(file.as_raw_fd())?;
            let Some((next, _)) = directory.rsplit_once('/') else {
                break;
            };
            directory = next;
        }
    }
    Ok(Watches {
        descriptor,
        git: metadata,
    })
}
