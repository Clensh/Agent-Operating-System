//! Walk reverse edges breadth first, so each importer is explained by
//! one shortest observed path. A cycle cannot consume the response budget.
use super::{Index, Language, NOTE, extract, files};
use crate::project::context;
use anyhow::{Result, ensure};
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    thread,
    time::{Duration, Instant},
};

const MAX_FILES: usize = 4096;
const MAX_EDGES: usize = 16_384;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const BATCH: usize = 64;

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

enum Parsed<'a> {
    Skipped(usize),
    Ok {
        candidate: &'a str,
        bytes: usize,
        found: Vec<(&'a str, usize)>,
        unresolved: usize,
        truncated: bool,
    },
}

fn parse_chunk<'a>(index: &'a Index, chunk: &[(&'a str, Language)]) -> Vec<Parsed<'a>> {
    let mut out = Vec::with_capacity(chunk.len());
    let mut buf = Vec::new();
    for &(candidate, lang) in chunk {
        let body = files::read_into(&index.root, candidate, &mut buf)
            .and_then(|_| Ok(std::str::from_utf8(&buf)?));
        let len = buf.len();
        let Ok(body) = body else {
            out.push(Parsed::Skipped(len));
            continue;
        };
        let links = extract(index, candidate, body, lang);
        out.push(Parsed::Ok {
            candidate,
            bytes: len,
            found: links
                .found
                .into_iter()
                .map(|link| (link.path, link.line))
                .collect(),
            unresolved: links.unresolved,
            truncated: links.truncated,
        });
    }
    out
}

impl<'a> Graph<'a> {
    pub fn load(index: &'a Index, directory: &str) -> Result<Self> {
        let start = Instant::now();
        let (_, paths) = index.subtree(directory)?;
        let mut reverse = HashMap::<&str, Vec<(&str, usize)>>::new();
        let (mut files_read, mut bytes, mut skipped, mut unresolved, mut edges) = (0, 0, 0, 0, 0);
        let mut partial = false;
        let candidates: Vec<(&'a str, Language)> = paths
            .iter()
            .filter_map(|p| Language::from_path(p).map(|lang| (p.as_str(), lang)))
            .collect();
        let workers = if candidates.len() >= BATCH {
            crate::system::Budget::local().read_parallelism.max(1)
        } else {
            1
        };
        let mut offset = 0;
        'batches: while offset < candidates.len() {
            if files_read >= MAX_FILES
                || edges >= MAX_EDGES
                || bytes >= MAX_BYTES
                || start.elapsed() > Duration::from_millis(350)
            {
                partial = true;
                break;
            }
            let remaining = (MAX_FILES - files_read).min(candidates.len() - offset);
            let span = remaining.min(BATCH * workers);
            let slice = &candidates[offset..offset + span];
            offset += span;
            let results: Vec<Parsed<'a>> = if workers == 1 || slice.len() < 16 {
                parse_chunk(index, slice)
            } else {
                let chunk_size = slice.len().div_ceil(workers);
                thread::scope(|scope| {
                    let handles: Vec<_> = slice
                        .chunks(chunk_size)
                        .map(|chunk| scope.spawn(move || parse_chunk(index, chunk)))
                        .collect();
                    let mut merged = Vec::with_capacity(slice.len());
                    for handle in handles {
                        merged.extend(handle.join().unwrap_or_default());
                    }
                    merged
                })
            };
            for (idx, item) in results.into_iter().enumerate() {
                if files_read >= MAX_FILES
                    || edges >= MAX_EDGES
                    || bytes >= MAX_BYTES
                    || (idx & 31 == 0 && start.elapsed() > Duration::from_millis(350))
                {
                    partial = true;
                    break 'batches;
                }
                files_read += 1;
                match item {
                    Parsed::Skipped(len) => {
                        bytes += len;
                        skipped += 1;
                    }
                    Parsed::Ok {
                        candidate,
                        bytes: len,
                        found,
                        unresolved: missing,
                        truncated,
                    } => {
                        bytes += len;
                        partial |= truncated;
                        unresolved += missing;
                        for (target, line) in found {
                            if edges == MAX_EDGES {
                                partial = true;
                                break;
                            }
                            reverse.entry(target).or_default().push((candidate, line));
                            edges += 1;
                        }
                    }
                }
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
