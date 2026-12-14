use super::{Job, Report, Store, commands, verification};
use crate::{
    project::resolve,
    system::{Metrics, Paths, Sampler},
};
use anyhow::{Context, Result};
use std::{
    fs,
    time::{Duration, Instant},
};
use tokio::{net::UnixDatagram, time};

pub async fn execute(job: &Job, paths: &Paths, store: &Store, metrics: &Metrics) -> Result<Report> {
    let root = resolve(&paths.projects, &job.project)?;
    let limit = Duration::from_secs(if job.task.is_test() { 1200 } else { 120 });
    let mut log = String::new();
    let steps = commands::plan(job.task, &root, metrics.parallelism())?;
    let deadline = Instant::now() + limit;
    let testing = job.task.is_test();
    let before = testing.then(|| verification::observe(&root)).flatten();
    verification::validate(job.expected_sha256.as_deref(), before.as_ref())?;
    for cmd in steps {
        if store.stopping(&job.id)? {
            return Ok(Report::new(false, "Cancelled before start"));
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(Report::new(false, format!("{log}Time limit exceeded")));
        };
        let cancel = async {
            loop {
                time::sleep(Duration::from_millis(200)).await;
                if store.stopping(&job.id).unwrap_or(true) {
                    break;
                }
            }
        };
        let output = crate::command::step(cmd, &root, remaining, cancel).await?;
        log.push_str(&format!(
            "{}\n{}{}\n",
            output.reason, output.stdout, output.stderr
        ));
        if !output.ok {
            return Ok(Report::new(false, log));
        }
        if let Some(reason) = super::no_tests::rejection(job.task, &output.stdout, output.clipped) {
            return Ok(Report::new(false, format!("{reason}\n{log}")));
        }
    }
    if testing {
        return Ok(verification::compare(
            before,
            verification::observe(&root),
            job.expected_sha256.is_some(),
            log,
        ));
    }
    Ok(Report::new(true, log))
}

pub async fn run_worker(paths: Paths) -> Result<()> {
    let lease = fs::File::create(paths.run.join("worker.lock"))?;
    lease.try_lock().context("another worker is active")?;
    let socket = paths.run.join("wakeup.sock");
    if socket.try_exists()? {
        fs::remove_file(&socket)?
    }
    let mut store = Store::open(&paths.database())?;
    store.recover()?;
    // Both health checks and clients use the socket as a readiness signal.
    // Publish it only after the schema and any interrupted jobs are durable.
    let wake = UnixDatagram::bind(socket)?;
    let mut sampler = Sampler::default();
    let mut buf = [0; 1];
    loop {
        // A datagram wakes pending work immediately. The timeout covers a
        // lost wakeup, without taking a write lock or sampling an idle host.
        if !store.waiting()? {
            let _ = time::timeout(Duration::from_secs(8), wake.recv(&mut buf)).await;
            continue;
        }
        let metrics = sampler.measure_worker(&paths.projects);
        if !paths.draining()
            && let Some(job) = store.claim_eligible(&metrics)?
        {
            let started = Instant::now();
            let mut result = execute(&job, &paths, &store, &metrics)
                .await
                .unwrap_or_else(|e| Report::new(false, format!("{e:#}")));
            result.elapsed_ms = started.elapsed().as_millis().try_into().ok();
            store.finish(&job.id, &result)?;
            store.compact()?;
            continue;
        }
        let _ = time::timeout(Duration::from_secs(8), wake.recv(&mut buf)).await;
    }
}
