//! Evaluate declared outcomes against the actual cases. Only a multiset
//! digest, counters and aggregate timings leave the report directory.
use anyhow::{Result, bail, ensure};
use roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(in crate::run::ci) const MAX_CASES: u32 = 65_536;
pub(in crate::run::ci) const MAX_CASE_SECONDS: u64 = 365 * 24 * 60 * 60;

mod density;
mod inventory;
pub(in crate::run::ci) use inventory::Inventory;

#[derive(Default, Serialize, Deserialize, Clone, Copy)]
struct Totals {
    listed: u32,
    passed: u32,
    skipped: u32,
    disabled: u32,
    timed: u32,
    case_us: u64,
    slowest_us: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p50_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p95_us: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct Summary {
    #[serde(flatten)]
    totals: Totals,
    pub(super) inventory_sha256: Inventory,
}

fn display_us(us: u64) -> String {
    if us < 1000 {
        format!("{us} us")
    } else {
        format!("{} ms", us.div_ceil(1000))
    }
}

pub(super) fn detail(record: &serde_json::Value) -> Option<String> {
    let n = Totals::deserialize(record).ok()?;
    if n.passed.checked_add(n.skipped)?.checked_add(n.disabled)? != n.listed || n.timed > n.passed {
        return None;
    }
    let mut parts = vec![format!("{} passed", n.passed)];
    if n.skipped > 0 {
        parts.push(format!("{} skipped", n.skipped));
    }
    if n.disabled > 0 {
        parts.push(format!("{} disabled", n.disabled));
    }
    if n.timed > 0 && n.slowest_us > 0 && n.slowest_us <= n.case_us {
        if n.timed >= 20
            && let Some(p) = n.p95_us.filter(|&p| p <= n.slowest_us)
        {
            parts.push(format!("{} p95", display_us(p)));
        }
        parts.push(format!("{} slowest pass", display_us(n.slowest_us)));
    }
    Some(parts.join(" · "))
}

impl Summary {
    pub(super) fn passed(&self) -> u64 {
        self.totals.passed.into()
    }
    pub(super) fn listed(&self) -> u32 {
        self.totals.listed
    }
}

struct Scan<'a> {
    dir: &'a Path,
    counts: Totals,
    items: Vec<[u8; 32]>,
    times: Vec<u64>,
}

fn counter(group: Node<'_, '_>, key: &str, expected: u32) -> Result<()> {
    if let Some(raw) = group.attribute(key) {
        ensure!(
            raw.parse::<u32>().ok() == Some(expected),
            "JUnit {key} mismatch"
        );
    }
    Ok(())
}

fn structure(node: Node<'_, '_>) -> Result<()> {
    ensure!(
        node.children()
            .filter(Node::is_text)
            .all(|c| c.text().is_none_or(|s| s.trim().is_empty())),
        "unexpected text outside JUnit metadata"
    );
    Ok(())
}

fn metadata(node: Node<'_, '_>) -> Result<()> {
    // Metadata can contain arbitrary text. It cannot hide another result.
    let props = node.has_tag_name("properties");
    ensure!(
        node.descendants()
            .filter(Node::is_element)
            .skip(1)
            .all(|c| props && c.has_tag_name("property") && c.parent() == Some(node)),
        "unexpected nested JUnit result"
    );
    Ok(())
}

fn field(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
}

