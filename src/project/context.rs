//! Small, bounded context packs. Matches are lexical leads, never claims
//! that a type checker proved a call edge or that a test covers a change.
use super::{Index, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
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
pub(super) fn declaration(line: &str, needle: &str) -> bool {
    let line = line.trim_start();
    if ["//", "#", "*", "/*"].iter().any(|p| line.starts_with(p)) {
        return false;
    }
    const KINDS: &[&str] = &[
        "fn",
        "func",
        "def",
        "function",
        "class",
        "struct",
        "module",
        "trait",
        "interface",
        "type",
        "enum",
        "const",
        "let",
        "var",
        "record",
        "object",
        "impl",
        "mod",
        "static",
    ];
    const MODS: &[&str] = &[
        "pub",
        "async",
        "pub(crate)",
        "pub(super)",
        "public",
        "private",
        "protected",
        "export",
        "default",
        "declare",
        "sealed",
        "abstract",
        "internal",
        "open",
        "final",
        "override",
        "inline",
        "extern",
        "unsafe",
        "partial",
    ];
    let mut tokens = line.split_whitespace();
    let Some(kind) = tokens.find(|t| !MODS.contains(t)) else {
        return false;
    };
    if !KINDS.contains(&kind) {
        return false;
    }
    let Some(mut name) = tokens.next() else {
        return false;
    };
    if kind == "func" && name.starts_with('(') {
        if !name.ends_with(')') && !tokens.by_ref().any(|t| t.ends_with(')')) {
            return false;
        }
        let Some(n) = tokens.next() else { return false };
        name = n;
    }
    let name = name
        .split(|c: char| !(c == '_' || c == '$' || c.is_alphanumeric()))
        .next()
        .unwrap_or_default();
    identifier(name) && name.contains(needle)
}

fn is_test(path: &str, stem: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or("");
    file.contains(stem)
        && (path.contains("/tests/")
            || path.starts_with("tests/")
            || path.contains("/__tests__/")
            || file.starts_with("test_")
            || file.contains("_test.")
            || file.contains(".test.")
            || file.contains(".spec.")
            || file.ends_with("Test.java"))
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
            sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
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
                "CLAUDE.md",
                "CONTRIBUTING.md",
                "Cargo.toml",
                "package.json",
                "pyproject.toml",
                "go.mod",
                "Makefile",
                "pom.xml",
                "build.gradle",
                "CMakeLists.txt",
            ] {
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
        for item in self
            .paths
            .iter()
            .filter(|s| s.as_str() != path && is_test(s, stem))
        {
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
