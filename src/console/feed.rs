use super::auth::Expiry;
use super::{Api, App, Error};
use crate::{
    VERSION,
    system::{Paths, Sampler, Workloads, now, slots, t3},
};
use axum::{
    Extension,
    extract::State,
    http::header,
    response::{
        Sse,
        sse::{Event, KeepAlive},
    },
};
use futures_util::{Stream, StreamExt, future::ready};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, sync::watch, time};
use tokio_stream::wrappers::WatchStream;

#[derive(Clone)]
pub(super) struct Reading {
    at: Option<Instant>,
    body: Arc<str>,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            at: None,
            body: Arc::from(""),
        }
    }
}

type FileStamp = (u64, u64, u64, i64, i64, i64, i64);

#[derive(Default)]
struct CachedJson {
    stamp: Option<FileStamp>,
    value: Option<Value>,
}

impl CachedJson {
    fn read(&mut self, path: &Path) -> Option<Value> {
        let Ok(meta) = fs::metadata(path) else {
            self.stamp = None;
            self.value = None;
            return None;
        };
        let stamp = (
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        );
        if self.stamp == Some(stamp) {
            return self.value.clone();
        }
        let parsed = fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        // Never cache a transient read/parse failure; retry on the next sample.
        if parsed.is_some() {
            self.stamp = Some(stamp);
            self.value = parsed.clone();
        } else {
            self.stamp = None;
            self.value = None;
        }
        parsed
    }
}

#[derive(Default)]
struct ConfigCache {
    providers: CachedJson,
    machine: CachedJson,
}

type Database = std::sync::Mutex<crate::jobs::Store>;

fn job_snapshot(sample: &mut Value, paths: &Paths, db: &Database) {
    // Drop old progress independently from the durable queue revision.
    if let Some(fields) = sample.as_object_mut() {
        fields.remove("pipeline");
    }
    if sample["worker"] == true
        && let Some(live) = crate::run::ci::progress::read(paths)
    {
        sample["pipeline"] = json!(live);
    }
    sample["jobRevision"] = json!(db.lock().ok().and_then(|store| store.revision().ok()));
}

impl Reading {
    fn with_jobs(self, paths: &Paths, db: &Database) -> Option<Self> {
        let mut sample: Value = serde_json::from_str(&self.body).ok()?;
        let revision = sample["jobRevision"].as_u64();
        job_snapshot(&mut sample, paths, db);
        let current = sample["jobRevision"].as_u64()?;
        (revision != Some(current)).then(|| Self {
            at: self.at,
            body: Arc::from(sample.to_string()),
        })
    }

    fn fresh(&self) -> bool {
        self.at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
    }
}

fn subscribe(app: &App) -> watch::Receiver<Reading> {
    let mut rx = (*app.samples).clone();
    // Mark old data seen before the wakeup so a refresh cannot be lost.
    let fresh = rx.borrow_and_update().fresh();
    if fresh {
        rx.mark_changed();
    } else {
        app.refresh.notify_one();
    }
    rx
}

#[derive(serde::Serialize)]
pub(super) struct Point {
    at: u64,
    cpu: Option<f64>,
    memory: f64,
}

pub(super) async fn history(State(app): State<App>) -> Api {
    let rows = app.history.lock().map_err(|_| Error::busy())?;
    Ok(axum::Json(json!(*rows)))
}

fn sample(paths: &Paths, m: crate::system::Metrics, config: &mut ConfigCache) -> Value {
    let versions = config
        .providers
        .read(&paths.config.join("providers.json"))
        .unwrap_or(Value::Null);
    let runtime = &paths.run;
    let desktop = paths.desktop_state();
    let mode = paths.mode();
    json!({
        "version":VERSION,"at":now(),"metrics":m,"restriction":m.restriction(),"ciRestriction":m.ci_restriction(),
        "roles":mode,"desktop":desktop,"worker":mode.ci && runtime.join("wakeup.sock").exists(),
        "drain":paths.draining(),"update":paths.update_status().ok(),
        "machine":config.machine.read(&paths.config.join("machine.json")),
        "activity":mode.agents.then(||t3::activity(&paths.home).ok()).flatten(),
        "versions":{"t3":versions["t3"]["version"],"codex":versions["codex"]["version"],"claude":versions["claude"]["version"]},
    })
}

