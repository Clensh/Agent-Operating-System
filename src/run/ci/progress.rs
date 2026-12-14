//! Coalesce worker updates on tmpfs. The shared feed carries step metadata
//! and a revision only. Output is read separately for the selected job.
use super::{
    log::{self, Log},
    manifest::Pipeline,
};
use crate::{
    project::files,
    system::{Paths, WorkerMeter, now},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    fs,
    io::{Read, Write},
    path::Path,
    time::Duration,
};

const FILE: &str = "pipeline.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    id: String,
    steps: Vec<Row>,
    #[serde(default)]
    log_revision: u64,
}

#[derive(Serialize, Deserialize)]
struct Slowest {
    id: String,
    elapsed_us: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_ms: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct FixtureTime {
    setup_ms: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct SuiteProgress {
    groups: usize,
    finished: usize,
    passed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_failure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reported_tests: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    discovery_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slowest: Option<Slowest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixture: Option<FixtureTime>,
}

#[derive(Serialize, Deserialize)]
struct Row {
    #[serde(skip_serializing_if = "Option::is_none")]
    suite: Option<SuiteProgress>,
    id: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifact: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scratch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    threads: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_by: Option<String>,
}

fn row(name: &str, item: &Value, active: Option<(u64, u64)>) -> Row {
    let state = if item.is_null() {
        if active.is_some() {
            "running"
        } else {
            "pending"
        }
    } else if item["ok"] == true {
        "passed"
    } else if item["skipped"] == true {
        "skipped"
    } else {
        "failed"
    };
    Row {
        suite: SuiteProgress::deserialize(&item["suite"]).ok(),
        id: name.to_owned(),
        state: state.to_owned(),
        elapsed_ms: item["elapsed_ms"].as_u64(),
        artifact: item["artifact"]["status"].as_str().map(str::to_owned),
        scratch: item["scratch"].as_str().map(str::to_owned),
        started: active.map(|(at, _)| at),
        threads: active.map(|(_, n)| n).or_else(|| item["threads"].as_u64()),
        blocked_by: item["blocked_by"].as_str().map(str::to_owned),
    }
}

pub(crate) struct Progress<'a> {
    dir: &'a Path,
    id: &'a str,
    latest: RefCell<Option<Snapshot>>,
    changed: Cell<bool>,
    started: RefCell<Vec<Option<(u64, u64)>>>,
    pub(super) log: Log,
    pub(crate) meter: Option<WorkerMeter>,
}

impl<'a> Progress<'a> {
    pub fn new(paths: &'a Paths, id: &'a str) -> Self {
        Self {
            dir: &paths.run,
            id,
            latest: RefCell::new(None),
            changed: Cell::new(false),
            started: RefCell::new(Vec::new()),
            log: Log::default(),
            meter: WorkerMeter::start(),
        }
    }

    pub(super) fn start(&self, index: usize, threads: usize) {
        let mut starts = self.started.borrow_mut();
        if index >= starts.len() {
            starts.resize(index + 1, None);
        }
        starts[index] = Some((now(), threads as u64));
    }

    pub(super) fn observe(&self, pipeline: &Pipeline, out: &[Value]) {
        let starts = self.started.borrow();
        let mut latest = self.latest.borrow_mut();
        let snapshot = latest.get_or_insert_with(|| Snapshot {
            id: self.id.into(),
            steps: pipeline
                .plan
                .steps
                .iter()
                .map(|s| row(&s.id, &Value::Null, None))
                .collect(),
            log_revision: 0,
        });
        // Keep completed rows and running suite counters. A new task or
        // completion only changes its own row, even across a large graph.
        for (i, (step, item)) in snapshot.steps.iter_mut().zip(out).enumerate() {
            if !item.is_null() && matches!(step.state.as_str(), "pending" | "running") {
                *step = row(&step.id, item, None);
            } else if item.is_null()
                && step.started.is_none()
                && let Some(&Some(active)) = starts.get(i)
            {
                *step = row(&step.id, item, Some(active));
            }
        }
        self.changed.set(true);
    }

    pub(super) fn groups(
        &self,
        index: usize,
        groups: usize,
        finished: usize,
        passed: usize,
        reported: Option<u64>,
        first_failure: Option<&str>,
    ) {
        if let Some(snapshot) = self.latest.borrow_mut().as_mut() {
            let progress = snapshot.steps[index]
                .suite
                .get_or_insert_with(|| SuiteProgress {
                    groups,
                    ..Default::default()
                });
            progress.finished = finished;
            progress.passed = passed;
            progress.reported_tests = reported;
            if progress.first_failure.is_none() {
                progress.first_failure = first_failure.map(str::to_owned);
            }
            self.changed.set(true);
        }
    }

    fn save(&self, name: &str, value: &impl Serialize) -> bool {
        let Ok(bytes) = serde_json::to_vec(value) else {
            return false;
        };
        let Ok(mut file) = tempfile::NamedTempFile::new_in(self.dir) else {
            return false;
        };
        file.write_all(&bytes).is_ok() && file.persist(self.dir.join(name)).is_ok()
    }

    pub async fn publish(&self) {
        let mut ticks = 0;
        let mut delay = Duration::from_millis(40);
        loop {
            tokio::time::sleep(delay).await;
            delay = Duration::from_millis(250);
            ticks += 1;
            if ticks == 4 {
                ticks = 0;
                if let Some(meter) = &self.meter {
                    meter.sample();
                }
            }
            let rev = self.log.flush(self.id, |tail| self.save(log::FILE, tail));
            if let Some(snapshot) = self.latest.borrow_mut().as_mut()
                && (self.changed.get() || snapshot.log_revision != rev)
            {
                snapshot.log_revision = rev;
                self.changed.set(!self.save(FILE, snapshot));
            }
        }
    }

    pub fn finished(page: &Value) -> Option<Value> {
        let rows: Vec<_> = page["steps"]
            .as_array()?
            .iter()
            .map(|s| row(s["id"].as_str().unwrap_or("?"), s, None))
            .collect();
        serde_json::to_value(rows).ok()
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        for name in [FILE, log::FILE] {
            let _ = fs::remove_file(self.dir.join(name));
        }
    }
}

fn load<T: DeserializeOwned>(paths: &Paths, name: &str) -> Option<T> {
    let dir = files::directory(&paths.run).ok()?;
    let file = files::open_relative(&dir, name, false).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_reader(file.take(64 * 1024 + 1)).ok()
}

pub(crate) fn read(paths: &Paths) -> Option<Snapshot> {
    load(paths, FILE)
}

pub(crate) fn tail(paths: &Paths, id: &str) -> Option<Value> {
    let tail: log::Tail = load(paths, log::FILE)?;
    if tail.id != id {
        return None;
    }
    serde_json::to_value(tail).ok()
}
