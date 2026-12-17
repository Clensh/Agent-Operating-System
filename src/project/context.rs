//! Small, bounded context packs. Matches are lexical leads, never claims
//! that a type checker proved a call edge or that a test covers a change.
use super::{Index, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct Context {
    pub path: String,
    pub sha256: String,
    pub lines: usize,
    pub instructions: Vec<String>,
    pub manifests: Vec<String>,
    pub test_candidates: Vec<String>,
    pub declarations: Vec<(usize, String)>,
    pub partial: bool,
}

fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c == '$' || c.is_alphabetic())
}

/// Heuristic for single-line Rust, Python, TypeScript, Go, Ruby and JVM
/// declarations. The text is still returned so the caller can verify it.
pub(super) fn declaration_name(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if ["//", "#", "*", "/*"].iter().any(|p| line.starts_with(p)) {
        return None;
    }
    let mut tokens = line.split_whitespace();
    let kind = tokens.find(|&t| {
        !matches!(
            t,
            "pub"
                | "async"
                | "pub(crate)"
                | "pub(super)"
                | "public"
                | "private"
                | "protected"
                | "export"
                | "default"
                | "declare"
                | "sealed"
                | "abstract"
                | "internal"
                | "open"
                | "final"
                | "override"
                | "inline"
                | "extern"
                | "unsafe"
                | "partial"
        )
    })?;
    if !matches!(
        kind,
        "fn" | "func"
            | "def"
            | "function"
            | "class"
            | "struct"
            | "module"
            | "trait"
            | "interface"
            | "type"
            | "enum"
            | "const"
            | "let"
            | "var"
            | "record"
            | "object"
            | "impl"
            | "mod"
            | "static"
    ) {
        return None;
    }
    let mut name = tokens.next()?;
    if kind == "func" && name.starts_with('(') {
        if !name.ends_with(')') && !tokens.by_ref().any(|t| t.ends_with(')')) {
            return None;
        }
        name = tokens.next()?;
    }
    let name = name
        .split(|c: char| !super::search::word(c))
        .next()
        .unwrap_or_default();
    identifier(name).then_some(name)
}

pub(super) fn declaration(line: &str, needle: &str) -> bool {
    declaration_name(line).is_some_and(|name| name.contains(needle))
}

pub(super) fn test_path(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or("");
    path.contains("/tests/")
        || path.starts_with("tests/")
        || path.contains("/__tests__/")
        || path.starts_with("__tests__/")
        || path.starts_with("test/")
        || path.contains("/test/")
        || file.starts_with("test_")
        || file.contains("_test.")
        || file.contains(".test.")
        || file.contains(".spec.")
        || file.ends_with("Test.java")
}

impl Index {
    pub fn contains(&self, path: &str) -> bool {
        self.paths
            .binary_search_by(|s| s.as_str().cmp(path))
            .is_ok()
    }
    pub fn context(&self, path: &str) -> Result<Context> {
        ensure!(self.contains(path), "file is not in project inventory");
        let text = files::read_text(&self.root, path)?;
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(path);
        let mut info = Context {
            path: path.into(),
            sha256: files::digest(&text),
            lines: text.lines().count(),
            instructions: Vec::new(),
            manifests: Vec::new(),
            test_candidates: Vec::new(),
            declarations: Vec::new(),
            partial: false,
        };
        for parent in Path::new(path).ancestors().skip(1).take(32) {
            for name in [
                "AGENTS.md",
                "AGENTS.override.md",
                "CLAUDE.md",
                "CONTRIBUTING.md",
            ]
            .into_iter()
            .chain(super::index::MANIFESTS.iter().copied())
            {
                let item = parent.join(name).to_string_lossy().to_string();
                if self.contains(&item) {
                    if name.ends_with(".md") {
                        info.instructions.push(item)
                    } else {
                        info.manifests.push(item)
                    }
                }
            }
        }
        for item in self.paths.iter().filter(|s| {
            s.as_str() != path
                && test_path(s)
                && s.rsplit('/').next().is_some_and(|file| file.contains(stem))
        }) {
            if info.test_candidates.len() >= 16 {
                info.partial = true;
                break;
            }
            info.test_candidates.push(item.clone());
        }
        for (i, line) in text.lines().enumerate().filter(|(_, l)| declaration(l, "")) {
            if info.declarations.len() >= 48 {
                info.partial = true;
                break;
            }
            info.declarations
                .push((i + 1, line.trim().chars().take(180).collect()));
        }
        Ok(info)
    }
}
