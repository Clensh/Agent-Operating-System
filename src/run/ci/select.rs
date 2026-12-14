//! Change selection is opt-in. The default always runs the complete graph.
//! Incomplete information expands coverage. A subset never certifies a full run.
use super::manifest::{FILE, Pipeline};
use crate::project::Git;
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct Scope {
    pub info: Value,
    pub fingerprint: Option<String>,
}

impl Scope {
    fn full(reason: &str) -> Self {
        Self {
            info: json!({"full":true,"reason":reason,"omitted":[]}),
            fingerprint: None,
        }
    }

    pub fn select(pipeline: &mut Pipeline, root: &Path, base: Option<&str>) -> Self {
        let Some(base) = base else {
            return Self::full("all steps requested");
        };
        let Some(fingerprint) = Git.fingerprint(root).ok().and_then(|fp| fp.sha256) else {
            return Self::full("Git inputs could not be verified");
        };
        let Ok((id, changes)) = Git::ci_changes(root, base) else {
            return Self::full("base or changes unavailable");
        };
        if changes.is_empty() {
            return Self::full("no changed paths");
        }
        let mut keep: Vec<_> = pipeline
            .recipes
            .iter()
            .map(|r| r.inputs.is_empty())
            .collect();
        for path in &changes {
            if path == FILE || path.starts_with(".aos/") {
                return Self::full("CI configuration changed");
            }
            let mut covered = false;
            for (i, recipe) in pipeline.recipes.iter().enumerate() {
                if recipe
                    .inputs
                    .iter()
                    .any(|input| Path::new(path).starts_with(input))
                {
                    covered = true;
                    keep[i] = true;
                }
            }
            if !covered {
                return Self::full("unclassified changes");
            }
        }
        // Select consumers of affected producers, then add all dependencies
        // of those consumers. A shared prerequisite need not trigger siblings.
        for (i, parents) in pipeline.deps.iter().enumerate() {
            if parents.iter().any(|&p| keep[p]) {
                keep[i] = true;
            }
        }
        for (i, parents) in pipeline.deps.iter().enumerate().rev() {
            if keep[i] {
                for &p in parents {
                    keep[p] = true;
                }
            }
        }
        let omitted: Vec<_> = pipeline
            .plan
            .steps
            .iter()
            .zip(&keep)
            .filter(|&(_, keep)| !*keep)
            .map(|(s, _)| s.id.clone())
            .collect();
        pipeline.retain(&keep);
        Self {
            info: json!({"base":id,"changes":changes.len(),"full":omitted.is_empty(),"omitted":omitted,"reason":"declared inputs"}),
            fingerprint: Some(fingerprint),
        }
    }
}
