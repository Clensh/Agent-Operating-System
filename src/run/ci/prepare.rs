//! A prepared artifact may be reused. A test result never is.
use super::{
    cache::{Artifact, Cache},
    inputs::Snapshot,
    manifest::{ARTIFACT, FILE, Pipeline, Preparation},
};
use crate::{
    command,
    project::{Overlay, files},
    system::Paths,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{ffi::OsString, path::Path, time::Instant};

pub(super) fn select(pipeline: &mut Pipeline, overlay: &Overlay) -> Result<()> {
    ensure!(
        !overlay.contains_key(FILE),
        "review and apply CI configuration changes before preparation"
    );
    let keep: Vec<_> = pipeline
        .recipes
        .iter()
        .map(|r| {
            r.prepare.as_ref().is_some_and(|p| {
                overlay.is_empty() || p.sources.iter().any(|name| overlay.contains_key(name))
            })
        })
        .collect();
    ensure!(
        keep.contains(&true),
        "no prepared step matches these inputs"
    );
    pipeline.retain(&keep);
    Ok(())
}

pub(super) struct Builds {
    snapshot: Snapshot,
    cache: Cache,
    fresh: bool,
    prime: bool,
}

impl Builds {
    pub fn open(
        root: &Path,
        paths: &Paths,
        pipeline: &Pipeline,
        overlay: Overlay,
        fresh: bool,
        prime: bool,
    ) -> Result<Option<Self>> {
        if pipeline.recipes.iter().all(|r| r.prepare.is_none()) {
            return Ok(None);
        }
        let snapshot = Snapshot::capture(root, pipeline, overlay)?;
        Ok(Some(Self {
            snapshot,
            cache: Cache::open(paths, root)?,
            fresh,
            prime,
        }))
    }

    pub fn unchanged(&self, root: &Path) -> bool {
        self.snapshot.unchanged(root).unwrap_or(false)
    }

    pub fn argument(&self, pipeline: &Pipeline, arg: &str) -> OsString {
        let Some(id) = arg.strip_prefix(ARTIFACT) else {
            return arg.into();
        };
        let i = pipeline
            .plan
            .steps
            .iter()
            .position(|s| s.id == id)
            .expect("validated artifact reference");
        self.cache.output(i).into_os_string()
    }

    pub async fn build(
        &self,
        pipeline: &Pipeline,
        i: usize,
        prep: &Preparation,
        deadline: Instant,
        threads: usize,
        observe: impl Fn(&[u8]),
    ) -> Result<Value> {
        let step = &pipeline.plan.steps[i];
        let (key, mut cmd) = self.snapshot.command(step, prep, threads);
        let output = self.cache.output(i);
        let entry = if self.fresh {
            None
        } else {
            Some(self.cache.entry(&key, deadline).await?)
        };
        let describe = |mut page: Value, artifact: Artifact, action: &str| {
            page["artifact"] = json!({"key":key,"status":action,"bytes":artifact.bytes,
                "digest":artifact.hash,"reflink":artifact.cloned});
            page
        };
        if let Some(entry) = &entry
            && let Some(artifact) = entry.restore(&output)
        {
            let action = if entry.waited { "joined" } else { "hit" };
            return Ok(describe(
                json!({"ok":true,"reason":"Verified prepared artifact","stdout":"","stderr":"","clipped":false}),
                artifact,
                action,
            ));
        }
        let sandbox = self.cache.sandbox()?;
        let root = sandbox.path();
        self.snapshot.stage(root, prep)?;
        cmd.env("HOME", root.join(".home"))
            .env("TMPDIR", root.join(".tmp"));
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("build deadline reached")?;
        let result =
            command::step_observed(cmd, root, remaining, None, |_, data| observe(data)).await?;
        let mut page = json!(result);
        page.as_object_mut().unwrap().remove("elapsed_ms");
        if !result.ok {
            return Ok(page);
        }
        let source = files::open_relative(&files::directory(root)?, "artifact", false)
            .context("prepared command did not produce a regular file named artifact")?;
        let artifact = Artifact::copy(source, &output)?;
        let action = if let Some(lock) = entry {
            match lock.publish(&output, &artifact) {
                Ok(()) => {
                    let _ = self.cache.trim();
                    "built"
                }
                Err(e) if self.prime => return Err(e.context("could not retain prepared artifact")),
                Err(_) => "uncached",
            }
        } else {
            "fresh"
        };
        Ok(describe(page, artifact, action))
    }
}
