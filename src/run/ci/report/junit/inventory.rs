//! Stable across report ordering, duplicate-aware and independent of elapsed times.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(in crate::run::ci) struct Inventory([u8; 32]);

impl TryFrom<String> for Inventory {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let invalid = "expected a SHA-256 inventory digest";
        if value.len() != 64 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid);
        }
        let mut bytes = [0; 32];
        for (byte, offset) in bytes.iter_mut().zip((0..64).step_by(2)) {
            *byte = u8::from_str_radix(&value[offset..offset + 2], 16).map_err(|_| invalid)?;
        }
        Ok(Self(bytes))
    }
}

impl From<Inventory> for String {
    fn from(value: Inventory) -> Self {
        format!("{:x}", sha2::digest::Output::<Sha256>::from(value.0))
    }
}

pub(super) fn digest(mut items: Vec<[u8; 32]>) -> Inventory {
    items.sort_unstable();
    let mut hash = Sha256::new();
    hash.update(b"agent-os/junit/v1\0");
    for id in items {
        hash.update(id);
    }
    Inventory(hash.finalize().into())
}
