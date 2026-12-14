//! Walk reverse edges breadth first, so each importer is explained by
//! one shortest observed path. A cycle cannot consume the response budget.
use super::{Index, Language, NOTE, extract, files};
use crate::project::context;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

const MAX_FILES: usize = 4096;
const MAX_EDGES: usize = 16_384;
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(in crate::project) struct Graph<'a> {
    reverse: HashMap<&'a str, Vec<(&'a str, usize)>>,
    pub scanned: usize,
    pub skipped: usize,
    pub unresolved: usize,
    pub truncated: bool,
}

#[derive(serde::Serialize)]
pub(in crate::project) struct Importer<'a> {
    pub path: &'a str,
    pub via: &'a str,
    pub distance: usize,
    pub line: usize,
    pub test_candidate: bool,
}

impl<'a> Graph<'a> {
    pub fn load(index: &'a Index, directory: &str) -> Result<Self> {
        let start = Instant::now();
        let (_, paths) = index.subtree(directory)?;
        let mut reverse = HashMap::<&str, Vec<(&str, usize)>>::new();
        let (mut files_read, mut bytes, mut skipped, mut unresolved, mut edges) = (0, 0, 0, 0, 0);
        let mut partial = false;
        let mut buf = Vec::new();
        for candidate in paths {
            let Some(lang) = Language::from_path(candidate) else {
                continue;
            };
            if files_read >= MAX_FILES
                || edges >= MAX_EDGES
                || bytes >= MAX_BYTES
                || start.elapsed() > Duration::from_millis(350)
            {
                partial = true;
                break;
            }
            files_read += 1;
            let body = files::read_into(&index.root, candidate, &mut buf)
                .and_then(|_| Ok(std::str::from_utf8(&buf)?));
            bytes += buf.len();
            let Ok(body) = body else {
                skipped += 1;
                continue;
            };
            let links = extract(index, candidate, body, lang);
            partial |= links.truncated;
            unresolved += links.unresolved;
            for link in links.found {
                if edges == MAX_EDGES {
                    partial = true;
                    break;
                }
                reverse
                    .entry(link.path)
                    .or_default()
                    .push((candidate, link.line));
                edges += 1;
            }
        }

        Ok(Self {
            reverse,
            scanned: files_read,
            skipped,
            unresolved,
            truncated: partial,
        })
    }

    pub fn walk<'b>(
        &'b self,
        seeds: impl IntoIterator<Item = &'b str>,
        depth: usize,
        mut visit: impl FnMut(Importer<'b>),
    ) {
        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();
        for path in seeds {
            if visited.insert(path) {
                queue.push_back((path, 0));
            }
        }
        while let Some((via, distance)) = queue.pop_front() {
            let Some(parents) = self.reverse.get(via) else {
                continue;
            };
            for &(path, line) in parents {
                if !visited.insert(path) {
                    continue;
                }
                let distance = distance + 1;
                visit(Importer {
                    path,
                    line,
                    via,
                    distance,
                    test_candidate: context::test_path(path),
                });
                if distance < depth {
                    queue.push_back((path, distance));
                }
            }
        }
    }

    pub fn incomplete(&self) -> bool {
        self.truncated || self.skipped > 0 || self.unresolved > 0
    }
}

impl Index {
    pub(crate) fn impact(
        &self,
        path: &str,
        directory: &str,
        depth: usize,
        limit: usize,
        expected: Option<&str>,
    ) -> Result<Value> {
        ensure!((1..=4).contains(&depth), "depth must be 1–4");
        let (target, sha256) = self.verified_text(path, expected)?;
        let graph = Graph::load(self, directory)?;
        let mut importers = vec![];
        let mut tests = vec![];
        let mut omitted = 0;
        graph.walk([path], depth, |hit| {
            if importers.len() < limit {
                if hit.test_candidate {
                    tests.push(hit.path);
                }
                importers.push(hit);
            } else {
                omitted += 1;
            }
        });
        ensure!(
            files::read_text(&self.root, path)? == target,
            "target changed during analysis"
        );
        Ok(
            json!({"path":path,"sha256":sha256,"directory":directory,"depth":depth,
            "importers":importers,"test_candidates":tests,"scanned":graph.scanned,
            "supported_source":Language::from_path(path).is_some(),
            "skipped":graph.skipped,"unresolved":graph.unresolved,"omitted":omitted,
            "partial":graph.incomplete()||omitted>0||Language::from_path(path).is_none(),"truncated":graph.truncated||omitted>0,"note":NOTE}),
        )
    }
}
