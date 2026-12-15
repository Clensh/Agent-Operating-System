//! Explicit terminal operations. Never start, cancel or replay project code
//! through read-only model tools. A client can operate only in its project.
use super::{Job, Store, Submit, Task};
use crate::system::Paths;
use anyhow::{Context, Result, bail, ensure};
use std::time::Duration;

pub const HELP: &str = "  aos check <ci|map|diff|git|RUNNER> [--id UUID] [--expect SHA256]
  aos jobs
  aos job UUID
  aos wait UUID [SECONDS]
  aos cancel UUID";

fn request(project: String, args: &[String]) -> Result<Submit> {
    let task = match args.first().map(String::as_str) {
        Some("ci") => Task::Ci,
        Some("git") => Task::VerifyGit,
        Some("diff") => Task::CheckDiff,
        Some("map") => Task::Map,
        other => super::CHECKS
            .iter()
            .find(|r| r.name.strip_prefix("test_") == other)
            .map(|r| r.task)
            .context("unknown runner, see aos capabilities")?,
    };
    let (mut id, mut expected_sha256) = (None, None);
    for pair in args[1..].chunks(2) {
        let [key, value] = pair else {
            bail!("missing option value")
        };
        match key.as_str() {
            "--id" if id.is_none() => id = Some(value.clone()),
            "--expect" if expected_sha256.is_none() => expected_sha256 = Some(value.clone()),
            _ => bail!("unknown or duplicate check option"),
        }
    }
    Ok(Submit {
        id: id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        task,
        project,
        expected_sha256,
    })
}

pub(super) fn lookup(store: &Store, project: &str, id: &str) -> Result<Job> {
    store
        .get(id)?
        .filter(|job| job.project == project)
        .context("unknown job for this project")
}

pub fn run(action: &str, args: &[String]) -> Result<()> {
    let paths = Paths::from_env();
    let name = super::workspace(&paths, &std::env::current_dir()?)?;
    let mut store = Store::attach(&paths.database(), matches!(action, "check" | "cancel"))
        .context("cannot open the Agent OS workstation queue")?;
    let job = match action {
        "check" => {
            let mut req = request(name, args)?;
            if req.task == Task::Ci && req.expected_sha256.is_none() {
                req.expected_sha256 = crate::project::Git
                    .fingerprint(&std::env::current_dir()?)?
                    .sha256;
            }
            store.enqueue(&paths, &req)?
        }
        "jobs" if args.is_empty() => {
            println!("{}", serde_json::to_string(&store.project_jobs(&name)?)?);
            return Ok(());
        }
        "job" | "wait" | "cancel" if args.len() == 1 || (action == "wait" && args.len() == 2) => {
            let id = args[0].as_str();
            let mut job = lookup(&store, &name, id)?;
            if action == "cancel" {
                ensure!(
                    store.request_cancel(&paths, id)?,
                    "job already finished or stopping"
                );
                job = lookup(&store, &name, id)?;
            }
            // Read-only, with no transaction held between samples. A client
            // disconnect leaves the single server-side operation untouched.
            let seconds = args
                .get(1)
                .map(|arg| arg.parse::<u64>())
                .transpose()?
                .unwrap_or(30);
            ensure!(
                (1..=10_800).contains(&seconds),
                "wait time must be 1–10800 seconds"
            );
            let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
            let mut watch = None;
            if action == "wait" && job.ended.is_none() {
                watch = super::change::listen(&paths.run);
                // A commit could land between the first lookup and subscription.
                if watch.is_some() {
                    job = lookup(&store, &name, id)?;
                }
            }
            let mut pause = Duration::from_millis(25);
            while action == "wait" && job.ended.is_none() {
                let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                else {
                    break;
                };
                super::change::pause(&mut watch, pause.min(remaining));
                pause = (pause * 2).min(Duration::from_secs(1));
                job = lookup(&store, &name, id)?;
            }
            job
        }
        _ => bail!("usage:\n{HELP}"),
    };
    println!("{}", serde_json::to_string(&job)?);
    ensure!(
        action != "wait" || job.state == "passed",
        "job {}",
        job.state
    );
    Ok(())
}
