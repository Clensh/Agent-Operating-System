//! Parse already-authorized source bytes. Never let a language indexer follow
//! a project path, load local options, or act on an unbounded stdin stream.
use super::{Index, context, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize)]
struct Symbol {
    name: String,
    line: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<u64>,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

#[cfg(target_os = "linux")]
fn tags(path: &str, text: &str) -> Result<Vec<Symbol>> {
    use rustix::fs::{MemfdFlags, memfd_create};
    use std::{
        fs::File,
        io::{Seek, Write},
        process::Command,
        time::Duration,
    };
    let mut input = File::from(memfd_create("aos-source", MemfdFlags::CLOEXEC)?);
    let name = path.rsplit('/').next().unwrap();
    // An empty request can be interpreted as a request to open a filename.
    if text.is_empty() {
        return Ok(Vec::new());
    }
    writeln!(
        input,
        "{}",
        json!({"command":"generate-tags","filename":name,"size":text.len()})
    )?;
    input.write_all(text.as_bytes())?;
    input.rewind()?;
    let mut parser = Command::new("/usr/bin/ctags");
    parser
        .args([
            "--options=NONE",
            "--_interactive=sandbox",
            "--fields=+ne",
            "--excmd=number",
        ])
        .env_clear()
        .env("LANG", "C.UTF-8")
        .current_dir("/");
    let (status, bytes) = super::process::capture_input(
        &mut parser,
        input.into(),
        2 * 1024 * 1024,
        Duration::from_secs(2),
    )?;
    ensure!(status.success(), "parser failed");
    let mut completed = false;
    let mut symbols = Vec::new();
    for line in bytes.split(|&v| v == b'\n').filter(|l| !l.is_empty()) {
        let v: Value = serde_json::from_slice(line)?;
        let string = |key: &str| {
            v[key]
                .as_str()
                .map(|s| s.chars().take(180).collect::<String>())
        };
        match v["_type"].as_str() {
            Some("tag") if v["line"].as_u64().is_some() && v["name"].is_string() => {
                symbols.push(Symbol {
                    name: string("name").unwrap(),
                    line: v["line"].as_u64().unwrap(),
                    end: v["end"].as_u64(),
                    kind: string("kind").unwrap_or_default(),
                    scope: string("scope"),
                });
            }
            Some("completed") => completed = true,
            Some("error") => anyhow::bail!("parser error"),
            _ => {}
        }
    }
    ensure!(completed, "incomplete parser response");
    symbols.sort_by_key(|s| s.line);
    Ok(symbols)
}

#[cfg(not(target_os = "linux"))]
fn tags(_path: &str, _text: &str) -> Result<Vec<Symbol>> {
    Ok(Vec::new())
}

impl Index {
    pub fn outline(
        &self,
        path: &str,
        offset: usize,
        limit: usize,
        expected: Option<&str>,
    ) -> Result<Value> {
        ensure!(self.contains(path), "file is not in project inventory");
        let text = files::read_text(&self.root, path)?;
        let sha = files::digest(&text);
        ensure!(
            offset == 0 || expected.is_some(),
            "continued outlines require expected_sha256"
        );
        ensure!(
            expected.is_none_or(|s| s == sha),
            "file changed, refresh the outline"
        );
        let parsed = tags(path, &text).ok().filter(|v| !v.is_empty());
        let parser = if parsed.is_some() {
            "universal-ctags"
        } else {
            "lexical"
        };
        let symbols = parsed.unwrap_or_else(|| {
            text.lines()
                .enumerate()
                .filter_map(|(i, line)| {
                    Some(Symbol {
                        name: context::declaration_name(line)?.chars().take(180).collect(),
                        line: i as u64 + 1,
                        end: None,
                        kind: "candidate".into(),
                        scope: None,
                    })
                })
                .collect()
        });
        ensure!(offset <= symbols.len(), "invalid outline offset");
        let end = (offset + limit.clamp(1, 80)).min(symbols.len());
        Ok(
            json!({"path":path,"sha256":sha,"parser":parser,"symbols":&symbols[offset..end],
            "next":(end<symbols.len()).then_some(end)}),
        )
    }
}
