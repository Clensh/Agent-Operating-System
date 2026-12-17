//! Private console. The only listener inherited by the VPS service is a Unix
//! domain socket. Trusted clients reach it by forwarding their SSH connection.
mod api;
mod assets;
mod auth;
mod desktop;
mod feed;
mod github;
mod workspace;
use crate::{jobs::Store, system::Paths};
use anyhow::Result;
use auth::Auth;
use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::StatusCode as Code,
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::{Semaphore, watch};
use tower_http::services::{ServeDir, ServeFile};

#[derive(Clone)]
struct App {
    paths: Arc<Paths>,
    db: Arc<Mutex<Store>>,
    reader: Arc<Mutex<Store>>,
    auth: Arc<Auth>,
    samples: Arc<watch::Receiver<feed::Reading>>,
    refresh: Arc<tokio::sync::Notify>,
    history: Arc<Mutex<std::collections::VecDeque<feed::Point>>>,
    pairing: Arc<Semaphore>,
    workspaces: Arc<workspace::Cache>,
    actions: Arc<tokio::sync::Mutex<()>>,
}

impl App {
    async fn database<F, T>(&self, f: F) -> Api<T>
    where
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = db.lock().map_err(|_| Error::busy())?;
            f(&mut store).map_err(|_| Error::busy())
        })
        .await
        .map_err(|_| Error::busy())?
    }

    async fn read_database<F, T>(&self, f: F) -> Api<T>
    where
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.reader.clone();
        tokio::task::spawn_blocking(move || {
            let store = db.lock().map_err(|_| Error::busy())?;
            f(&store).map_err(|_| Error::busy())
        })
        .await
        .map_err(|_| Error::busy())?
    }
}

struct Error(Code, &'static str);
type Api<T = Json<Value>> = std::result::Result<T, Error>;
impl Error {
    fn busy() -> Self {
        Self(
            Code::SERVICE_UNAVAILABLE,
            "Service unavailable. Try again shortly.",
        )
    }
    fn invalid() -> Self {
        Self(Code::BAD_REQUEST, "Invalid request or unavailable project.")
    }
    fn missing() -> Self {
        Self(Code::NOT_FOUND, "No matching record.")
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

pub fn router(paths: Paths, key: Vec<u8>, web: PathBuf) -> Result<Router> {
    let (tx, samples) = watch::channel(feed::Reading::default());
    let db_path = paths.database();
    let db = Store::open(&db_path)?;
    let reader = Store::open_readonly(&db_path)?;
    let app = App {
        db: Arc::new(Mutex::new(db)),
        reader: Arc::new(Mutex::new(reader)),
        auth: Arc::new(Auth::new(key)?),
        paths: Arc::new(paths),
        samples: Arc::new(samples),
        refresh: Arc::default(),
        history: Arc::default(),
        pairing: Arc::new(Semaphore::new(1)),
        workspaces: Arc::default(),
        actions: Arc::default(),
    };
    feed::start(&app, tx);
    let protected = Router::new()
        .route("/api/status", get(feed::status))
        .route("/api/history", get(feed::history))
        .route("/api/events", get(feed::events))
        .route("/api/jobs", get(api::jobs).post(api::submit))
        .route("/api/jobs/{id}", get(api::details))
        .route("/api/jobs/{id}/log", get(api::live_log))
        .route("/api/jobs/{id}/cancel", post(api::cancel))
        .route("/api/projects", get(workspace::projects))
        .route("/api/capabilities", get(workspace::capabilities))
        .route("/api/tool", post(workspace::tool))
        .route("/api/t3", post(api::pair))
        .route("/api/desktop", get(desktop::status).post(desktop::control))
        .route("/api/providers", get(api::providers))
        .route("/api/update", post(api::update))
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            auth::authenticated,
        ));
    Ok(protected
        .route("/api/claim", post(auth::exchange))
        .route("/api/github", post(github::connect))
        .route("/api/desktop/socket", get(desktop::attach))
        .route(
            "/health",
            get(|| async { Json(json!({"version":crate::VERSION})) }),
        )
        .nest_service("/novnc", ServeDir::new("/opt/agent-os/sdk/novnc"))
        .route_service(
            "/wallpaper.svg",
            ServeFile::new(web.with_file_name("os").join("runtime/wallpaper.svg")),
        )
        .fallback_service(ServeDir::new(web))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(auth::perimeter))
        .with_state(app))
}
