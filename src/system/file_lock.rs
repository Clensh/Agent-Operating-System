//! A concurrent fork can retain an open file description until exec, even
//! for descriptors marked close-on-exec. Release an exclusive lock when the
//! operation ends so another worker need not wait for that unrelated child.
use std::{
    borrow::Borrow,
    fs::{File, TryLockError},
};

pub(crate) struct FileLock<T: Borrow<File> = File>(T);

impl<T: Borrow<File>> FileLock<T> {
    pub fn acquire(file: T) -> Result<Self, TryLockError> {
        Self::attempt(file).map_err(|(err, _)| err)
    }

    /// Return the original descriptor on contention for callers with a deadline.
    pub fn attempt(file: T) -> Result<Self, (TryLockError, T)> {
        match file.borrow().try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(err) => Err((err, file)),
        }
    }

    pub fn file(&self) -> &File {
        self.0.borrow()
    }
}

impl<T: Borrow<File>> Drop for FileLock<T> {
    fn drop(&mut self) {
        let _ = self.file().unlock();
    }
}
