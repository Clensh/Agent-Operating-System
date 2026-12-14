use super::{Job, Store, Task};
use crate::{
    project::resolve,
    system::{Metrics, Paths, Sampler},
};
use anyhow::{Context, Result, ensure};
use rustix::process::{Pid, Signal, kill_process_group};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    net::UnixDatagram,
    process::Command,
    time,
};

const LOG_BYTES: usize = 8192;
const GIT: &[&str] = &[
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "protocol.allow=never",
];
fn commands(task: Task, root: &Path, slots: usize) -> Result<Vec<Command>> {
    let git = |args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.args(GIT)
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        cmd
    };
    Ok(match task {
        Task::CheckDiff => vec![
            git(&["diff", "--check", "--no-ext-diff", "--no-textconv", "--"]),
            git(&[
                "diff",
                "--check",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--",
            ]),
        ],
        Task::VerifyGit => vec![git(&[
            "fsck",
            "--no-dangling",
            "--connectivity-only",
            "--no-progress",
        ])],
        Task::TestRust => {
            let slots = slots.min(crate::system::build_cap());
            ensure!(
                root.join("Cargo.toml").is_file() && root.join("Cargo.lock").is_file(),
                "Rust tests require Cargo.toml and Cargo.lock"
            );
            let mut cmd = Command::new("cargo");
            cmd.args(["test", "--locked", "--quiet", "--jobs", &slots.to_string()])
                .env("RUST_TEST_THREADS", slots.to_string())
                .env("CARGO_TERM_COLOR", "never");
            vec![cmd]
        }
        Task::Map => {
            let mut cmd = Command::new(std::env::current_exe()?.with_file_name("aos"));
            cmd.arg("map");
            vec![cmd]
        }
    })
}

/// Continue draining even after the cap. A noisy process must never hang on
/// a full pipe or grow the worker heap with unbounded output.
async fn collect(mut pipe: impl AsyncRead + Unpin) -> String {
    let mut buffer = [0; 4096];
    let mut data = vec![];
    let mut clipped = false;
    while let Ok(n) = pipe.read(&mut buffer).await {
        if n == 0 {
            break;
        }
        let take = n.min(LOG_BYTES - data.len());
        data.extend_from_slice(&buffer[..take]);
        clipped |= n > take;
    }
    let mut result = String::from_utf8_lossy(&data).into_owned();
    if clipped {
        result.push_str("\n[output truncated]")
    }
    result
}

async fn step(
    mut command: Command,
    root: &Path,
    store: &Store,
    id: &str,
    limit: Duration,
) -> Result<(bool, String)> {
    let mut child = command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .context("could not start task")?;
    let pid = Pid::from_raw(child.id().context("missing pid")? as i32).context("invalid pid")?;
    let mut stdout = tokio::spawn(collect(child.stdout.take().unwrap()));
    let mut stderr = tokio::spawn(collect(child.stderr.take().unwrap()));
    let cancel = async {
        loop {
            time::sleep(Duration::from_millis(200)).await;
            if store.stopping(id).unwrap_or(true) {
                break;
            }
        }
    };
    let (ok, reason) = tokio::select! {
        result=child.wait() => {
            let status=result?;
            (status.success(),status.to_string())
        },
        _=time::sleep(limit) => (false,"Time limit exceeded".into()),
        _=cancel => (false,"Cancelled".into()),
    };
    // These are finite commands. Clean up inherited pipes and accidental
    // background descendants. systemd additionally owns the entire cgroup.
    let _ = kill_process_group(pid, Signal::KILL);
    let _ = child.wait().await;
    let logs = time::timeout(Duration::from_millis(500), async {
        tokio::join!(&mut stdout, &mut stderr)
    })
    .await;
    let (a, b) = match logs {
        Ok((a, b)) => (a?, b?),
        Err(_) => {
            stdout.abort();
            stderr.abort();
            ("Log pipes remained open".into(), String::new())
        }
    };
    Ok((ok, format!("{reason}\n{a}{b}")))
}

pub async fn execute(
    job: &Job,
    paths: &Paths,
    store: &Store,
    metrics: &Metrics,
) -> Result<(bool, String)> {
    let root = resolve(&paths.projects, &job.project)?;
    let limit = Duration::from_secs(if job.task == Task::TestRust {
        1200
    } else {
        120
    });
    let mut log = String::new();
    for cmd in commands(job.task, &root, metrics.parallelism())? {
        if store.stopping(&job.id)? {
            return Ok((false, "Cancelled before start".into()));
        }
        let (ok, output) = step(cmd, &root, store, &job.id, limit).await?;
        log.push_str(&output);
        if !ok {
            return Ok((false, log));
        }
    }
    Ok((true, log))
}

pub async fn run_worker(paths: Paths) -> Result<()> {
    let lease = fs::File::create(paths.run.join("worker.lock"))?;
    lease.try_lock().context("another worker is active")?;
    let socket = paths.run.join("wakeup.sock");
    if socket.try_exists()? {
        fs::remove_file(&socket)?
    }
    let wake = UnixDatagram::bind(socket)?;
    let mut store = Store::open(&paths.database())?;
    store.recover()?;
    let mut sampler = Sampler::default();
    let mut buf = [0; 1];
    loop {
        let metrics = sampler.measure(&paths.projects);
        if !paths.draining()
            && let Some(job) = store.claim(metrics.restriction().is_none())?
        {
            let (ok, output) = execute(&job, &paths, &store, &metrics)
                .await
                .unwrap_or_else(|e| (false, format!("{e:#}")));
            store.finish(&job.id, ok, &output)?;
            store.compact()?;
            continue;
        }
        let _ = time::timeout(Duration::from_secs(8), wake.recv(&mut buf)).await;
    }
}
