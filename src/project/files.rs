use anyhow::{Result, ensure};
use rustix::fs::{Mode, OFlags, openat};
use std::{fs::File, io::Read, path::Path};

pub(crate) fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub const MAX_FILE_BYTES: usize = 512 * 1024;
pub(super) const EDIT_PREFIX: &str = ".aos-edit-";

/// Keep common private files out of tool results even if they were committed.
/// This is defense in depth. A project may still contain secrets in ordinary text.
pub fn visible_path(path: &str) -> bool {
    path.len() <= 4096
        && !path
            .as_bytes()
            .iter()
            .any(|b| b.is_ascii_control() || *b == b'\\')
        && (path.is_ascii() || !path.chars().any(char::is_control))
        && path.split('/').all(|part| {
            let folded;
            let p = if part.bytes().any(|b| b.is_ascii_uppercase()) {
                folded = part.to_ascii_lowercase();
                folded.as_str()
            } else {
                part
            };
            !p.is_empty()
                && !p.starts_with(EDIT_PREFIX)
                && !matches!(
                    p,
                    "." | ".."
                        | ".git"
                        | ".ssh"
                        | ".gnupg"
                        | ".aws"
                        | ".t3"
                        | ".claude"
                        | ".codex"
                        | ".cache"
                        | ".venv"
                        | "node_modules"
                        | "target"
                        | "dist"
                        | "build"
                        | "coverage"
                        | "__pycache__"
                        | "id_rsa"
                        | "id_ed25519"
                        | "id_ecdsa"
                        | ".npmrc"
                        | ".netrc"
                        | "credentials"
                        | "credentials.json"
                        | "auth.json"
                        | "secrets.json"
                        | "secrets.toml"
                        | "secrets.yaml"
                        | "secrets.yml"
                )
                && !(p.starts_with(".env") && p != ".env.example" && p != ".env.sample")
                && !matches!(
                    p.rsplit_once('.'),
                    Some((
                        _,
                        "pem"
                            | "key"
                            | "p12"
                            | "pfx"
                            | "kdbx"
                            | "jks"
                            | "sqlite"
                            | "sqlite3"
                            | "db"
                    ))
                )
        })
}

/// Keep the entire lookup relative to an open root. Linux resolves the path
/// in one syscall. On older kernels, walk one no-follow descriptor at a time.
/// Never retry a rejected path with different resolution rules.
pub(crate) fn open_relative(root: &File, path: &str, directory: bool) -> Result<File> {
    ensure!(visible_path(path), "path excluded");
    let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    if directory {
        flags |= OFlags::DIRECTORY;
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{ResolveFlags as R, openat2};
        let resolve = R::BENEATH | R::NO_SYMLINKS | R::NO_MAGICLINKS;
        match openat2(root, path, flags, Mode::empty(), resolve) {
            Ok(fd) => return Ok(File::from(fd)),
            Err(rustix::io::Errno::NOSYS) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut parent = None;
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        let mode = if parts.peek().is_some() {
            flags | OFlags::DIRECTORY
        } else {
            flags
        };
        let fd = openat(parent.as_ref().unwrap_or(root), name, mode, Mode::empty())?;
        parent = Some(File::from(fd));
    }
    Ok(parent.expect("validated nonempty path"))
}

pub(crate) fn read_data(root: &File, path: &str, bytes: &mut Vec<u8>) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    bytes.clear();
    let mut file = open_relative(root, path, false)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64,
        "not a small regular file"
    );
    let expected = meta.len() as usize;
    // A single short read normally covers a tiny regular file. Request one
    // extra byte so growth or a short transfer takes the bounded slow path.
    if expected <= 4096 {
        bytes.resize(expected + 1, 0);
        let n = file.read(bytes)?;
        bytes.truncate(n);
        if n == expected {
            return Ok(meta.permissions().mode() & 0o111 != 0);
        }
    }
    bytes.reserve((expected + 1).saturating_sub(bytes.len()));
    file.take((MAX_FILE_BYTES + 1 - bytes.len()) as u64)
        .read_to_end(bytes)?;
    ensure!(bytes.len() <= MAX_FILE_BYTES, "oversized file");
    Ok(meta.permissions().mode() & 0o111 != 0)
}

pub(super) fn read_into(root: &File, path: &str, bytes: &mut Vec<u8>) -> Result<()> {
    read_data(root, path, bytes)?;
    ensure!(memchr::memchr(0, bytes).is_none(), "binary file");
    Ok(())
}

pub fn read_text(root: &File, path: &str) -> Result<String> {
    let mut bytes = Vec::new();
    read_into(root, path, &mut bytes)?;
    Ok(String::from_utf8(bytes)?)
}

pub fn directory(root: &Path) -> Result<File> {
    Ok(File::from(rustix::fs::open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?))
}
