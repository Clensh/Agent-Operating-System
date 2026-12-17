//! Private content-addressed artifacts. Writers build outside the published
//! tree. A hit is copied into a new inode and verified before any test sees it.
use crate::{
    project::files,
    system::{FileLock, Paths},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions, TryLockError},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};
use tempfile::{Builder, TempDir};

const MIB: u64 = 1 << 20;
const LIMIT: u64 = 64 * MIB;
const MAX_ENTRIES: usize = 256;

pub(super) fn base(paths: &Paths) -> PathBuf {
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| paths.home.join(".cache"))
        .join("agent-os/ci-v1")
}

fn available(path: &Path) -> Result<u64> {
    Ok(crate::system::disk(path)?.1)
}

pub(super) struct Cache {
    dir: PathBuf,
    work: TempDir,
    _lease: FileLock,
}

pub(super) struct Entry {
    path: PathBuf,
    _lock: FileLock,
    pub waited: bool,
}

pub(super) fn storage(path: &Path, root: &Path) -> Result<PathBuf> {
    let parent = path
        .ancestors()
        .find(|p| p.exists())
        .context("no cache parent")?;
    ensure!(
        !path.starts_with(root) && !parent.canonicalize()?.starts_with(root),
        "set XDG_CACHE_HOME outside this checkout"
    );
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    private_dir(path, root, &path.symlink_metadata()?)
}

pub(super) fn private_dir(path: &Path, root: &Path, meta: &fs::Metadata) -> Result<PathBuf> {
    ensure!(
        meta.is_dir()
            && meta.mode() & 0o077 == 0
            && meta.mode() & 0o300 == 0o300
            && meta.uid() == rustix::process::geteuid().as_raw(),
        "expected private CI storage"
    );
    let dir = path.canonicalize()?;
    ensure!(!dir.starts_with(root), "cache redirected into checkout");
    Ok(dir)
}

impl Cache {
    pub fn open(paths: &Paths, root: &Path) -> Result<Self> {
        let dir = storage(&base(paths), root)?;
        ensure!(
            available(&dir)? > 96 * MIB,
            "insufficient disk space for CI artifacts"
        );
        Self::temporary(dir)
    }

    pub fn temporary(dir: PathBuf) -> Result<Self> {
        let work = Builder::new().prefix(".work-").tempdir_in(&dir)?;
        let lease = FileLock::acquire(File::open(work.path())?)?;
        Ok(Self {
            dir,
            work,
            _lease: lease,
        })
    }
    pub fn output(&self, i: usize) -> PathBuf {
        self.work.path().join(i.to_string())
    }
    pub fn sandbox(&self) -> Result<TempDir> {
        Ok(Builder::new()
            .prefix("build-")
            .tempdir_in(self.work.path())?)
    }

    pub async fn entry(&self, key: &str, deadline: Instant) -> Result<Entry> {
        // A bounded collection of lock files avoids creating an inode per
        // historic key or unlinking a lock while another process waits on it.
        let mut lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(self.dir.join(format!(".lock-{}", &key[..2])))?;
        let mut waited = false;
        let mut delay = Duration::from_millis(2);
        let lock = loop {
            match FileLock::attempt(lock) {
                Ok(held) => break held,
                Err((TryLockError::WouldBlock, original)) => {
                    lock = original;
                    let left = deadline
                        .checked_duration_since(Instant::now())
                        .context("waiting for prepared build timed out")?;
                    tokio::time::sleep(delay.min(left)).await;
                    delay = (delay * 2).min(Duration::from_millis(40));
                    waited = true;
                }
                Err((TryLockError::Error(e), _)) => return Err(e.into()),
            }
        };
        Ok(Entry {
            path: self.dir.join(key),
            _lock: lock,
            waited,
        })
    }

    /// Evict oldest artifacts first. Reclaim stale build directories only
    /// after a non-blocking lease check. Never follow symlinks during cleanup.
    pub fn trim(&self) -> Result<()> {
        let guard = File::open(&self.dir)?;
        let Ok(_guard) = FileLock::acquire(guard) else {
            return Ok(());
        };
        let mut items = Vec::new();
        let limit = (available(&self.dir)?.saturating_sub(768 * MIB) / 8).min(512 * MIB);
        for entry in self.dir.read_dir()?.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let modified = entry
                .metadata()?
                .modified()
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if name.starts_with(".work-") || name.starts_with(".publish-") {
                if modified.elapsed().is_ok_and(|d| d.as_secs() > 3600)
                    && let Ok(lock) = File::open(&path)
                    && let Ok(_lease) = FileLock::acquire(lock)
                {
                    let _ = fs::remove_dir_all(path);
                }
            } else if hex(name) {
                let size = stored_size(&path).unwrap_or(LIMIT);
                items.push((modified, path, size));
            }
        }
        items.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        let mut kept = 0;
        for (i, (_, path, size)) in items.into_iter().enumerate() {
            if i >= MAX_ENTRIES || kept + size > limit {
                let _ = fs::remove_dir_all(path);
            } else {
                kept += size;
            }
        }
        Ok(())
    }
}

