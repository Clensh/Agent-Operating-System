//! Freeze only explicitly declared Git-visible inputs. An edit overlay is
//! validated against the same source hash as the eventual patch publication.
use super::manifest::{Pipeline, Preparation};
use crate::{
    project::{Index, Overlay, files},
    run::Step,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tokio::process::Command;

struct Input {
    data: Vec<u8>,
    original: [u8; 32],
    digest: [u8; 32],
    executable: bool,
}

pub(super) type Identity = (u64, u64, u64, i64, i64);

pub(super) fn file_identity(s: &fs::Metadata) -> Identity {
    (s.dev(), s.ino(), s.len(), s.ctime(), s.ctime_nsec())
}

fn identity(path: &Path) -> io::Result<Identity> {
    Ok(file_identity(&path.metadata()?))
}

struct Compiler {
    exe: PathBuf,
    id: Identity,
    digest: [u8; 32],
}

fn compiler(name: &str, path: &OsString) -> Result<Compiler> {
    let executable = |p: &Path| {
        p.metadata()
            .is_ok_and(|s| s.is_file() && s.mode() & 0o111 != 0)
    };
    let exe = if name.contains('/') {
        ensure!(
            Path::new(name).is_absolute(),
            "prepared programs must use an absolute path or a PATH command"
        );
        PathBuf::from(name)
    } else {
        env::split_paths(path)
            .map(|p| p.join(name))
            .find(|p| executable(p))
            .context("compiler unavailable")?
    };
    ensure!(executable(&exe), "compiler must be an executable file");
    let id = identity(&exe)?;
    ensure!(id.2 <= 512 << 20, "compiler too large to fingerprint");
    type CachedCompiler = (PathBuf, Identity, [u8; 32]);
    static CACHE: OnceLock<Mutex<Vec<CachedCompiler>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(guard) = cache.lock()
        && let Some((_, _, digest)) = guard
            .iter()
            .find(|(p, cached, _)| *p == exe && *cached == id)
    {
        return Ok(Compiler {
            exe,
            id,
            digest: *digest,
        });
    }
    let mut sha = Sha256::new();
    let mut file = File::open(&exe)?;
    let mut buf = vec![0u8; 128 * 1024];
    let mut hashed = 0u64;
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        };
        hashed += n as u64;
        ensure!(hashed <= id.2, "compiler changed during fingerprinting");
        sha.update(&buf[..n]);
    }
    ensure!(
        hashed == id.2 && identity(&exe)? == id,
        "compiler changed during fingerprinting"
    );
    let digest: [u8; 32] = sha.finalize().into();
    if let Ok(mut guard) = cache.lock() {
        if let Some(slot) = guard.iter_mut().find(|(p, _, _)| *p == exe) {
            slot.1 = id;
            slot.2 = digest;
        } else {
            if guard.len() >= 32 {
                guard.remove(0);
            }
            guard.push((exe.clone(), id, digest));
        }
    }
    Ok(Compiler { exe, id, digest })
}

pub(super) struct Snapshot {
    files: BTreeMap<String, Input>,
    tools: BTreeMap<String, Compiler>,
    path: OsString,
    scope: [u8; 32],
}

fn field(sha: &mut Sha256, bytes: &[u8]) {
    sha.update((bytes.len() as u64).to_le_bytes());
    sha.update(bytes);
}

