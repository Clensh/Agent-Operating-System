//! Stage and sync every successor before starting. Keep the displaced
//! originals until all exchanges have been verified. A crash can split a
//! patch, so never claim a filesystem transaction across different files.
#[cfg(test)]
mod tests;
use super::{Index, Prepared, files, plain_file, read, same};
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
use std::{
    fs::{File, Permissions},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

struct Stage<'a> {
    change: &'a Prepared<'a>,
    temp: String,
    successor: File,
    exchanged: bool,
    removed: bool,
    retain: bool,
}

impl<'a> Stage<'a> {
    fn create(change: &'a Prepared<'a>) -> Result<Self> {
        ensure!(
            plain_file(&change.original)?,
            "file has extended attributes"
        );
        let temp = format!("{}{}", files::EDIT_PREFIX, uuid::Uuid::new_v4());
        let successor = fs::openat(
            &change.parent,
            &temp,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(0o600),
        )?
        .into();
        let staged = Self {
            change,
            temp,
            successor,
            exchanged: false,
            removed: false,
            retain: false,
        };
        let file = &staged.successor;
        file.try_lock().context("another edit is in progress")?;
        ensure!(plain_file(file)?, "new file inherited extended attributes");
        let dest = file.metadata()?;
        let source = &change.before;
        ensure!(
            source.uid() == dest.uid() && source.gid() == dest.gid(),
            "cannot preserve ownership"
        );
        (&staged.successor).write_all(change.text.as_bytes())?;
        file.set_permissions(Permissions::from_mode(source.mode() & 0o777))?;
        file.sync_all()?;
        Ok(staged)
    }

    fn temporary(&self) -> Result<File> {
        Ok(fs::openat(
            &self.change.parent,
            &self.temp,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )?
        .into())
    }

    fn verify(&self, index: &Index) -> Result<()> {
        let c = self.change;
        let named = files::open_relative(&index.root, &c.edit.path, false)?;
        let other = self.temporary()?;
        let (old, new) = if self.exchanged {
            (other, named)
        } else {
            (named, other)
        };
        let meta = new.metadata()?;
        ensure!(
            same(&c.before, &old.metadata()?)
                && same(&self.successor.metadata()?, &meta)
                && meta.mode() == c.before.mode()
                && meta.nlink() == 1
                && meta.uid() == c.before.uid()
                && meta.gid() == c.before.gid()
                && plain_file(&old)?
                && plain_file(&new)?
                && files::digest(&read(&old)?) == c.edit.expected_sha256
                && read(&new)? == c.text,
            "file changed during edit of {}",
            c.edit.path
        );
        Ok(())
    }

    fn exchange(&mut self, index: &Index) -> Result<()> {
        self.verify(index)?;
        let c = self.change;
        fs::renameat_with(
            &c.parent,
            &self.temp,
            &c.parent,
            c.name,
            RenameFlags::EXCHANGE,
        )?;
        self.exchanged = !self.exchanged;
        self.verify(index)?;
        c.parent.sync_all()?;
        Ok(())
    }

    fn discard(&mut self) -> Result<()> {
        fs::unlinkat(&self.change.parent, &self.temp, AtFlags::empty())?;
        self.removed = true;
        self.change.parent.sync_all()?;
        Ok(())
    }

    fn recovery(&self) -> String {
        format!("{} (sibling {})", self.change.edit.path, self.temp)
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        // Only tidy an unpublished temp if it still names our inode.
        // On any unresolved exchange the displaced file must survive.
        if !self.retain
            && !self.exchanged
            && !self.removed
            && let (Ok(actual), Ok(own)) = (
                self.temporary().and_then(|f| Ok(f.metadata()?)),
                self.successor.metadata(),
            )
            && same(&actual, &own)
        {
            let _ = self.discard();
        }
        let _ = self.successor.unlock();
    }
}

pub(super) fn commit(index: &Index, changes: &[Prepared<'_>]) -> Result<()> {
    let mut stages = changes
        .iter()
        .map(Stage::create)
        .collect::<Result<Vec<_>>>()?;
    for stage in &stages {
        stage.verify(index)?;
    }
    publish(index, &mut stages)
}

fn publish(index: &Index, stages: &mut [Stage<'_>]) -> Result<()> {
    if let Err(cause) = stages.iter_mut().try_for_each(|s| s.exchange(index)) {
        let mut recovery = Vec::new();
        for stage in stages.iter_mut().rev() {
            if stage.exchanged && stage.exchange(index).is_err() {
                stage.retain = true;
                recovery.push(stage.recovery());
            }
        }
        if !recovery.is_empty() {
            bail!(
                "{cause:#}. Incomplete rollback. Review {}",
                recovery.join(", ")
            );
        }
        return Err(cause.context("patch stopped, no replacements left applied"));
    }
    // A conflicting writer after a successful exchange makes the outcome
    // uncertain. Never overwrite their work in an attempt to roll back.
    let mut recovery = Vec::new();
    for stage in stages {
        if stage.verify(index).and_then(|()| stage.discard()).is_err() {
            recovery.push(stage.recovery());
        }
    }
    ensure!(
        recovery.is_empty(),
        "files changed, check cleanup or concurrent edits for {}",
        recovery.join(", ")
    );
    Ok(())
}
