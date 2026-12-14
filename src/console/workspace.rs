use super::{Api, App, Code, Error};
use crate::{project::resolve, tools::Toolset};
use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::Semaphore;

type Project = Arc<Mutex<Toolset>>;

pub(super) struct Cache {
    recent: Mutex<VecDeque<(String, Project)>>,
    budget: Arc<Semaphore>,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            recent: Mutex::default(),
            budget: Arc::new(Semaphore::new(2)),
        }
    }
}

impl Cache {
    pub(super) fn release_expired(&self) {
        let Ok(recent) = self.recent.try_lock() else {
            return;
        };
        for (_, project) in recent.iter() {
            if let Ok(mut tools) = project.try_lock() {
                tools.release_expired();
            }
        }
    }

    fn get(&self, parent: &Path, name: &str) -> Api<Project> {
        let root = resolve(parent, name).map_err(|_| Error::invalid())?;
        let mut entries = self.recent.lock().map_err(|_| Error::busy())?;
        let project = entries
            .iter()
            .position(|(n, _)| n == name)
            .and_then(|i| entries.remove(i))
            .map(|(_, p)| p)
            .unwrap_or_else(|| Arc::new(Mutex::new(Toolset::new(root))));
        entries.push_front((name.into(), project.clone()));
        entries.truncate(3);
        Ok(project)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Call {
    project: String,
    tool: String,
    args: Value,
}

fn permit(app: &App) -> Api<tokio::sync::OwnedSemaphorePermit> {
    app.workspaces
        .budget
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            Error(
                Code::TOO_MANY_REQUESTS,
                "Project tools are busy. Try again.",
            )
        })
}

pub(super) async fn capabilities(State(app): State<App>) -> Api {
    let permit = permit(&app)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        Json(crate::system::capabilities(&app.paths.projects))
    })
    .await
    .map_err(|_| Error::busy())
}

pub(super) async fn tool(State(app): State<App>, Json(req): Json<Call>) -> Api {
    let permit = permit(&app)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let project = app.workspaces.get(&app.paths.projects, &req.project)?;
        let mut tools = project.lock().map_err(|_| Error::busy())?;
        tools.call(&req.tool, &req.args).map(Json).map_err(|_| {
            Error(
                Code::UNPROCESSABLE_ENTITY,
                "Cannot inspect this project, path or query.",
            )
        })
    })
    .await
    .map_err(|_| Error::busy())?
}

pub(super) async fn projects(State(app): State<App>) -> Api {
    tokio::task::spawn_blocking(move || {
        let parent = &app.paths.projects;
        let mut projects: Vec<String> = fs::read_dir(parent)
            .map_err(|_| Error::busy())?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| resolve(parent, n).is_ok_and(|d| d.join(".git").exists()))
            .take(256)
            .collect();
        projects.sort();
        Ok(Json(json!(projects)))
    })
    .await
    .map_err(|_| Error::busy())?
}
