//! Find exact copies after trimming the two ends of each line. Keep interior
//! whitespace, literals, comments and identifiers. Never rewrite a match.
use super::{
    Hits, Index, files,
    scan::{Source, Target},
};
use anyhow::{Result, ensure};
use memchr::memmem::Finder;
mod matching;
use matching::{prefixes, starts};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod starts_tests;

const MAX_LINES: usize = 32;

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Selection<'a> {
    path: &'a str,
    start: usize,
    end: usize,
    pub directory: Option<&'a str>,
    pub cursor: Option<&'a str>,
    expected_sha256: Option<&'a str>,
}

#[derive(Serialize)]
pub(crate) struct Block {
    path: String,
    start: usize,
    end: usize,
}

pub(super) struct Pattern<'a> {
    path: &'a str,
    start: usize,
    hash: String,
    lines: Vec<String>,
    prefix: [u8; MAX_LINES],
    anchor_offset: usize,
    prefilter: Finder<'static>,
    limit: usize,
}

impl<'a> Pattern<'a> {
    pub fn new(
        index: &Index,
        selection: Selection<'a>,
        limit: usize,
    ) -> Result<(Target<'a>, Self)> {
        let Selection {
            path,
            start,
            end,
            cursor,
            expected_sha256,
            ..
        } = selection;
        ensure!(
            start > 0 && end > start && end <= 1_000_000 && end - start < MAX_LINES,
            "select 2–32 complete lines"
        );
        let (body, hash) = index.verified_text(path, expected_sha256)?;
        let length = end - start + 1;
        let lines: Vec<_> = body
            .lines()
            .skip(start - 1)
            .take(length)
            .map(str::trim)
            .collect();
        ensure!(lines.len() == length, "selection extends past the file");
        let bytes: usize = lines.iter().map(|line| line.len()).sum();
        ensure!(
            (16..=16384).contains(&bytes),
            "select 16 bytes to 16 KiB of text"
        );
        let (anchor_offset, anchor) = lines
            .iter()
            .enumerate()
            .max_by_key(|(_, s)| s.len())
            .expect("validated selection");

        let prefilter = Finder::new(anchor.as_bytes()).into_owned();
        let target = Target {
            method: "copies",
            cursor,
            query: format!("{path}\0{hash}\0{start}\0{end}").into(),
        };
        // Keep only the selected lines (16 KiB at most) while other requests
        // use the same traversal. The full source digest is rechecked below.
        Ok((
            target,
            Self {
                path,
                start,
                hash,
                prefix: prefixes(&lines),
                lines: lines.into_iter().map(str::to_owned).collect(),
                anchor_offset,
                prefilter,
                limit,
            },
        ))
    }

    pub fn collect<R: From<Block>>(
        &self,
        source: &Source<'_>,
        skip: usize,
        page: &mut Hits<R>,
    ) -> Option<usize> {
        let length = self.lines.len();
        let mut recorded = false;
        for first in starts(
            source.body,
            &self.prefilter,
            &self.lines,
            &self.prefix,
            self.anchor_offset,
            skip,
        ) {
            if source.path == self.path && first == self.start {
                continue;
            }
            if page.results.len() >= self.limit {
                return Some(first - 1);
            }
            if !recorded {
                page.file_hashes.insert(source.path.into(), source.hash());
                recorded = true;
            }
            page.results.push(
                Block {
                    path: source.path.to_owned(),
                    start: first,
                    end: first + length - 1,
                }
                .into(),
            );
        }

        None
    }

    pub fn finish<T>(self, index: &Index, page: &mut Hits<T>) -> Result<()> {
        ensure!(
            files::digest(&files::read_text(&index.root, self.path)?) == self.hash,
            "selection changed during search"
        );
        page.source_sha256 = Some(self.hash);
        Ok(())
    }
}

impl Index {
    pub(crate) fn duplicates(&self, selection: Selection<'_>, limit: usize) -> Result<Hits<Block>> {
        let (target, pattern) = Pattern::new(self, selection, limit)?;
        let mut page = self.scan_one(
            selection.directory.unwrap_or("."),
            target,
            |source, skip, page| pattern.collect(source, skip, page),
        )?;
        pattern.finish(self, &mut page)?;
        Ok(page)
    }
}
