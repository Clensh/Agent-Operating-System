//! Differential tests against a complete, trimmed line window.
use super::{prefixes, starts};
use memchr::memmem::Finder;

#[test]
fn anchor_search_matches_sliding_windows_across_line_endings_and_page_boundaries() {
    let source = [
        "\tβeta  ",
        "",
        "first long word",
        "end here",
        "prefix first long word",
        "βeta",
        "middle",
        "βeta",
        "βeta",
    ];
    for term in ["", "\n", "\r\n"] {
        let body = source
            .repeat(3)
            .join(if term.is_empty() { "\n" } else { term })
            + term;
        let reference: Vec<_> = body.lines().map(str::trim).collect();
        for n in 2..=8 {
            for at in 0..source.len() {
                let pattern: Vec<_> = reference[at..at + n]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                for anchor in (0..n).filter(|&i| !pattern[i].is_empty()) {
                    let finder = Finder::new(&pattern[anchor]);
                    for skip in [
                        0,
                        1,
                        at,
                        at + 1,
                        source.len(),
                        reference.len() - 1,
                        reference.len() + 3,
                    ] {
                        let found =
                            starts(&body, &finder, &pattern, &prefixes(&pattern), anchor, skip)
                                .collect::<Vec<_>>();
                        let wanted = reference
                            .windows(n)
                            .enumerate()
                            .skip(skip)
                            .filter(|(_, window)| {
                                window
                                    .iter()
                                    .copied()
                                    .eq(pattern.iter().map(String::as_str))
                            })
                            .map(|(i, _)| i + 1)
                            .collect::<Vec<_>>();
                        assert_eq!(found, wanted, "{term:?} {skip} {at} {anchor} {n}");
                    }
                }
            }
        }
    }
}

#[test]
fn skips_a_dense_decoy_line_and_counts_overlaps() {
    let line = "ab".repeat(9000);
    let source = format!("{line}\n   ab \nab\nab\nab\n");
    let matches = starts(
        &source,
        &Finder::new("ab"),
        &["ab".into(), "ab".into()],
        &prefixes(&["ab", "ab"]),
        1,
        0,
    )
    .collect::<Vec<_>>();
    assert_eq!(matches, [2, 3, 4]);
}

#[test]
fn distant_hits_repeated_prefixes_and_the_last_partial_window() {
    let repeated = "α\nβ\n".repeat(16);
    let source = format!(
        "{}noise\n{}{}\u{2003}α\u{2003}\nβ\nend",
        "noise\n".repeat(92),
        repeated,
        repeated
    );
    let mut pattern: Vec<_> = ["α", "β"]
        .repeat(15)
        .into_iter()
        .map(String::from)
        .collect();
    pattern.extend(["α".into(), "end".into()]);
    let needle = Finder::new("end");
    let prefix = prefixes(&pattern);
    let wanted = source.lines().map(str::trim).collect::<Vec<_>>();
    let check = |src: &str, lines: &[&str]| {
        for skip in [0, 1, 93, 94, 99, 102, 132] {
            let hits = starts(src, &needle, &pattern, &prefix, 31, skip).collect::<Vec<_>>();
            let naive = lines
                .windows(32)
                .enumerate()
                .skip(skip)
                .filter(|(_, w)| w.iter().copied().eq(pattern.iter().map(String::as_str)))
                .map(|(i, _)| i + 1)
                .collect::<Vec<_>>();
            assert_eq!(hits, naive);
        }
    };
    check(&source, &wanted);
    let alternate = source.replace("\nβ\nend", "\nend");
    let lines = alternate.lines().map(str::trim).collect::<Vec<_>>();
    check(&alternate, &lines);
    assert_eq!(
        starts(&alternate, &needle, &pattern, &prefix, 31, 0).count(),
        1
    );
}

#[test]
fn changing_an_unselected_line_invalidates_the_prepared_source() {
    use super::{Hits, Index, Pattern, Selection};
    use std::{fs, process::Command};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    let path = root.join("test.rs");
    fs::write(&path, "let x = lookup();\nemit(x);\n// a\n").unwrap();
    let index = Index::load(root).unwrap();
    let selection = Selection {
        path: "test.rs",
        start: 1,
        end: 2,
        directory: None,
        cursor: None,
        expected_sha256: None,
    };
    let (_, pattern) = Pattern::new(&index, selection, 5).unwrap();
    fs::write(path, "let x = lookup();\nemit(x);\n// b\n").unwrap();
    let mut page = Hits::<super::Block>::empty();
    let error = pattern.finish(&index, &mut page).unwrap_err();
    assert!(error.to_string().contains("selection changed"));
    assert!(page.source_sha256.is_none());
}
