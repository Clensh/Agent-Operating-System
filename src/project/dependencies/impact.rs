//! Walk reverse edges breadth first, so each importer is explained by
//! one shortest observed path. A cycle cannot consume the response budget.
use super::{Index, Language, NOTE, extract, files};
use crate::project::context;
use anyhow::{Result, ensure};
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_FILES: usize = 4096;
const MAX_EDGES: usize = 16_384;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const BATCH: usize = 24;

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

fn parse<'a>(
    index: &'a Index,
    (path, lang, file): (&str, Language, usize),
    buf: &mut Vec<u8>,
) -> (usize, Option<Cow<'a, super::Links>>) {
    let links = files::read_into(&index.root, path, buf)
        .ok()
        .and_then(|()| std::str::from_utf8(buf).ok())
        .map(|body| {
            let read = || extract(index, path, body, lang);
            match &index.imports {
                Some(cache) => cache.check(index.paths.len(), file, body, read),
                None => Cow::Owned(read()),
            }
        });
    (buf.len(), links)
}

impl<'a> Graph<'a> {
    pub fn load(index: &'a Index, directory: &str) -> Result<Self> {
        let start = Instant::now();
        let (_, paths) = index.subtree(directory)?;
        let mut reverse = HashMap::<&str, Vec<(&str, usize)>>::new();
        let (mut files_read, mut bytes, mut skipped, mut unresolved, mut edges) = (0, 0, 0, 0, 0);
        let mut partial = false;
        // One lookahead detects a truncated graph without materializing
        // every supported path in a large workspace.
        // Use the inventory ordinal even when a query starts below the root.
        let base = paths
            .first()
            .map_or(0, |p| index.paths.partition_point(|s| s < p));
        let candidates: Vec<_> = paths
            .iter()
            .enumerate()
            .filter_map(|(i, p)| Language::from_path(p).map(|lang| (p.as_str(), lang, base + i)))
            .take(MAX_FILES + 1)
            .collect();
        let workers = if candidates.len() >= 128 {
            crate::project::prefetch::lanes(false)
        } else {
            1
        };
        let expired = || start.elapsed() > Duration::from_millis(350);
        let mut scratch = Vec::new();
        crate::project::prefetch::chunks(
            &candidates,
            BATCH,
            workers,
            |items, buf| {
                let mut work = Vec::with_capacity(items.len());
                let mut read = 0;
                for &item in items {
                    if read >= 256 << 10 || expired() {
                        break;
                    }
                    let row = parse(index, item, buf);
                    read += row.0;
                    work.push(row);
                }
                work
            },
            |_, items, block| {
                let mut ready = block.into_iter().flatten();
                for &item in items {
                    if files_read >= MAX_FILES
                        || edges >= MAX_EDGES
                        || bytes >= MAX_BYTES
                        || expired()
                    {
                        partial = true;
                        return Ok(false);
                    }
                    let (size, links) = ready
                        .next()
                        .unwrap_or_else(|| parse(index, item, &mut scratch));
                    files_read += 1;
                    bytes += size;
                    let Some(links) = links else {
                        skipped += 1;
                        continue;
                    };
                    partial |= links.truncated;
                    unresolved += links.unresolved;
                    for link in &links.found {
                        if edges == MAX_EDGES {
                            partial = true;
                            break;
                        }
                        reverse
                            .entry(index.paths[link.file].as_str())
                            .or_default()
                            .push((item.0, link.line));
                        edges += 1;
                    }
                }
                Ok(true)
            },
        )?;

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

/// Keep each requested file and its original guard independent. A batch
/// walks one fresh graph per directory, even when individual parses match.
pub(crate) struct Impact<'p> {
    path: &'p str,
    depth: usize,
    limit: usize,
    target: String,
    sha256: String,
}

pub(crate) struct Analysis<'a> {
    index: &'a Index,
    pub(in crate::project) graph: Graph<'a>,
    directory: &'a str,
}

impl Index {
    pub(crate) fn prepare_impact<'p>(
        &self,
        path: &'p str,
        depth: usize,
        limit: usize,
        expected: Option<&str>,
    ) -> Result<Impact<'p>> {
        ensure!((1..=4).contains(&depth), "depth must be 1–4");
        let (target, sha256) = self.verified_text(path, expected)?;
        Ok(Impact {
            path,
            depth,
            limit,
            target,
            sha256,
        })
    }

    pub(crate) fn analysis<'a>(&'a self, directory: &'a str) -> Result<Analysis<'a>> {
        Ok(Analysis {
            index: self,
            graph: Graph::load(self, directory)?,
            directory,
        })
    }
}

impl Analysis<'_> {
    pub(crate) fn report(&self, request: Impact<'_>) -> Result<Value> {
        let Impact {
            path,
            depth,
            limit,
            target,
            sha256,
        } = request;
        let graph = &self.graph;
        let directory = self.directory;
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
            files::read_text(&self.index.root, path)? == target,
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
