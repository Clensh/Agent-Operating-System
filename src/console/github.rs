//! A fresh SSH grant, consumed once for this connection. Browser sessions
//! cannot change Git credentials. Disconnects cancel the pending child.
use super::{Api, App, Error, auth};
use crate::system::github::{self, Action};
use axum::{
    Json,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode as Code, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    action: Action,
}

pub(super) async fn connect(
    State(app): State<App>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Api<Response> {
    if !app.consume(auth::bearer(&headers), "grant", 60).await {
        return Err(Error(
            Code::UNAUTHORIZED,
            "A fresh SSH connection is required.",
        ));
    }
    if app.paths.draining() {
        return Err(Error(Code::CONFLICT, "Maintenance pending."));
    }
    let (tx, rx) = mpsc::channel::<Result<String, Infallible>>(2);
    tokio::spawn(async move {
        let announce = |code: &str| {
            let _ = tx.try_send(Ok(format!("{}\n", json!({"state":"approval","code":code}))));
        };
        tokio::select! {
            _=tx.closed()=>{},
            status=github::run(&app.paths,request.action,announce)=>{
                let event=status.unwrap_or_else(|_|json!({"state":"failed"}));
                let _=tx.try_send(Ok(format!("{event}\n")));
            }
        }
    });
    let body = Body::from_stream(ReceiverStream::new(rx));
    Ok(([(header::CONTENT_TYPE, "application/x-ndjson")], body).into_response())
}
