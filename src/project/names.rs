use super::Hits;
use anyhow::Result;
use std::{collections::BinaryHeap, time::Instant};

/// Packed, lowercased search text. A newline cannot occur in an indexed name
/// or a query. A single SIMD substring scan therefore suffices, without an
/// allocation per path or a permanent inverted index for every trigram.
pub(super) struct Names {
    text: String,
    pub(super) signature: String,
    offsets: Vec<(u32, u32)>,
}

impl Names {
    pub fn new(paths: &[String]) -> Self {
        let bytes: usize = paths.iter().map(|p| p.len() + 1).sum();
        let mut text = String::with_capacity(bytes);
        let mut offsets = Vec::with_capacity(paths.len() + 1);
        for path in paths {
            let basename = path.rfind('/').map_or(0, |i| i + 1);
            offsets.push((text.len() as u32, (text.len() + basename) as u32));
            text.push_str(path);
            text.push('\n');
        }
        offsets.push((text.len() as u32, text.len() as u32));
        // The original, sorted paths are delimited unambiguously here.
        // Include case-only renames and never hash excluded filenames.
        let signature = super::files::digest(&text);
        text.make_ascii_lowercase();
        Self {
            text,
            offsets,
            signature,
        }
    }

    pub fn search(&self, paths: &[String], query: &str, limit: usize) -> Result<Hits<String>> {
        super::search::validate(query)?;
        let start = Instant::now();
        let query = query.to_ascii_lowercase();
        let needle = memchr::memmem::Finder::new(query.as_bytes());
        let limit = limit.clamp(1, 100);
        let mut top = BinaryHeap::with_capacity(limit + 1);
        let mut truncated = false;
        let mut i = 0;
        let mut next = 0;
        let bytes = self.text.as_bytes();
        while let Some(found) = needle.find(&bytes[next..]) {
            let at = next + found;
            // Advance linearly on dense matches and binary-search larger gaps.
            if i + 8 < paths.len() && self.offsets[i + 8].0 as usize <= at {
                i += self.offsets[i..].partition_point(|&(n, _)| n as usize <= at) - 1;
            } else {
                while self.offsets[i + 1].0 as usize <= at {
                    i += 1;
                }
            }
            let (path, name) = self.offsets[i];
            let end = self.offsets[i + 1].0 as usize - 1;
            let file = &bytes[name as usize..end];
            let prefix = file.starts_with(query.as_bytes());
            let common = prefix.then(|| &bytes[path as usize..name as usize + query.len()]);
            let in_name = prefix || at >= name as usize || needle.find(file).is_some();
            let position = at - path as usize;
            // Many source trees have whole families with one basename prefix.
            // Compare that prefix once per sibling, skipping repeated substring
            // scans. A nested directory with the same prefix ends the run.
            loop {
                next = self.offsets[i + 1].0 as usize;
                let size = next - 1 - self.offsets[i].0 as usize;
                let exact = common.is_some_and(|p| p.len() == size);
                let rank = (!exact, !prefix, !in_name, position, size, i);
                if top.len() < limit {
                    top.push(rank);
                } else {
                    truncated = true;
                    if rank < *top.peek().unwrap() {
                        *top.peek_mut().unwrap() = rank;
                    }
                }
                let Some(shared) = common else { break };
                let (begin, basename) = self.offsets[i + 1];
                if basename - begin != name - path || !bytes[next..].starts_with(shared) {
                    break;
                }
                i += 1;
            }
        }
        let results = top
            .into_sorted_vec()
            .into_iter()
            .map(|v| paths[v.5].clone())
            .collect();
        Ok(Hits {
            results,
            file_hashes: Default::default(),
            scanned: paths.len(),
            skipped: 0,
            truncated,
            next: None,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_siblings_match_reference_ranking_across_nested_and_repeated_prefixes() {
        let mut paths: Vec<_> = (0..160).map(|i| format!("api/module_{i}.rs")).collect();
        paths.extend(
            [
                "api/module",
                "api/module_dir/other.rs",
                "apis/module",
                "Api/MODULE",
                "api/api.rs",
                "api/api",
                "é/Module_1",
                "module",
                "src/source.rs",
                "src/api.rs",
            ]
            .map(str::to_string),
        );
        paths.sort();
        let names = Names::new(&paths);
        for term in [
            "a", "api", "module", "ule", "rs", "i/mod", "API", "é", "missing",
        ] {
            let q = term.to_ascii_lowercase();
            let mut candidates = Vec::new();
            for (i, p) in paths.iter().enumerate() {
                let lower = p.to_ascii_lowercase();
                let file = lower.rsplit('/').next().unwrap();
                if let Some(position) = lower.find(&q) {
                    candidates.push((
                        file != q,
                        !file.starts_with(&q),
                        !file.contains(&q),
                        position,
                        p.len(),
                        i,
                    ));
                }
            }
            candidates.sort();
            for cap in [1, 21, 100] {
                let hits = names.search(&paths, term, cap).unwrap();
                let expected: Vec<_> = candidates
                    .iter()
                    .take(cap)
                    .map(|x| paths[x.5].clone())
                    .collect();
                assert_eq!(hits.results, expected, "{term}");
                assert_eq!(hits.truncated, candidates.len() > cap);
            }
        }
    }

    #[test]
    fn exact_names_win_even_when_the_first_hits_are_folders() {
        let mut names: Vec<_> = (0..60).map(|i| format!("api/{i}/readme")).collect();
        names.extend([
            "src/SampleApi.rs".into(),
            "src/API.rs".into(),
            "ui/api".into(),
            "api/api/api.txt".into(),
        ]);
        let index = Names::new(&names);
        let hits = index.search(&names, "api", 4).unwrap();
        assert_eq!(
            hits.results,
            [
                "ui/api",
                "api/api/api.txt",
                "src/API.rs",
                "src/SampleApi.rs"
            ]
        );
        assert!(hits.truncated);
        assert!(index.search(&names, "readme\napi", 10).is_err());
        assert_eq!(
            index.search(&names, "Sample", 1).unwrap().results,
            ["src/SampleApi.rs"]
        );
    }
}
