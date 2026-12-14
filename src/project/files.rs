use anyhow::{Result, ensure};
use rustix::fs::{Mode, OFlags, openat};
use std::{fs::File, io::Read, path::Path};

pub const MAX_FILE_BYTES: usize = 512 * 1024;

/// Keep common private files out of tool results even if they were committed.
/// This is defense in depth. A project may still contain secrets in ordinary text.
pub fn visible_path(path: &str) -> bool {
    !path.starts_with('/')
        && !path.contains(['\0', '\\'])
        && path.split('/').all(|part| {
            let folded;
            let p = if part.bytes().any(|b| b.is_ascii_uppercase()) {
                folded = part.to_ascii_lowercase();
                folded.as_str()
            } else {
                part
            };
            !p.is_empty()
                && !p.chars().any(char::is_control)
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
                && ![
                    ".pem", ".key", ".p12", ".pfx", ".kdbx", ".jks", ".sqlite", ".sqlite3", ".db",
                ]
                .iter()
                .any(|suffix| p.ends_with(suffix))
        })
}

/// Resolve each path component through the open parent. A symlink swap between
/// listing and reading cannot redirect the reader outside this directory.
pub(super) fn open_relative(root: &File, path: &str, directory: bool) -> Result<File> {
    ensure!(visible_path(path), "path excluded");
    let mut parent = None;
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        if directory || parts.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        let fd = openat(parent.as_ref().unwrap_or(root), name, flags, Mode::empty())?;
        parent = Some(File::from(fd));
    }
    Ok(parent.expect("validated nonempty path"))
}

pub fn read_text(root: &File, path: &str) -> Result<String> {
    let file = open_relative(root, path, false)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64,
        "not a small regular file"
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_FILE_BYTES && !bytes.contains(&0),
        "binary or oversized file"
    );
    Ok(String::from_utf8(bytes)?)
}

pub fn directory(root: &Path) -> Result<File> {
    Ok(File::from(rustix::fs::open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?))
}