/// One measurement for every subscriber. Slow consumers skip old samples.
/// When no clients are listening keep only a small ring of CPU/RAM samples.
pub(super) fn start(app: &App, tx: watch::Sender<Reading>) {
    let paths = app.paths.clone();
    let history = app.history.clone();
    let database = app.reader.clone();
    let refresh = app.refresh.clone();
    let workspaces = app.workspaces.clone();
    tokio::spawn(async move {
        let mut sampler = Sampler::default();
        let mut workloads = Workloads::default();
        let mut config = ConfigCache::default();
        let mut tick = time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut jobs = crate::jobs::change::Feed::default();
        let mut online = false;
        let mut last_check: Option<Instant> = None;
        loop {
            tokio::select! {
                _ = jobs.changed() => {
                    // A completion can arrive between ticks. Keep the original
                    // metric timestamp and rate, including in the history chart.
                    if tx.receiver_count() == 1 || !tx.borrow().fresh() {
                        continue;
                    }
                    let last = tx.borrow().clone();
                    let paths = paths.clone();
                    let db = database.clone();
                    let Ok(Some(new)) = tokio::task::spawn_blocking(move || {
                        last.with_jobs(&paths, &db)
                    }).await else {
                        continue;
                    };
                    if tx.send(new).is_err() {
                        break;
                    }
                    continue;
                }
                _ = tick.tick() => {}
                _ = refresh.notified() => {
                    if tx.borrow().fresh() { continue; }
                    tick.reset();
                }
            }
            if tx.is_closed() {
                break;
            }
            let idle = tx.receiver_count() == 1;
            // Retiring a kernel watch can block during teardown. Do it
            // alongside the ordinary sample, outside the async runtime.
            let retired = if idle {
                Some(std::mem::take(&mut jobs))
            } else {
                jobs.connect(&paths.run);
                None
            };
            let paths = paths.clone();
            let rows = history.clone();
            let db = database.clone();
            let cache = workspaces.clone();
            let Ok((s, w, c, mut data)) = tokio::task::spawn_blocking(move || {
                drop(retired);
                cache.release_expired();
                let m = if idle {
                    sampler.vitals()
                } else {
                    sampler.measure(&paths.projects)
                };
                if let Ok(mut points) = rows.lock() {
                    let at = now();
                    if points.back().is_some_and(|p| p.at == at) {
                        points.pop_back();
                    }
                    if points.len() >= 60 {
                        points.pop_front();
                    }
                    points.push_back(Point {
                        at,
                        cpu: m.cpu,
                        memory: 100. * m.mem_total.saturating_sub(m.mem_free) as f64
                            / m.mem_total.max(1) as f64,
                    });
                }
                let sample = if idle {
                    Value::Null
                } else {
                    let mut sample = sample(&paths, m, &mut config);
                    sample["services"] = json!(workloads.sample(m.cores));
                    sample["buildSlots"] = json!(if sample["roles"]["ci"] == true {
                        slots(&m)
                    } else {
                        0
                    });
                    job_snapshot(&mut sample, &paths, &db);
                    sample
                };
                (sampler, workloads, config, sample)
            })
            .await
            else {
                break;
            };
            sampler = s;
            workloads = w;
            config = c;
            if idle {
                continue;
            }
            if data["roles"]["agents"] != true {
                online = false;
                last_check = None;
            } else if last_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
                online = matches!(
                    time::timeout(
                        Duration::from_millis(300),
                        TcpStream::connect("127.0.0.1:4773")
                    )
                    .await,
                    Ok(Ok(_))
                );
                last_check = Some(Instant::now());
            }
            data["t3"] = json!(online);
            if tx
                .send(Reading {
                    at: Some(Instant::now()),
                    body: Arc::from(data.to_string()),
                })
                .is_err()
            {
                break;
            }
        }
    });
}

pub(super) async fn status(State(app): State<App>) -> Api<impl axum::response::IntoResponse> {
    let mut rx = subscribe(&app);
    time::timeout(Duration::from_secs(2), rx.changed())
        .await
        .map_err(|_| Error::busy())?
        .map_err(|_| Error::busy())?;
    let data = rx.borrow().body.to_string();
    Ok(([(header::CONTENT_TYPE, "application/json")], data))
}

pub(super) async fn events(
    State(app): State<App>,
    Extension(exp): Extension<Expiry>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = WatchStream::from_changes(subscribe(&app))
        .take_while(move |_| ready(now() < exp.0))
        .map(|s| Ok(Event::default().data(&*s.body)));
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_refresh_keeps_the_sample_time_and_drops_completed_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().to_owned();
        let paths = Paths {
            home: base.clone(),
            config: base.clone(),
            data: base.clone(),
            projects: base.clone(),
            run: base,
        };
        let db = std::sync::Mutex::new(crate::jobs::Store::open(&paths.database()).unwrap());
        let before = json!({"worker":true,"jobRevision":0,"pipeline":{"id":"done"},
                            "metrics":{"cpu":0.5},"at":42});
        let when = Some(Instant::now());
        let last = Reading {
            at: when,
            body: Arc::from(before.to_string()),
        };
        let refreshed = last.with_jobs(&paths, &db).unwrap();
        let value: Value = serde_json::from_str(&refreshed.body).unwrap();
        assert_eq!(refreshed.at, when);
        assert_eq!(value["at"], 42);
        assert_eq!(value["metrics"], before["metrics"]);
        assert!(value.get("pipeline").is_none());
        assert_eq!(value["jobRevision"], db.lock().unwrap().revision().unwrap());
        assert!(refreshed.with_jobs(&paths, &db).is_none());
    }
}
