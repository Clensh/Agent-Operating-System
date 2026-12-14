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
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, sync::watch, time};
use tokio_stream::wrappers::WatchStream;

#[derive(Clone, Default)]
pub(super) struct Reading {
    at: Option<Instant>,
    body: String,
}

impl Reading {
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

fn sample(paths: &Paths, m: crate::system::Metrics) -> Value {
    let load = |name: &str| {
        fs::read(paths.config.join(name))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    };
    let versions = load("providers.json").unwrap_or(Value::Null);
    let runtime = &paths.run;
    let desktop = paths.desktop_state();
    let mode = paths.mode();
    json!({
        "version":VERSION,"at":now(),"metrics":m,"restriction":m.restriction(),
        "roles":mode,"desktop":desktop,"worker":mode.ci && runtime.join("wakeup.sock").exists(),
        "drain":paths.draining(),"update":paths.update_status().ok(),"machine":load("machine.json"),
        "activity":mode.agents.then(||t3::activity(&paths.home).ok()).flatten(),
        "versions":{"t3":versions["t3"]["version"],"codex":versions["codex"]["version"],"claude":versions["claude"]["version"]},
    })
}

/// One measurement for every subscriber. Slow consumers skip old samples.
/// When no clients are listening keep only a small ring of CPU/RAM samples.
pub(super) fn start(app: &App, tx: watch::Sender<Reading>) {
    let paths = app.paths.clone();
    let history = app.history.clone();
    let database = app.db.clone();
    let refresh = app.refresh.clone();
    let workspaces = app.workspaces.clone();
    tokio::spawn(async move {
        let mut sampler = Sampler::default();
        let mut workloads = Workloads::default();
        let mut tick = time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut online = false;
        let mut last_check: Option<Instant> = None;
        loop {
            tokio::select! {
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
            let paths = paths.clone();
            let rows = history.clone();
            let db = database.clone();
            let cache = workspaces.clone();
            let Ok((s, w, mut data)) = tokio::task::spawn_blocking(move || {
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
                    let mut sample = sample(&paths, m);
                    sample["services"] = json!(workloads.sample(m.cores));
                    sample["buildSlots"] = json!(if sample["roles"]["ci"] == true {
                        slots(&m)
                    } else {
                        0
                    });
                    if sample["worker"] == true
                        && let Some(live) = crate::run::ci::progress::read(&paths)
                    {
                        sample["pipeline"] = json!(live);
                    }
                    sample["jobRevision"] =
                        json!(db.lock().ok().and_then(|store| store.revision().ok()));
                    sample
                };
                (sampler, workloads, sample)
            })
            .await
            else {
                break;
            };
            sampler = s;
            workloads = w;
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
                    body: data.to_string(),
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
    let data = rx.borrow().body.clone();
    Ok(([(header::CONTENT_TYPE, "application/json")], data))
}

pub(super) async fn events(
    State(app): State<App>,
    Extension(exp): Extension<Expiry>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = WatchStream::from_changes(subscribe(&app))
        .take_while(move |_| ready(now() < exp.0))
        .map(|s| Ok(Event::default().data(s.body)));
    Sse::new(stream).keep_alive(KeepAlive::default())
}
