//! MCP stdio transport. Only the launcher's working directory is in scope.
use crate::{
    VERSION,
    tools::{self, Toolset},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json, value::RawValue};
use std::io::{BufRead, Read, Write};
use std::sync::OnceLock;

pub const MAX_REQUEST: u64 = 128 * 1024;
const CURRENT: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(serde::Serialize)]
#[serde(untagged)]
enum Reply {
    Message(Value),
    Catalog {
        jsonrpc: &'static str,
        id: Value,
        result: &'static RawValue,
    },
}

fn server() -> Value {
    json!({"name":"agent-os","version":VERSION})
}

fn complete(result: &mut Value, cache: bool) {
    result["resultType"] = json!("complete");
    result["_meta"]["io.modelcontextprotocol/serverInfo"] = server();
    // Discovery and lists are static for the lifetime of this process.
    // Never invite a client to cache a working-tree response.
    if cache {
        result["ttlMs"] = json!(60_000);
        result["cacheScope"] = json!("private");
    }
}

fn catalog(modern: bool) -> &'static RawValue {
    // Keep only encoded, request-independent bytes. Even repeated calls
    // with an escaped string ID still go through normal frame serialization.
    static CLASSIC: OnceLock<Box<RawValue>> = OnceLock::new();
    static CURRENT: OnceLock<Box<RawValue>> = OnceLock::new();
    let cache = if modern { &CURRENT } else { &CLASSIC };
    cache.get_or_init(|| {
        let mut result = json!({});
        result["tools"] = Value::Array(tools::definitions());
        if modern {
            complete(&mut result, true);
        }
        serde_json::value::to_raw_value(&result).expect("serializable tool definitions")
    })
}

fn dispatch(tools: &mut Toolset, message: Value) -> Option<Reply> {
    let id = message.get("id")?;
    let error = |code, msg: &str| {
        Reply::Message(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}))
    };
    if message["jsonrpc"] != "2.0" {
        return Some(error(-32600, "Invalid request"));
    }
    let params = &message["params"];
    let caps = || json!({"tools":{}});
    let modern = params["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str();
    if let Some(v) = modern
        && v != CURRENT
    {
        return Some(Reply::Message(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32014,"message":"Unsupported protocol version","data":{"supported":[CURRENT,LEGACY[0]],"requested":v}}}),
        ));
    }
    let method = message["method"].as_str()?;
    let mut result = match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or("");
            let version = if LEGACY.contains(&requested) {
                requested
            } else {
                LEGACY[0]
            };
            json!({"protocolVersion":version,"capabilities":caps(),"serverInfo":server(),
                "instructions":"Start with workspace_capabilities. Use batch for independent reads, trace_symbols for related names, change_impact and verification_plan for tests, build_diagnostics for failures. plan_commands and preview_edits only preview work. See aos guide for authorized terminal actions."})
        }
        "server/discover" => json!({"supportedVersions":[CURRENT],"capabilities":caps()}),
        "ping" => json!({}),
        "tools/list" => {
            return Some(Reply::Catalog {
                jsonrpc: "2.0",
                id: id.clone(),
                result: catalog(modern.is_some()),
            });
        }
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Some(error(-32602, "Missing tool name"));
            };
            let empty = json!({});
            let input = match &params["arguments"] {
                Value::Null => &empty,
                args @ Value::Object(_) => args,
                _ => return Some(error(-32602, "Invalid arguments")),
            };
            let (failed, text) = match tools.call_text(name, input) {
                Ok(text) => (false, text),
                Err(e) => (true, e.to_string()),
            };
            let mut answer = json!({"content":[{"type":"text"}],"isError":failed});
            answer["content"][0]["text"] = Value::String(text);
            answer
        }
        _ => return Some(error(-32601, "Method not found")),
    };
    if modern.is_some() || method == "server/discover" {
        complete(&mut result, method == "server/discover");
    }
    let mut reply = json!({"jsonrpc":"2.0","id":id});
    reply["result"] = result;
    Some(Reply::Message(reply))
}