fn hex(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|c| c.is_ascii_hexdigit())
}
fn stored_size(path: &Path) -> Result<u64> {
    let mut list = path.read_dir()?;
    let item = list.next().context("missing artifact")??;
    let name = item.file_name();
    let name = name.to_str().context("non-utf8 artifact")?;
    ensure!(
        list.next().is_none() && hex(name),
        "invalid artifact directory"
    );
    let meta = item.metadata()?;
    ensure!(meta.is_file(), "invalid artifact file");
    Ok(meta.len())
}

fn stored(path: &Path) -> Result<(String, File)> {
    let dir = files::directory(path)?;
    let mut list = path.read_dir()?;
    let item = list.next().context("missing artifact")??;
    let name = item.file_name().to_string_lossy().into_owned();
    ensure!(
        list.next().is_none() && hex(&name),
        "invalid artifact directory"
    );
    let file = files::open_relative(&dir, &name, false)?;
    Ok((name, file))
}

/// Clone to an independent inode. Never hard-link mutable test data.
pub(super) fn reflink(from: &File, dest: &File) -> bool {
    #[cfg(target_os = "linux")]
    return rustix::fs::ioctl_ficlone(dest, from).is_ok();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (from, dest);
        false
    }
}

pub(super) struct Artifact {
    pub bytes: u64,
    pub hash: String,
    pub cloned: bool,
}

impl Artifact {
    pub fn copy(mut from: File, to: &Path) -> Result<Self> {
        let meta = from.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && (1..=LIMIT).contains(&meta.len()),
            "artifact must be one regular file of 1 byte to 64 MiB"
        );
        let executable = meta.mode() & 0o111 != 0;
        let mut dest = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(to)?;
        let cloned = reflink(&from, &dest);
        let mut digest = Sha256::new();
        digest.update([executable as u8]);
        let mut buf = vec![0u8; 128 * 1024];
        let bytes = if cloned {
            let bytes = dest.metadata()?.len();
            ensure!(bytes == meta.len(), "artifact changed while copying");
            dest.seek(SeekFrom::Start(0))?;
            let mut hashed = 0u64;
            loop {
                let n = match dest.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) => return Err(err.into()),
                };
                hashed += n as u64;
                ensure!(hashed <= bytes, "artifact changed while copying");
                digest.update(&buf[..n]);
            }
            ensure!(hashed == bytes, "artifact changed while copying");
            bytes
        } else {
            let mut written = 0u64;
            loop {
                let n = match from.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) => return Err(err.into()),
                };
                written += n as u64;
                ensure!(written <= meta.len(), "artifact changed while copying");
                digest.update(&buf[..n]);
                dest.write_all(&buf[..n])?;
            }
            ensure!(written == meta.len(), "artifact changed while copying");
            written
        };
        dest.set_permissions(fs::Permissions::from_mode(if executable {
            0o700
        } else {
            0o600
        }))?;
        Ok(Self {
            bytes,
            hash: format!("{:x}", digest.finalize()),
            cloned,
        })
    }
}

impl Entry {
    fn record(&self, artifact: &Artifact) -> String {
        let mut sha = Sha256::new();
        sha.update(self.path.file_name().unwrap().as_encoded_bytes());
        sha.update(artifact.hash.as_bytes());
        format!("{:x}", sha.finalize())
    }

    pub fn restore(&self, to: &Path) -> Option<Artifact> {
        let (expected, source) = stored(&self.path).ok()?;
        if let Ok(artifact) = Artifact::copy(source, to)
            && expected == self.record(&artifact)
        {
            return Some(artifact);
        }
        let _ = fs::remove_file(to);
        None
    }
    pub fn publish(&self, from: &Path, artifact: &Artifact) -> Result<()> {
        let base = self.path.parent().context("missing cache root")?;
        ensure!(
            available(base)? > 768 * MIB + artifact.bytes * 9,
            "insufficient cache headroom"
        );
        let publish = Builder::new().prefix(".publish-").tempdir_in(base)?;
        let copy = Artifact::copy(
            File::open(from)?,
            &publish.path().join(self.record(artifact)),
        )?;
        ensure!(
            copy.hash == artifact.hash,
            "artifact changed before publication"
        );
        if self.path.try_exists()? {
            fs::remove_dir_all(&self.path)?;
        }
        fs::rename(publish.path(), &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test]
async fn a_completed_build_releases_its_key_even_during_another_process_launch() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::temporary(dir.path().to_owned()).unwrap();
    let key = "a".repeat(64);
    let active = cache.entry(&key, Instant::now()).await.unwrap();
    let inherited = active._lock.file().try_clone().unwrap();
    assert!(cache.entry(&key, Instant::now()).await.is_err());
    drop(active);
    let next = cache.entry(&key, Instant::now()).await.unwrap();
    assert!(!next.waited);
    drop(inherited);
    assert!(cache.entry(&key, Instant::now()).await.is_err());
}