impl Snapshot {
    pub fn capture(root: &Path, pipeline: &Pipeline, mut overlay: Overlay) -> Result<Self> {
        let mut names = BTreeSet::new();
        let path = env::join_paths(
            env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|p| p.is_absolute()),
        )?;
        ensure!(
            !path.is_empty(),
            "need absolute PATH entries for prepared inputs"
        );
        let mut tools = BTreeMap::new();
        for (i, step) in pipeline.plan.steps.iter().enumerate() {
            if let Some(prep) = &pipeline.recipes[i].prepare {
                names.extend(prep.sources.iter().map(String::as_str));
                ensure!(names.len() <= 256, "at most 256 distinct prepared sources");
                let name = &step.argv[0];
                if !tools.contains_key(name) {
                    tools.insert(name.clone(), compiler(name, &path)?);
                }
            }
        }
        let names = names.into_iter().collect::<Vec<_>>();
        let index = Index::for_files(root, &names)?;
        let mut files = BTreeMap::new();
        let mut total = 0;
        for name in names {
            ensure!(
                index.contains(name),
                "prepared source missing from Git inventory"
            );
            let mut data = Vec::new();
            let executable = files::read_data(&index.root, name, &mut data)?;
            let original = Sha256::digest(&data);
            let digest = if let Some((expected, proposed)) = overlay.remove(name) {
                ensure!(
                    format!("{original:x}") == expected,
                    "source changed before preparation"
                );
                data = proposed;
                Sha256::digest(&data)
            } else {
                original
            };
            total += data.len();
            ensure!(total <= 32 << 20, "prepared sources exceed 32 MiB");
            files.insert(
                name.to_owned(),
                Input {
                    data,
                    original: original.into(),
                    digest: digest.into(),
                    executable,
                },
            );
        }
        let mut scope = Sha256::new();
        for value in [
            "agent-os/ci-v1",
            crate::VERSION,
            env::consts::ARCH,
            env::consts::OS,
        ] {
            field(&mut scope, value.as_bytes());
        }
        field(&mut scope, root.as_os_str().as_encoded_bytes());
        let meta = root.metadata()?;
        scope.update(meta.dev().to_le_bytes());
        scope.update(meta.ino().to_le_bytes());
        // OS package upgrades may replace linkers, headers or system libraries
        // without replacing the compiler driver itself.
        field(
            &mut scope,
            format!("{:?}", identity(Path::new("/var/lib/dpkg/status")).ok()).as_bytes(),
        );
        Ok(Self {
            files,
            tools,
            path,
            scope: scope.finalize().into(),
        })
    }

    pub fn unchanged(&self, root: &Path) -> Result<bool> {
        let dir = files::directory(root)?;
        let mut data = Vec::new();
        for (name, input) in &self.files {
            if files::read_data(&dir, name, &mut data)? != input.executable
                || Sha256::digest(&data)[..] != input.original
            {
                return Ok(false);
            }
        }
        Ok(self
            .tools
            .values()
            .all(|tool| identity(&tool.exe).ok() == Some(tool.id)))
    }

    pub fn stage(&self, dir: &Path, prep: &Preparation) -> Result<()> {
        for name in &prep.sources {
            let item = &self.files[name];
            let out = dir.join(name);
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&out, &item.data)?;
            fs::set_permissions(
                out,
                fs::Permissions::from_mode(if item.executable { 0o500 } else { 0o400 }),
            )?;
        }
        for sub in [".home", ".tmp"] {
            fs::create_dir(dir.join(sub))?;
        }
        Ok(())
    }

    pub fn command(&self, step: &Step, prep: &Preparation, threads: usize) -> (String, Command) {
        let tool = &self.tools[&step.argv[0]];
        let mut cmd = Command::new(&tool.exe);
        cmd.env_clear()
            .env("PATH", &self.path)
            .env("CI", "true")
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "1")
            .env("AOS_THREADS", threads.to_string())
            .args(&step.argv[1..]);
        Step::thread_env(&mut cmd, threads);
        let mut sha = Sha256::new();
        sha.update(self.scope);
        sha.update(tool.digest);
        field(&mut sha, tool.exe.as_os_str().as_encoded_bytes());
        field(&mut sha, prep.toolchain.as_bytes());
        sha.update((step.argv.len() as u64).to_le_bytes());
        for arg in &step.argv {
            field(&mut sha, arg.as_bytes());
        }
        for (name, value) in cmd.as_std().get_envs() {
            field(&mut sha, name.as_encoded_bytes());
            field(&mut sha, value.unwrap_or_default().as_encoded_bytes());
        }
        for name in &prep.sources {
            let file = &self.files[name];
            field(&mut sha, name.as_bytes());
            sha.update([file.executable as u8]);
            sha.update(file.digest);
        }
        (format!("{:x}", sha.finalize()), cmd)
    }
}
