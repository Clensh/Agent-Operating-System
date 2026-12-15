//! Reusable input types. Construct a schema only when a client asks for one.
use super::catalog::{self, Tool};
use crate::project::{TRACE_FILES, TRACE_SYMBOLS};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) enum Field {
    Calls,
    Refresh,
    Steps,
    Parallelism,
    TimeoutMs,
    Edits,
    Path,
    ExpectedSha256,
    Limit,
    Offset,
    Area,
    Directory,
    ExpectedInventory,
    TreeCursor,
    File,
    Start,
    End,
    Cursor,
    Query,
    Symbols,
    TraceLimit,
    Depth,
    Ranges,
    ExpectedPatch,
    HunkLimit,
    Scope,
    Base,
    Preflight,
    Tip,
    FirstLine,
    JobId,
    DiagnosticLimit,
    Log,
}

fn file() -> Value {
    json!({"description":"Exact project-relative file path","minLength":1,"type":"string"})
}
fn digest() -> Value {
    json!({"pattern":"^[a-f0-9]{64}$","type":"string"})
}
fn timeout() -> Value {
    json!({"maximum":1200000,"minimum":1,"type":"integer"})
}
fn line() -> Value {
    json!({"maximum":1000000,"minimum":1,"type":"integer"})
}
fn query() -> Value {
    json!({"maxLength":200,"minLength":1,"type":"string"})
}

fn steps() -> Value {
    let label = json!({"type":"string","pattern":"^[a-zA-Z0-9._-]{1,48}$"});
    json!({"type":"array","minItems":1,"maxItems":24,"items":{
        "type":"object","required":["id","argv"],"additionalProperties":false,
        "properties":{
            "id":label,"argv":{"type":"array","minItems":1,"maxItems":256,"items":{"type":"string"}},
            "cwd":{"type":"string"},"after":{"type":"array","items":label},
            "threads":{"type":"integer","minimum":1,"maximum":256},
            "memory_mib":{"type":"integer","minimum":1,"maximum":16777216},
            "cpu_millicores":{"type":"integer","minimum":1,"maximum":1000,
                "description":"Single-threaded I/O estimate. Omit for CPU-bound work."},
            "exclusive":label,"timeout_ms":timeout()
        }
    }})
}

fn edits() -> Value {
    let change = json!({
        "type":"object", "required":["old","new"], "additionalProperties":false,
        "properties":{"old":{"type":"string","minLength":1},"new":{"type":"string"}}
    });
    json!({"type":"array","minItems":1,"maxItems":crate::project::MAX_EDITS,
        "items":{"type":"object","required":["path","expected_sha256","changes"],"additionalProperties":false,
            "properties":{"path":file(),"expected_sha256":digest(),
              "changes":{"type":"array","minItems":1,"maxItems":64,"items":change}}}})
}

impl Field {
    fn property(self) -> (&'static str, Value) {
        match self {
            Self::Calls => (
                "calls",
                json!({
                 "type":"array","minItems":1,"maxItems":super::batch::MAX_CALLS,
                 "items":{"type":"object","properties":{
                    "tool":{"type":"string","maxLength":64},"arguments":{"type":"object"}
                 },"required":["tool"],"additionalProperties":false}
                }),
            ),
            Self::Refresh => (
                "refresh",
                json!({"description":"Rescan filenames immediately after a rename, checkout or edit.","type":"boolean"}),
            ),
            Self::Steps => ("steps", steps()),
            Self::Parallelism => (
                "parallelism",
                json!({"default":2,"maximum":8,"minimum":1,"type":"integer"}),
            ),
            Self::TimeoutMs => ("timeout_ms", timeout()),
            Self::Edits => ("edits", edits()),
            Self::Path => ("path", json!({"type":"string"})),
            Self::ExpectedSha256 => ("expected_sha256", digest()),
            Self::Limit => (
                "limit",
                json!({"default":25,"maximum":80,"minimum":1,"type":"integer"}),
            ),
            Self::Offset => ("offset", json!({"minimum":0,"type":"integer"})),
            Self::Area => (
                "area",
                json!({"type":"string","enum":crate::project::storage::AREAS}),
            ),
            Self::Directory => (
                "directory",
                json!({"description":"Optional project-relative folder. Defaults to the entire inventory.","type":"string"}),
            ),
            Self::ExpectedInventory => ("expected_inventory", digest()),
            Self::TreeCursor => ("cursor", json!({"type":"string"})),
            Self::File => ("path", file()),
            Self::Start => ("start", line()),
            Self::End => ("end", line()),
            Self::Cursor => (
                "cursor",
                json!({"description":"To continue a partial scan, pass next with the same tool, directory and search terms. Restart after edits.","type":"string"}),
            ),
            Self::Query => ("query", query()),
            Self::Symbols => (
                "symbols",
                json!({"type":"array","minItems":1,"maxItems":TRACE_SYMBOLS,"uniqueItems":true,"items":query()}),
            ),
            Self::TraceLimit => (
                "limit",
                json!({"type":"integer","minimum":1,"maximum":TRACE_FILES,"default":12}),
            ),
            Self::Depth => (
                "depth",
                json!({"default":2,"maximum":4,"minimum":1,"type":"integer"}),
            ),
            Self::Ranges => (
                "ranges",
                json!({"type":"array","minItems":1,"maxItems":16,"items":{
                   "type":"object","properties":{"start":line(),"end":line()},"required":["start"],"additionalProperties":false
                }}),
            ),
            Self::ExpectedPatch => ("expected_patch", digest()),
            Self::HunkLimit => ("limit", json!({"maximum":40,"minimum":1,"type":"integer"})),
            Self::Scope => (
                "scope",
                json!({"default":"unstaged","enum":["staged","unstaged"],"type":"string"}),
            ),
            Self::Preflight => ("preflight", json!({"type":"boolean","default":false})),
            Self::Base => ("base", json!({"maxLength":256,"type":"string"})),
            Self::Tip => (
                "tip",
                json!({"default":"HEAD","maxLength":256,"type":"string"}),
            ),
            Self::FirstLine => ("start", json!({"minimum":1,"type":"integer"})),
            Self::JobId => ("job_id", json!({"format":"uuid","type":"string"})),
            Self::DiagnosticLimit => ("limit", json!({"maximum":32,"minimum":1,"type":"integer"})),
            Self::Log => ("log", json!({"maxLength":98304,"type":"string"})),
        }
    }
}

fn describe(tool: &Tool) -> Value {
    let mut props = serde_json::Map::new();
    let mut required = vec![];
    for field in tool.required {
        let (key, value) = field.property();
        props.insert(key.into(), value);
        required.push(key);
    }
    for field in tool.optional {
        let (key, value) = field.property();
        props.insert(key.into(), value);
    }
    let mut schema = json!({
        "name":tool.name,"description":tool.description,
        "annotations":{"readOnlyHint":true,"openWorldHint":false},
        "inputSchema":{"type":"object","required":required,"additionalProperties":false}
    });
    schema["inputSchema"]["properties"] = Value::Object(props);
    schema
}

pub fn definitions() -> Vec<Value> {
    catalog::TOOLS.iter().map(describe).collect()
}

pub fn definition(name: &str) -> Option<Value> {
    catalog::lookup(name).map(describe)
}
