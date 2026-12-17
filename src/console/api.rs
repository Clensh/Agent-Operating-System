use super::{Api, App, Code, Error};
use crate::{
    jobs::{Job, Submit},
    project::resolve,
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{process::Command, time};

#[derive(serde::Serialize)]
pub(super) struct DescribedJob {
    #[serde(flatten)]
    job: Job,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<&'static str>,
}

fn describe(job: Job) -> DescribedJob {
    let label = job.task.check().map(|check| check.label);
    DescribedJob { job, label }
}

pub(super) async fn jobs(State(app): State<App>) -> Api<Json<Vec<DescribedJob>>> {
    let jobs = app.read_database(|s| s.recent()).await?;
    Ok(Json(jobs.into_iter().map(describe).collect()))
}

pub(super) async fn details(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Api<Json<DescribedJob>> {
    let job = app
        .read_database(move |s| s.get(&id))
        .await?
        .ok_or_else(Error::missing)?;
    Ok(Json(describe(job)))
}

pub(super) async fn live_log(State(app): State<App>, Path(id): Path<String>) -> Api {
    uuid::Uuid::try_parse(&id).map_err(|_| Error::invalid())?;
    // Completion may race the last event. The stored job then owns the log.
    let tail = tokio::task::spawn_blocking(move || crate::run::ci::progress::tail(&app.paths, &id))
        .await
        .map_err(|_| Error::busy())?;
    Ok(Json(tail.unwrap_or(Value::Null)))
}

pub(super) async fn submit(
    State(app): State<App>,
    Json(req): Json<Submit>,
) -> Api<Json<DescribedJob>> {
    let _guard = app.actions.lock().await;
    if !app.paths.mode().ci {
        return Err(Error(Code::CONFLICT, "CI is disabled on this host."));
    }
    if app.paths.draining() {
        return Err(Error(Code::CONFLICT, "Maintenance pending. Queue paused."));
    }
    resolve(&app.paths.projects, &req.project).map_err(|_| Error::invalid())?;
    if uuid::Uuid::try_parse(&req.id).is_err() {
        return Err(Error::invalid());
    }
    let paths = app.paths.clone();
    let job = app
        .database(move |s| s.enqueue(&paths, &req))
        .await
        .map_err(|_| {
            Error(
                Code::CONFLICT,
                "Could not queue work. Check capacity and request ID.",
            )
        })?;
    Ok(Json(describe(job)))
}

pub(super) async fn cancel(State(app): State<App>, Path(id): Path<String>, _: Bytes) -> Api {
    let paths = app.paths.clone();
    if !app.database(move |s| s.request_cancel(&paths, &id)).await? {
        return Err(Error(Code::CONFLICT, "This task is no longer cancellable."));
    }
    Ok(Json(json!({"ok":true})))
}

async fn output(binary: &str, args: &[&str]) -> Option<std::process::Output> {
    time::timeout(
        Duration::from_secs(10),
        Command::new(binary)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()
}

pub(super) async fn pair(State(app): State<App>, _: Bytes) -> Api {
    if !app.paths.mode().agents {
        return Err(Error(Code::CONFLICT, "T3 is disabled on this host."));
    }
    if app.paths.draining() {
        return Err(Error(Code::CONFLICT, "Maintenance pending."));
    }
    let _permit = app.pairing.try_acquire().map_err(|_| Error::busy())?;
    let result = output(
        "t3",
        &[
            "auth",
            "pairing",
            "create",
            "--base-url",
            "http://127.0.0.1:4773",
            "--ttl",
            "60s",
            "--label",
            "Agent OS console",
            "--json",
        ],
    )
    .await
    .filter(|r| r.status.success())
    .ok_or_else(Error::busy)?;
    let v: Value = serde_json::from_slice(&result.stdout).map_err(|_| Error::busy())?;
    let url = v["pairUrl"]
        .as_str()
        .filter(|s| s.starts_with("http://127.0.0.1:4773/pair#token="))
        .ok_or_else(Error::busy)?;
    Ok(Json(json!({"url":url})))
}

pub(super) async fn update(State(app): State<App>, Json(body): Json<Value>) -> Api {
    if body != json!({}) {
        return Err(Error::invalid());
    }
    let _guard = app.actions.lock().await;
    if app.paths.draining() {
        return Err(Error(Code::CONFLICT, "Maintenance pending."));
    }
    let new = app.paths.request_update().map_err(|_| Error::busy())?;
    Ok(Json(json!({"requested":true, "new":new})))
}

pub(super) async fn providers(State(app): State<App>) -> Api {
    // This is an explicit user action. Do not fork two large harnesses for
    // every live sample on a memory-constrained server.
    let _permit = app.pairing.try_acquire().map_err(|_| Error::busy())?;
    if !app.paths.mode().agents {
        let github = output("gh", &["auth", "status", "--hostname", "github.com"])
            .await
            .map(|r| r.status.success());
        return Ok(Json(
            json!({"codex": null, "claude": null, "github": github}),
        ));
    }
    let (github, codex, claude) = tokio::join!(
        output("gh", &["auth", "status", "--hostname", "github.com"]),
        output("codex", &["login", "status"]),
        output("claude", &["auth", "status", "--json"]),
    );
    let github = github.map(|r| r.status.success());
    let codex = codex.and_then(|r| match r.status.code()? {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    });
    let claude =
        claude.and_then(|r| serde_json::from_slice::<Value>(&r.stdout).ok()?["loggedIn"].as_bool());
    Ok(Json(json!({"codex":codex,"claude":claude,"github":github})))
}
