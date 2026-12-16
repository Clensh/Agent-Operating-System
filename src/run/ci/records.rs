//! Small, atomically replaced records shared by CI and the console.
use crate::project::files;
use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::{Read, Write},
    path::Path,
};

pub(super) fn read<T: DeserializeOwned>(dir: &Path, name: &str, limit: u64) -> Result<T> {
    let file = files::open_relative(&files::directory(dir)?, name, false)?;
    Ok(serde_json::from_slice(&read_bytes(&file, limit)?)?)
}

pub(super) fn read_bytes(file: &std::fs::File, limit: u64) -> Result<Vec<u8>> {
    let meta = file.metadata()?;
    let size = meta.len();
    ensure!(meta.is_file() && size <= limit, "invalid CI record");
    // JSON's streaming decoder can read one byte per syscall. Bound the
    // allocation up front and reject growth or truncation during the read.
    let mut bytes = Vec::with_capacity(size as usize + 1);
    file.take(size + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == size,
        "CI record changed while reading"
    );
    Ok(bytes)
}

pub(super) fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&bytes)?;
    file.persist(dir.join(name))?;
    Ok(())
}
