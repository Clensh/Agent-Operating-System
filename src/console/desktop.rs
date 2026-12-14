use super::{Api, App, Code, Error};
use axum::{
    Json,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::HeaderMap,
    response::Response,
};
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Start,
    Stop,
    Attach,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Control {
    action: Action,
    #[serde(default)]
    confirmed: bool,
}

/// Read the live request and readiness markers. The dashboard's general
/// sample can be up to 15 seconds old when no event stream is open.
pub(super) async fn status(State(app): State<App>) -> Api {
    Ok(Json(json!({"state":app.paths.desktop_state()})))
}

pub(super) async fn control(State(app): State<App>, Json(req): Json<Control>) -> Api {
    let _guard = app.actions.lock().await;
    if !app.paths.mode().agents {
        return Err(Error(Code::CONFLICT, "Desktop is disabled on this host."));
    }
    let run = &app.paths.run;
    let request = run.join("desktop.requested");
    match req.action {
        Action::Start => {
            if app.paths.draining() {
                return Err(Error(Code::CONFLICT, "Maintenance pending."));
            }
            app.paths.request_desktop(true).map_err(|_| Error::busy())?;
        }
        Action::Stop => {
            if !req.confirmed {
                return Err(Error(
                    Code::CONFLICT,
                    "Confirm closing all desktop applications.",
                ));
            }
            app.paths
                .request_desktop(false)
                .map_err(|_| Error::busy())?;
        }
        Action::Attach => {
            if !request.exists() || !run.join("desktop.ready").exists() {
                return Err(Error(Code::CONFLICT, "Desktop is not ready."));
            }
            return Ok(Json(json!({"ticket":app.auth.issue("rfb",15)})));
        }
    }
    Ok(Json(json!({"ok":true})))
}

pub(super) async fn attach(
    State(app): State<App>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Api<Response> {
    let ticket = headers
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .and_then(|p| p.split(',').map(str::trim).find(|s| s.starts_with("rfb.")))
        .unwrap_or_default();
    if !app.consume(ticket, "rfb", 15).await {
        return Err(Error(Code::UNAUTHORIZED, "Desktop ticket expired."));
    }
    let socket = app.paths.run.join("rfb.sock");
    Ok(ws
        .protocols(["binary"])
        .max_message_size(1024 * 1024)
        .max_frame_size(1024 * 1024)
        .on_upgrade(move |ws| bridge(ws, socket)))
}

/// Forward raw RFB as binary frames. Backpressure from either peer bounds
/// memory. Closing this connection leaves the desktop process running.
async fn bridge(mut ws: WebSocket, socket: PathBuf) {
    let Ok(mut rfb) = UnixStream::connect(socket).await else {
        return;
    };
    let mut buffer = vec![0; 64 * 1024];
    loop {
        tokio::select! {
            data=ws.recv()=>match data{
                Some(Ok(Message::Binary(bytes)))=>if rfb.write_all(&bytes).await.is_err(){break},
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>continue,
                _=>break,
            },
            data=rfb.read(&mut buffer)=>match data {
                Ok(0)|Err(_)=>break,
                Ok(n)=>if ws.send(Message::Binary(buffer[..n].to_vec().into())).await.is_err(){break},
            }
        }
    }
}