impl Scan<'_> {
    fn group(&mut self, group: Node<'_, '_>, mut prefix: Sha256, depth: u8) -> Result<()> {
        ensure!(depth <= 32, "JUnit nesting limit exceeded");
        structure(group)?;
        for state in ["status", "result"]
            .into_iter()
            .filter_map(|attr| group.attribute(attr))
        {
            ensure!(
                matches!(state, "run" | "completed" | "pass" | "passed" | "success"),
                "unrecognized or failing JUnit suite status"
            );
        }
        let before = self.counts;
        if let Some(name) = group.attribute("name").filter(|v| !v.is_empty()) {
            prefix.update([1]);
            field(&mut prefix, name);
        }
        for item in group.children().filter(Node::is_element) {
            match item.tag_name().name() {
                "testsuite" | "testsuites" => self.group(item, prefix.clone(), depth + 1)?,
                "testcase" => self.case(item, prefix.clone())?,
                "properties" | "system-out" | "system-err" => metadata(item)?,
                _ => bail!("unexpected JUnit suite element"),
            }
        }
        for (k, n) in [
            ("tests", self.counts.listed - before.listed),
            ("skipped", self.counts.skipped - before.skipped),
            ("disabled", self.counts.disabled - before.disabled),
            ("failures", 0),
            ("errors", 0),
        ] {
            counter(group, k, n)?;
        }
        Ok(())
    }

    fn case(&mut self, case: Node<'_, '_>, mut key: Sha256) -> Result<()> {
        ensure!(
            self.items.len() < MAX_CASES as usize,
            "JUnit case limit exceeded"
        );
        let name = case
            .attribute("name")
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("missing JUnit test name"))?;
        let file = case.attribute("file").unwrap_or("");
        let relative = Path::new(file)
            .strip_prefix(self.dir)
            .ok()
            .and_then(Path::to_str);
        key.update([2]);
        field(&mut key, relative.unwrap_or(file));
        field(&mut key, case.attribute("classname").unwrap_or(""));
        field(&mut key, name);
        structure(case)?;
        let mut skipped = false;
        for child in case.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "skipped" if !skipped => {
                    metadata(child)?;
                    skipped = true;
                }
                "system-out" | "system-err" | "properties" => metadata(child)?,
                "failure" | "error" => bail!("JUnit reported a failing test"),
                _ => bail!("unexpected JUnit test element"),
            }
        }
        let (mut ran, mut passed, mut disabled) = (false, false, false);
        for status in ["status", "result"]
            .into_iter()
            .filter_map(|attr| case.attribute(attr))
        {
            match status {
                // CPython can mark a skipped case as run and completed.
                "run" | "completed" => ran = true,
                "pass" | "passed" | "success" => passed = true,
                "skipped" => skipped = true,
                "notrun" | "disabled" | "suppressed" => disabled = true,
                _ => bail!("unrecognized or failing JUnit test status"),
            }
        }
        ensure!(
            !(disabled && (ran || skipped || passed) || skipped && passed),
            "conflicting JUnit test status"
        );
        self.counts.listed += 1;
        if disabled {
            self.counts.disabled += 1;
        } else if skipped {
            self.counts.skipped += 1;
        } else {
            self.counts.passed += 1;
            // A duration is optional and never affects whether a case passes.
            if let Some(s) = case
                .attribute("time")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|s| (0.0..=MAX_CASE_SECONDS as f64).contains(s))
            {
                let us = (s * 1_000_000.).round() as u64;
                self.counts.case_us += us;
                self.counts.slowest_us = self.counts.slowest_us.max(us);
                self.counts.timed += 1;
                self.times.push(us);
            }
        }
        key.update([u8::from(skipped), u8::from(disabled)]);
        self.items.push(key.finalize().into());
        Ok(())
    }
}

pub(super) fn parse(text: &str, dir: &Path) -> Result<Summary> {
    ensure!(
        density::allowed(text.as_bytes()),
        "JUnit attribute or namespace limit exceeded"
    );
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: 262_144,
        entity_resolver: None,
    };
    let doc = Document::parse_with_options(text, options)
        .map_err(|_| anyhow::anyhow!("invalid or unsupported JUnit XML"))?;
    let root = doc.root_element();
    ensure!(
        root.has_tag_name("testsuites") || root.has_tag_name("testsuite"),
        "missing JUnit root"
    );
    // A schema hint on the root is metadata. Never fetch the URL.
    // Reject qualified outcomes even if the local name looks familiar.
    const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
    ensure!(
        root.descendants().filter(Node::is_element).all(|node| node
            .tag_name()
            .namespace()
            .is_none()
            && node.attributes().all(|a| a.namespace().is_none()
                || (node == root
                    && a.namespace() == Some(XSI)
                    && a.name() == "noNamespaceSchemaLocation"))),
        "unsupported JUnit namespace"
    );
    let mut scan = Scan {
        dir,
        counts: Totals::default(),
        items: Vec::new(),
        times: Vec::new(),
    };
    scan.group(root, Sha256::new(), 0)?;
    // Select the nearest ranks in linear time. Include measured zeroes.
    let n = scan.times.len();
    if n > 0 {
        scan.counts.p50_us = Some(*scan.times.select_nth_unstable((n - 1) / 2).1);
        scan.counts.p95_us = Some(*scan.times.select_nth_unstable(n - 1 - n / 20).1);
    }
    Ok(Summary {
        totals: scan.counts,
        inventory_sha256: inventory::digest(scan.items),
    })
}

#[cfg(test)]
mod tests;
