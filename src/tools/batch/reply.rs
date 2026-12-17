//! Bound a batch by the actual JSON sizes, including repeated positions.
//! A unique MCP page is serialized once. CLI pages stay structured so data
//! such as file names never passes through a second JSON parser.
use crate::tools::output::{Destination, Output};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::json;

const PAGE_BYTES: usize = 48 * 1024;
const BATCH_BYTES: usize = 128 * 1024;

pub(super) struct Page<D: Destination> {
    item: D::Item,
    bytes: usize,
}

impl<D: Destination> Output for Page<D> {
    fn encode(data: impl Serialize) -> Result<Self> {
        #[derive(Serialize)]
        struct Entry<T> {
            result: T,
        }
        let (item, bytes) = D::measure(Entry { result: data })?;
        ensure!(
            bytes <= PAGE_BYTES + r#"{"result":}"#.len(),
            "Result too large. Reduce the limit or call this tool separately."
        );
        Ok(Self { item, bytes })
    }
}

impl<D: Destination> Page<D> {
    pub(super) fn error(error: impl std::fmt::Display) -> Self {
        let (item, bytes) =
            D::measure(json!({"error":error.to_string()})).expect("serializable error message");
        Self { item, bytes }
    }
}

#[derive(Serialize)]
struct Reply<'a, T> {
    results: Vec<&'a T>,
    unique_calls: usize,
    scans_saved: usize,
}

pub(super) fn finish<D: Destination>(
    pages: &[Option<Page<D>>],
    order: &[usize],
    shared: usize,
) -> Result<D> {
    let mut reply = Reply {
        results: Vec::with_capacity(order.len()),
        unique_calls: pages.len(),
        scans_saved: shared,
    };
    let error = Page::<D>::error("Batch response budget reached. Request this item separately.");
    let overhead = crate::tools::output::encoded_len(&reply)? + order.len().saturating_sub(1);
    // Reserve room for one response per caller. Tiny results can still fit
    // after a larger one is replaced by a budget error.
    let rows = order
        .iter()
        .map(|&i| pages[i].as_ref().context("missing batch response"))
        .collect::<Result<Vec<_>>>()?;
    let reserved: usize = rows.iter().map(|row| row.bytes.min(error.bytes)).sum();
    let mut available = BATCH_BYTES
        .checked_sub(overhead + reserved)
        .context("batch metadata exceeds the response budget")?;
    for row in rows {
        let extra = row.bytes.saturating_sub(error.bytes);
        if extra > available {
            reply.results.push(&error.item);
        } else {
            available -= extra;
            reply.results.push(&row.item);
        }
    }
    D::encode(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn caller_keys_are_data_even_when_they_match_a_serializer_marker() {
        let user_key = "$serde_json::private::RawValue";
        let data = json!({(user_key): "literal file hash"});
        let reply: Value = finish(&[Some(Page::encode(&data).unwrap())], &[0], 0).unwrap();
        assert_eq!(reply["results"][0]["result"], data);
    }

    #[test]
    fn response_budget_counts_metadata_repeated_rows_and_errors() {
        let data = "x".repeat(32_745);
        let pages = [Some(Page::encode(&data).unwrap())];
        let reply: Value = finish(&pages, &[0, 0, 0, 0], 3).unwrap();
        assert!(reply.to_string().len() <= BATCH_BYTES);
        let rows = reply["results"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], rows[2]);
        assert_eq!(rows[0]["result"], data);
        assert!(rows[3]["error"].is_string());
        assert_eq!(reply["unique_calls"], 1);
        assert_eq!(reply["scans_saved"], 3);
        assert!(Page::<String>::encode("\"".repeat(PAGE_BYTES / 2)).is_err());
        let pages = [
            Some(Page::encode("a".repeat(42_000)).unwrap()),
            Some(Page::error("\"é\n\\")),
            Some(Page::encode(json!({"n":42})).unwrap()),
        ];
        let text: String = finish(&pages, &[0, 0, 0, 0, 1, 2], 0).unwrap();
        assert!(text.len() <= BATCH_BYTES);
        let decoded: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded["results"][4]["error"], "\"é\n\\");
        assert_eq!(decoded["results"][5]["result"]["n"], 42);
    }
}
