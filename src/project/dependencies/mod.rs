//! Bounded lexical dependency hints. Resolve only literal references within
//! this Git inventory. Do not start a build, a language server or a runtime.
mod impact;
pub(super) use impact::Analysis;
pub(crate) use impact::Impact;
mod resolve;
mod syntax;

use super::{Index, files};
use anyhow::Result;
use resolve::Resolver;
use serde::Serialize;
use serde_json::{Value, json};
use syntax::Language;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Form {
    Js,
    Python,
    PythonChild,
    RustMod,
    RustUse,
    Header,
    Direct,
    Ruby,
    Style,
}

#[derive(Serialize)]
struct Link<'a> {
    path: &'a str,
    line: usize,
    kind: Form,
}

#[derive(Default)]
struct Links<'a> {
    found: Vec<Link<'a>>,
    unresolved: usize,
    truncated: bool,
}

fn extract<'a>(index: &'a Index, path: &'a str, body: &str, lang: Language) -> Links<'a> {
    let resolver = Resolver::new(index, path);
    let mut links = Links::default();
    let mut attempts = 0;
    for (n, line) in body.lines().enumerate() {
        if line.len() > 4096 {
            links.truncated = true;
            continue;
        }
        lang.imports(line, |kind, spec| {
            attempts += 1;
            if attempts > 256 {
                return;
            }
            if let Some(target) = spec.and_then(|s| resolver.local(kind, s)) {
                if !links
                    .found
                    .iter()
                    .rev()
                    .take_while(|l| l.line == n + 1)
                    .any(|l| l.path == target)
                {
                    links.found.push(Link {
                        path: target,
                        line: n + 1,
                        kind,
                    });
                }
            } else if kind != Form::PythonChild {
                links.unresolved += 1;
            }
        });
        if attempts > 256 {
            links.truncated = true;
            break;
        }
    }
    links
}

const NOTE: &str = "Static import hints only. Dynamic, aliased, conditional and multiline imports can be missing. Verify the cited lines and run tests.";

impl Index {
    pub(crate) fn dependencies(
        &self,
        path: &str,
        expected: Option<&str>,
        limit: usize,
    ) -> Result<Value> {
        let (body, sha256) = self.verified_text(path, expected)?;
        let language = Language::from_path(path);
        let mut links = language
            .map(|lang| extract(self, path, &body, lang))
            .unwrap_or_default();
        let omitted = links.found.len().saturating_sub(limit);
        links.found.truncate(limit);
        let mut skipped = 0;
        links.found.retain(|link| {
            let ok = files::open_relative(&self.root, link.path, false)
                .is_ok_and(|f| f.metadata().is_ok_and(|m| m.is_file()));
            if !ok {
                skipped += 1;
            }
            ok
        });
        Ok(
            json!({"path":path,"sha256":sha256,"links":links.found,"supported":language.is_some(),
            "unresolved":links.unresolved,"skipped":skipped,"omitted":omitted,
            "partial":language.is_none()||links.truncated||omitted>0||skipped>0||links.unresolved>0,"note":NOTE}),
        )
    }
}
