//! Typed results go straight to JSON text for MCP. The CLI keeps structured
//! values. Both paths use the same tool implementation.
use anyhow::Result;
use serde::Serialize;
use serde_json::{
    Value,
    value::{RawValue, to_raw_value},
};

pub(super) trait Output: Sized {
    fn encode(data: impl Serialize) -> Result<Self>;
    fn ready(data: Value) -> Result<Self> {
        Self::encode(data)
    }
}

impl Output for Value {
    fn encode(data: impl Serialize) -> Result<Self> {
        Ok(serde_json::to_value(data)?)
    }
    fn ready(data: Value) -> Result<Self> {
        Ok(data)
    }
}

impl Output for String {
    fn encode(data: impl Serialize) -> Result<Self> {
        Ok(serde_json::to_string(&data)?)
    }
}

/// Batched calls need both the payload and its encoded byte count.
/// Keep only the representation required by the final caller.
pub(super) trait Destination: Output {
    type Item: Serialize + Send;
    fn measure(data: impl Serialize) -> Result<(Self::Item, usize)>;
}

impl Destination for String {
    type Item = Box<RawValue>;
    fn measure(data: impl Serialize) -> Result<(Self::Item, usize)> {
        let item = to_raw_value(&data)?;
        let bytes = item.get().len();
        Ok((item, bytes))
    }
}

pub(super) fn encoded_len(data: &impl Serialize) -> Result<usize> {
    struct ByteCounter(usize);
    impl std::io::Write for ByteCounter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, data)?;
    Ok(counter.0)
}

impl Destination for Value {
    type Item = Value;
    fn measure(data: impl Serialize) -> Result<(Self::Item, usize)> {
        let item = serde_json::to_value(data)?;
        let bytes = encoded_len(&item)?;
        Ok((item, bytes))
    }
}
