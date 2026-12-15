//! Coalesce worker updates on tmpfs. The shared feed carries step metadata
//! and a revision only. Output is read separately for the selected job.
use super::{
    log::{self, Log},
    manifest::Pipeline,
    records,
};
use crate::system::{Paths, WorkerMeter, now};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    fs,
    path::Path,
    time::Duration,
};

const FILE: &str = "pipeline.json";
const MAX_BYTES: u64 = 64 * 1024;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_rss_kib: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct FixtureTime {
    setup_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    read_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shared: Option<bool>,
}

#[derive(Default, Serialize, Deserialize)]
struct SuiteProgress {
    groups: usize,
    finished: usize,
    passed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_failure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_difference: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stdout_checks: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reported_tests: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_group_mib: Option<u64>,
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
        failure: Option<(&str, Option<u64>)>,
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
            if progress.first_failure.is_none()
                && let Some((id, byte)) = failure
            {
                progress.first_failure = Some(id.to_owned());
                progress.first_difference = byte;
            }
            self.changed.set(true);
        }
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
            let rev = self.log.flush(self.id, |tail| {
                records::save(self.dir, log::FILE, tail).is_ok()
            });
            if let Some(snapshot) = self.latest.borrow_mut().as_mut()
                && (self.changed.get() || snapshot.log_revision != rev)
            {
                snapshot.log_revision = rev;
                self.changed
                    .set(records::save(self.dir, FILE, snapshot).is_err());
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

pub(crate) fn read(paths: &Paths) -> Option<Snapshot> {
    records::read(&paths.run, FILE, MAX_BYTES).ok()
}

pub(crate) fn tail(paths: &Paths, id: &str) -> Option<Value> {
    let tail: log::Tail = records::read(&paths.run, log::FILE, MAX_BYTES).ok()?;
    if tail.id != id {
        return None;
    }
    serde_json::to_value(tail).ok()
}

#[test]
fn the_slowest_group_keeps_peak_memory_when_detailed_rows_are_removed() {
    let report = serde_json::json!({"steps":[{"id":"test","ok":true,"elapsed_ms":10,"suite":{
        "groups":2,"finished":2,"passed":2,"peak_group_mib":90,
        "slowest":{"id":"compile","elapsed_us":6200,"cpu_us":5130,"peak_rss_kib":2049},
        "results":[{"id":"compile","stdout":"private"}]
    }}]});
    let view = Progress::finished(&report).unwrap();
    let suite = &view[0]["suite"];
    assert_eq!(suite["slowest"]["peak_rss_kib"], 2049);
    assert_eq!(suite["peak_group_mib"], 90);
    assert!(suite.get("results").is_none());
    assert!(super::summary::summary(&report).contains("3 MiB peak RSS"));
}
