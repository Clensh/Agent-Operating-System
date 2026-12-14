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
use std::{convert::Infallible, fs, time::Duration};
use tokio::{net::TcpStream, sync::watch, time};
use tokio_stream::wrappers::WatchStream;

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
    json!({
        "version":VERSION,"at":now(),"metrics":m,"restriction":m.restriction(),
        "desktop":desktop,"worker":runtime.join("wakeup.sock").exists(),
        "drain":paths.draining(),"update":paths.update_status().ok(),"machine":load("machine.json"),
        "activity":t3::activity(&paths.home).ok(),
        "versions":{"t3":versions["t3"]["version"],"codex":versions["codex"]["version"],"claude":versions["claude"]["version"]},
    })
}

/// One measurement for every subscriber. Slow consumers skip old samples.
/// When no clients are listening keep only a small ring of CPU/RAM samples.
pub(super) fn start(app: &App, tx: watch::Sender<String>) {
    let paths = app.paths.clone();
    let history = app.history.clone();
    let database = app.db.clone();
    let workspaces = app.workspaces.clone();
    tokio::spawn(async move {
        let mut sampler = Sampler::default();
        let mut workloads = Workloads::default();
        let mut tick = time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut online = false;
        let mut last_check = 0;
        loop {
            tick.tick().await;
            if tx.is_closed() {
                break;
            }
            let idle = tx.receiver_count() == 1
                && !tx.borrow().is_empty()
                && now().saturating_sub(last_check) < 15;
            let paths = paths.clone();
            let rows = history.clone();
            let db = database.clone();
            let cache = workspaces.clone();
            let Ok((s, w, mut data)) = tokio::task::spawn_blocking(move || {
                cache.release_expired();
                let m = sampler.measure(&paths.projects);
                if let Ok(mut points) = rows.lock() {
                    if points.len() >= 60 {
                        points.pop_front();
                    }
                    points.push_back(Point {
                        at: now(),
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
                    sample["buildSlots"] = json!(slots(&m));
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
            if now().saturating_sub(last_check) >= 5 {
                online = matches!(
                    time::timeout(
                        Duration::from_millis(300),
                        TcpStream::connect("127.0.0.1:4773")
                    )
                    .await,
                    Ok(Ok(_))
                );
                last_check = now();
            }
            data["t3"] = json!(online);
            if tx.send(data.to_string()).is_err() {
                break;
            }
        }
    });
}

pub(super) async fn status(State(app): State<App>) -> Api<impl axum::response::IntoResponse> {
    let s = app.samples.borrow().clone();
    if s.is_empty() {
        return Err(Error::busy());
    }
    Ok(([(header::CONTENT_TYPE, "application/json")], s))
}

pub(super) async fn events(
    State(app): State<App>,
    Extension(exp): Extension<Expiry>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = WatchStream::new((*app.samples).clone())
        .filter(|s| ready(!s.is_empty()))
        .take_while(move |_| ready(now() < exp.0))
        .map(|s| Ok(Event::default().data(s)));
    Sse::new(stream).keep_alive(KeepAlive::default())
}