pub fn serve(input: impl BufRead, output: impl Write, tools: &mut Toolset) -> Result<()> {
    transport(input, output, tools, |_, _| Ok(()))
}

/// Sleep in the kernel until input arrives or the current index expires.
/// Use our own buffer so a burst of already-read requests never waits on poll.
pub fn stdio(tools: &mut Toolset) -> Result<()> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::{
        fs::File,
        io::{self, BufReader},
        os::fd::AsFd,
    };
    let reader = BufReader::with_capacity(
        64 * 1024,
        File::from(io::stdin().as_fd().try_clone_to_owned()?),
    );
    transport(reader, io::stdout().lock(), tools, |input, tools| {
        while let Some(remaining) = tools.release_expired() {
            if !input.buffer().is_empty() {
                break;
            }
            let mut fds = [PollFd::new(input.get_ref(), PollFlags::IN)];
            let timeout = Timespec::try_from(remaining)
                .map_err(|_| anyhow::anyhow!("timeout out of range"))?;
            match poll(&mut fds, Some(&timeout)) {
                Err(rustix::io::Errno::INTR) | Ok(0) => continue,
                outcome => {
                    outcome?;
                    break;
                }
            }
        }
        Ok(())
    })
}

fn transport<R: BufRead>(
    mut input: R,
    mut output: impl Write,
    tools: &mut Toolset,
    wait: impl Fn(&R, &mut Toolset) -> Result<()>,
) -> Result<()> {
    let mut buf = Vec::new();
    loop {
        wait(&input, tools)?;
        buf.clear();
        let size = input
            .by_ref()
            .take(MAX_REQUEST + 1)
            .read_until(b'\n', &mut buf)?;
        if size == 0 {
            return Ok(());
        }
        ensure!(size as u64 <= MAX_REQUEST, "request too large");
        let reply = match serde_json::from_slice(&buf) {
            Ok(m) => dispatch(tools, m),
            Err(_) => Some(Reply::Message(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            )),
        };
        if let Some(msg) = reply {
            // Assemble the complete frame in the request's allocation. Avoid
            // thousands of tiny writes to the line-buffered terminal.
            buf.clear();
            serde_json::to_writer(&mut buf, &msg)?;
            buf.push(b'\n');
            output.write_all(&buf)?;
            output.flush()?;
            // A large response should not pin a large buffer between calls.
            if buf.capacity() > MAX_REQUEST as usize {
                buf = Vec::new();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_framed_before_writing() {
        #[derive(Default)]
        struct Frames {
            data: Vec<Vec<u8>>,
            flushes: usize,
        }
        impl Write for Frames {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.data.push(data.to_vec());
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.flushes += 1;
                Ok(())
            }
        }
        let input = br#"{"jsonrpc":"2.0","id":"hello\n\"world","method":"ping"}
{broken}
{"jsonrpc":"2.0","method":"ping"}
{"jsonrpc":"2.0","id":9,"method":"tools/list"}
{"jsonrpc":"2.0","id":"a\n\"b","method":"tools/list"}
"#;
        let mut frames = Frames::default();
        serve(&input[..], &mut frames, &mut Toolset::default()).unwrap();
        assert_eq!(frames.flushes, 4);
        assert_eq!(frames.data.len(), 4);
        let mut result = Vec::new();
        for frame in frames.data {
            assert_eq!(frame.last(), Some(&b'\n'));
            assert!(!frame[..frame.len() - 1].contains(&b'\n'));
            result.push(serde_json::from_slice::<Value>(&frame).unwrap());
        }
        assert_eq!(result[0]["id"], "hello\n\"world");
        assert_eq!(result[1]["error"]["code"], -32700);
        assert_eq!(result[2]["id"], 9);
        assert_eq!(result[3]["id"], "a\n\"b");
        assert_eq!(result[2]["result"], result[3]["result"]);
        assert!(result[2]["result"]["tools"].as_array().unwrap().len() > 1);
    }
}
