//! One coalescing, data-free request to the root-owned update service.
//! The caller can neither change the channel nor force activation.
use super::Paths;
use serde_json::Value;
use std::{fs, io, os::unix::fs::MetadataExt};

const REQUEST: &str = "update.requested";

impl Paths {
    /// Full native package versions are fetched on demand, outside the live feed.
    pub fn update_details(&self) -> io::Result<Value> {
        let mut status = self.update_status()?;
        if let Ok(bytes) = fs::read(self.config.join("development.json"))
            && let Ok(profile) = serde_json::from_slice::<Value>(&bytes)
            && profile["sequence"].is_u64()
            && profile["sequence"] == status["sequence"]
        {
            status["packages"] = profile;
        }
        Ok(status)
    }

    pub fn update_status(&self) -> io::Result<Value> {
        let bytes = fs::read(self.config.join("update.json"))?;
        let mut data: Value = serde_json::from_slice(&bytes)?;
        let status = data.as_object_mut().ok_or(io::ErrorKind::InvalidData)?;
        status.insert("requested".into(), Value::Bool(self.update_requested()));
        Ok(data)
    }

    fn update_requested(&self) -> bool {
        fs::symlink_metadata(self.run.join(REQUEST))
            .is_ok_and(|m| m.is_file() && m.len() == 0 && m.nlink() == 1)
    }

    pub fn request_update(&self) -> io::Result<bool> {
        if self.draining() {
            return Err(io::Error::other("maintenance pending"));
        }
        let path = self.run.join(REQUEST);
        match fs::File::create_new(path) {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && self.update_requested() => {
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }
}
