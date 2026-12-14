//! The worker publishes only step metadata to tmpfs. Coalesce fast changes
//! on a timer and store the final snapshot in the job transaction instead.
use super::manifest::Pipeline;
use crate::{project::files, system::Paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{cell::RefCell, fs, io::Read, path::Path, time::Duration};

const FILE: &str = "pipeline.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    id: String,
    steps: Vec<Row>,
}

#[derive(Serialize, Deserialize)]
struct Row {
    id: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifact: Option<String>,
}

fn row(name: &str, item: &Value, running: bool) -> Row {
    let state = if item.is_null() {
        if running { "running" } else { "pending" }
    } else if item["ok"] == true {
        "passed"
    } else if item["skipped"] == true {
        "skipped"
    } else {
        "failed"
    };
    Row {
        id: name.to_owned(),
        state: state.to_owned(),
        elapsed_ms: item["elapsed_ms"].as_u64(),
        artifact: item["artifact"]["status"].as_str().map(str::to_owned),
    }
}

pub(crate) struct Progress<'a> {
    dir: &'a Path,
    id: &'a str,
    latest: RefCell<Option<Snapshot>>,
}

impl<'a> Progress<'a> {
    pub fn new(paths: &'a Paths, id: &'a str) -> Self {
        Self {
            dir: &paths.run,
            id,
            latest: RefCell::new(None),
        }
    }
    pub(super) fn observe(&self, pipeline: &Pipeline, out: &[Value], active: &[usize]) {
        let steps = pipeline
            .plan
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| row(&s.id, &out[i], active.contains(&i)))
            .collect();
        self.latest.replace(Some(Snapshot {
            id: self.id.to_owned(),
            steps,
        }));
    }
    pub async fn publish(&self) {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Some(snapshot) = self.latest.take() {
                // A missing progress view must never fail a build.
                if let Ok(file) = tempfile::NamedTempFile::new_in(self.dir)
                    && serde_json::to_writer(&file, &snapshot).is_ok()
                {
                    let _ = file.persist(self.dir.join(FILE));
                }
            }
        }
    }

    pub fn finished(page: &Value) -> Option<Value> {
        let rows: Vec<_> = page["steps"]
            .as_array()?
            .iter()
            .map(|s| row(s["id"].as_str().unwrap_or("?"), s, false))
            .collect();
        serde_json::to_value(rows).ok()
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.dir.join(FILE));
    }
}

pub(crate) fn read(paths: &Paths) -> Option<Snapshot> {
    let dir = files::directory(&paths.run).ok()?;
    let file = files::open_relative(&dir, FILE, false).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_reader(file.take(32 * 1024)).ok()
}
