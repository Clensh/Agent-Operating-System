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
        for at in needle.find_iter(self.text.as_bytes()) {
            if at < next {
                continue;
            }
            // Advance linearly on dense matches and binary-search larger gaps.
            if i + 8 < paths.len() && self.offsets[i + 8].0 as usize <= at {
                i += self.offsets[i..].partition_point(|&(n, _)| n as usize <= at) - 1;
            } else {
                while self.offsets[i + 1].0 as usize <= at {
                    i += 1;
                }
            }
            next = self.offsets[i + 1].0 as usize;
            let (path, name) = self.offsets[i];
            let filename = &self.text[name as usize..next - 1];
            let prefix = filename.starts_with(&query);
            let in_name =
                prefix || at >= name as usize || needle.find(filename.as_bytes()).is_some();
            let rank = (
                filename != query,
                !prefix,
                !in_name,
                at - path as usize,
                paths[i].len(),
                i,
            );
            if top.len() < limit {
                top.push(rank);
            } else {
                truncated = true;
                if rank < *top.peek().unwrap() {
                    *top.peek_mut().unwrap() = rank;
                }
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
