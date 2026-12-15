//! Wake queue readers after a commit. No job ID, state or data crosses
//! this boundary. A reader must still check its own database connection.
use crate::system::FileLock;
use anyhow::{Context, Result, ensure};
use rustix::fs::OFlags;
use std::{
    fs::File,
    io,
    os::{
        fd::OwnedFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    time::{Instant, sleep_until},
};

const LEASE: &str = "worker.lock";

pub(super) fn acquire(run: &Path) -> Result<FileLock> {
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(run.join(LEASE))?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "invalid worker lease");
    FileLock::acquire(file).context("another worker is active")
}

pub(super) fn signal(lease: &FileLock) {
    // Change the already locked inode, never a path supplied by a client.
    if cfg!(target_os = "linux") {
        let _ = lease.file().set_modified(SystemTime::now());
    }
}

#[cfg(target_os = "linux")]
pub(super) fn listen(run: &Path) -> Option<OwnedFd> {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags as W};
    let path = run.join(LEASE);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).ok()?;
    inotify::add_watch(
        &fd,
        path,
        W::ATTRIB | W::MODIFY | W::MOVE_SELF | W::DELETE_SELF | W::DONT_FOLLOW,
    )
    .ok()?;
    Some(fd)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn listen(_: &Path) -> Option<OwnedFd> {
    None
}

#[cfg(target_os = "linux")]
fn consume(fd: &OwnedFd) -> io::Result<()> {
    use rustix::fs::inotify::{ReadFlags as R, Reader};
    // Drain one bounded batch. Even a coalesced or lost event only means
    // "reread". If the inode went away, let the feed attach to its successor.
    let mut buffer = [std::mem::MaybeUninit::uninit(); 512];
    let mut reader = Reader::new(fd, &mut buffer);
    loop {
        let flags = reader.next()?.events();
        if flags.intersects(R::MOVE_SELF | R::DELETE_SELF | R::IGNORED) {
            return Err(io::Error::other("worker lease replaced"));
        }
        if reader.is_buffer_empty() {
            return Ok(());
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn consume(_: &OwnedFd) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) fn pause(watch: &mut Option<OwnedFd>, duration: Duration) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let Some(fd) = watch else {
        return std::thread::sleep(duration);
    };
    let Ok(timeout) = Timespec::try_from(duration) else {
        return;
    };
    let mut events = [PollFd::new(fd, PollFlags::IN)];
    match poll(&mut events, Some(&timeout)) {
        Ok(0) => {}
        Ok(_) if consume(fd).is_ok() => {}
        _ => *watch = None,
    }
}

/// One optional descriptor for the whole live console. Bound refreshes
/// during bursts without delaying the first completion after a quiet spell.
#[derive(Default)]
pub(crate) struct Feed {
    watch: Option<AsyncFd<OwnedFd>>,
    after: Option<Instant>,
}

impl Feed {
    pub fn connect(&mut self, run: &Path) {
        if self.watch.is_none() {
            self.watch = listen(run).and_then(crate::system::readable);
        }
    }

    pub async fn changed(&mut self) {
        let Some(watch) = &self.watch else {
            return std::future::pending().await;
        };
        if let Some(after) = self.after
            && after > Instant::now()
        {
            sleep_until(after).await;
        }
        if watch.async_io(Interest::READABLE, consume).await.is_err() {
            self.watch = None;
        }
        self.after = Some(Instant::now() + Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn worker_lease_does_not_modify_another_file_or_replace_a_running_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tmp.path().join("input");
        fs::write(&other, b"preserve").unwrap();
        let path = tmp.path().join("worker.lock");
        symlink(&other, &path).unwrap();
        assert!(acquire(tmp.path()).is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert!(acquire(tmp.path()).is_err());
        fs::remove_file(&path).unwrap();
        let held = acquire(tmp.path()).unwrap();
        assert!(acquire(tmp.path()).is_err());
        // A concurrent process launch can inherit this open file description
        // between fork and exec. Model that interval with a duplicated fd.
        let inherited = held.file().try_clone().unwrap();
        drop(held);
        let successor = acquire(tmp.path()).unwrap();
        drop(inherited);
        assert!(acquire(tmp.path()).is_err());
        drop(successor);
        assert_eq!(fs::read(other).unwrap(), b"preserve");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn concurrent_observers_notice_a_commit_and_never_own_the_lease() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(listen(tmp.path()).is_none());
        let worker = acquire(tmp.path()).unwrap();
        let terminal = listen(tmp.path()).unwrap();
        let mut feed = Feed::default();
        feed.connect(tmp.path());
        assert_eq!(
            consume(&terminal).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        signal(&worker);
        signal(&worker);
        tokio::time::timeout(Duration::from_secs(2), feed.changed())
            .await
            .unwrap();
        consume(&terminal).unwrap();
        drop(worker);
        let fresh = acquire(tmp.path()).unwrap();
        signal(&fresh);
        tokio::time::timeout(Duration::from_secs(2), feed.changed())
            .await
            .unwrap();
        consume(&terminal).unwrap();
        drop(fresh);
        fs::remove_file(tmp.path().join(LEASE)).unwrap();
        tokio::time::timeout(Duration::from_secs(2), feed.changed())
            .await
            .unwrap();
        assert!(feed.watch.is_none());
        assert!(consume(&terminal).is_err());
    }
}
