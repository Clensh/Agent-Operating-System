#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
use super::{Job, Report, Store, commands, verification};
use crate::{
    project::resolve,
    system::{Metrics, Paths, Sampler},
};
use anyhow::{Context, Result};
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{
    fs,
    time::{Duration, Instant},
};
use tokio::{net::UnixDatagram, time};

pub async fn execute(job: &Job, paths: &Paths, store: &Store, metrics: &Metrics) -> Result<Report> {
    execute_slots(job, paths, store, metrics.parallelism()).await
}

async fn execute_slots(job: &Job, paths: &Paths, store: &Store, slots: usize) -> Result<Report> {
    let root = resolve(&paths.projects, &job.project)?;
    if job.task == super::Task::Ci {
        return pipeline(job, paths, store, &root).await;
    }
    let limit = if job.task.is_test() {
        Duration::from_millis(crate::run::ci::DEFAULT_TEST_MS)
    } else {
        Duration::from_secs(120)
    };
    let mut log = String::new();
    let steps = commands::plan(job.task, &root, slots, tokio::process::Command::new)?;
    let deadline = Instant::now() + limit;
    let testing = job.task.is_test();
    let before = testing.then(|| verification::observe(&root)).flatten();
    verification::validate(job.expected_sha256.as_deref(), before.as_ref())?;
    for mut cmd in steps {
        if job.task.is_test() {
            crate::run::hint_threads(&mut cmd, slots);
        }
        if store.stopping(&job.id)? {
            return Ok(Report::new(false, "Cancelled before start"));
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(Report::new(false, format!("{log}Time limit exceeded")));
        };
        let cancel = cancellation(store, &job.id);
        let mut output = crate::command::step(cmd, &root, remaining, cancel).await?;
        super::no_tests::validate(job.task, &mut output);
        log.push_str(&format!(
            "{}\n{}{}\n",
            output.reason, output.stdout, output.stderr
        ));
        if !output.ok {
            return Ok(Report::new(false, log));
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

async fn cancellation(store: &Store, id: &str) {
    loop {
        // Subscribe first so a committed cancellation cannot land in a
        // gap between reading the database and waiting for the wakeup.
        let changed = store.cancellations.notified();
        if store.stopping(id).unwrap_or(true) {
            break;
        }
        let _ = time::timeout(Duration::from_secs(2), changed).await;
    }
}

async fn pipeline(
    job: &Job,
    paths: &Paths,
    store: &Store,
    root: &std::path::Path,
) -> Result<Report> {
    use crate::run::ci;
    let expected = job
        .expected_sha256
        .as_deref()
        .context("missing CI fingerprint")?;
    if store.stopping(&job.id)? {
        return Ok(Report::new(false, "Cancelled before start"));
    }
    let progress = ci::progress::Progress::new(paths, &job.id);
    let task = ci::run(root, paths, ci::Options::guarded(expected, &progress));
    let value = tokio::select! {
        result=task=>result?,
        _=progress.publish()=>unreachable!(),
        _=cancellation(store,&job.id)=>return Ok(Report::new(false,"Cancelled")),
        // The scheduler enforces the manifest deadline. Give it time to
        // close pipes, recheck inputs and preserve diagnostics at the maximum.
        _=time::sleep(Duration::from_millis(ci::MAX_TEST_MS + 30_000))=>return Ok(Report::new(false,"Time limit exceeded")),
    };
    let ok = value["ok"] == true
        && value["scope"]["full"] == true
        && value["checked_sha256"] == expected
        && value["preparation_only"] == false;
    let mut report = Report::new(ok, ci::summary(&value));
    report.pipeline = ci::progress::Progress::finished(&value);
    report.usage = progress.meter.as_ref().and_then(|meter| meter.finish());
    if ok {
        report.verified = Some(expected.to_owned());
    }
    Ok(report)
}

async fn timed(job: Job, paths: &Paths, status: &Store, slots: usize) -> (String, Report, usize) {
    let started = Instant::now();
    let mut result = execute_slots(&job, paths, status, slots)
        .await
        .unwrap_or_else(|e| Report::new(false, format!("{e:#}")));
    result.elapsed_ms = started.elapsed().as_millis().try_into().ok();
    (job.id, result, slots)
}

fn claim(store: &mut Store, m: &Metrics, active: usize, free: usize) -> Result<Vec<(Job, usize)>> {
    let mut ready = Vec::new();
    for _ in 0..free {
        let Some(job) = store.claim_for_worker(m, active + free)? else {
            break;
        };
        let pipeline = job.task == super::Task::Ci;
        ready.push((job, 1));
        if pipeline {
            break;
        }
    }
    // A native compiler can absorb spare slots. Scripts and read-only Git
    // jobs keep one each. CI reserves the machine and schedules its own DAG.
    let mut spare = free - ready.len();
    let mut elastic: Vec<_> = ready
        .iter_mut()
        .filter(|(job, _)| job.task.is_test() && !super::Task::SCRIPTS.contains(&job.task))
        .collect();
    if !elastic.is_empty() {
        let mut i = 0;
        while spare > 0 {
            elastic[i].1 += 1;
            spare -= 1;
            i = (i + 1) % elastic.len();
        }
    }
    Ok(ready)
}

pub async fn run_worker(paths: Paths) -> Result<()> {
    let lease = super::change::acquire(&paths.run)?;
    let socket = paths.run.join("wakeup.sock");
    if socket.try_exists()? {
        fs::remove_file(&socket)?
    }
    let mut store = Store::open(&paths.database())?;
    if store.recover()? > 0 {
        super::change::signal(&lease);
    }
    let status = Store::attach(&paths.database(), false)?;
    let wake = UnixDatagram::bind(socket)?;
    let mut sampler = Sampler::default();
    let mut buf = [0; 1];
    let mut running = FuturesUnordered::new();
    let mut used = 0;
    const FIRST_RECHECK: Duration = Duration::from_millis(125);
    let mut backoff = FIRST_RECHECK;
    loop {
        let mut held = false;
        if store.waiting()? && !paths.draining() {
            let metrics = sampler.measure_worker(&paths.projects);
            let room = metrics
                .parallelism()
                .min(crate::system::build_cap())
                .saturating_sub(used);
            let ready = claim(&mut store, &metrics, running.len(), room)?;
            if !ready.is_empty() {
                super::change::signal(&lease);
            }
            for (job, slots) in ready {
                running.push(timed(job, &paths, &status, slots));
                used += slots;
            }
            held = running.is_empty() && metrics.restriction().is_some();
        }
        // A released resource hold has no socket notification or running
        // child to wake us. Keep the slow lost-datagram fallback at idle.
        let recheck = if held {
            let delay = backoff;
            backoff = (backoff * 2).min(Duration::from_secs(1));
            delay
        } else {
            backoff = FIRST_RECHECK;
            Duration::from_secs(8)
        };
        tokio::select! {
            Some((id,result,slots))=running.next(),if !running.is_empty()=>{
                used-=slots;
                store.finish(&id,&result)?;
                super::change::signal(&lease);
                store.compact()?;
            }
            received=wake.recv(&mut buf)=> {
                if received?==1 && buf[0]==super::CANCEL {
                    // A datagram only prompts a read. SQLite owns the decision.
                    status.cancellations.notify_waiters();
                    super::change::signal(&lease);
                }
            }
            _=time::sleep(recheck)=>{}
        }
    }
}
