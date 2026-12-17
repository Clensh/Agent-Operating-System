//! Launch one existing test entry point without a manifest, a pipe reader or
//! a resident supervisor. The caller owns job cancellation, reports and timeouts.
use super::{Budget, Paths, manifest::MAX_LANES, pools::Workers, sdk::Bytes, toolchain::Toolchain};
use crate::run::{
    Plan, Step,
    admission::{Pool, Target},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{env, ffi::OsString, os::unix::process::CommandExt};

const USAGE: &str = "usage: aos ci exec [--plan] [--native-bytes] [--max-threads N] [--memory-mib N] [--worker-pool JSON] [--toolchain node24] -- COMMAND [ARG ...]";

#[derive(Default)]
struct Options {
    preview: bool,
    native_bytes: bool,
    max: Option<usize>,
    memory: Option<u64>,
    workers: Option<Workers>,
    toolchain: Option<Toolchain>,
}

impl Options {
    fn parse(flags: &[OsString]) -> Result<Self> {
        let mut options = Self::default();
        let mut args = flags.iter().map(|s| s.to_str().context(USAGE));
        while let Some(key) = args.next() {
            let mut value = || args.next().context(USAGE)?;
            match key? {
                "--plan" if !options.preview => options.preview = true,
                "--native-bytes" if !options.native_bytes => options.native_bytes = true,
                "--max-threads" if options.max.is_none() => {
                    let n = value()?.parse().context("invalid --max-threads")?;
                    ensure!((1..=MAX_LANES).contains(&n), "invalid --max-threads");
                    options.max = Some(n);
                }
                "--memory-mib" if options.memory.is_none() => {
                    options.memory = Some(value()?.parse().context("invalid --memory-mib")?);
                }
                "--worker-pool" if options.workers.is_none() => {
                    let raw = value()?;
                    ensure!(raw.len() <= 4096, "worker pool is too large");
                    let workers: Workers =
                        serde_json::from_str(raw).context("invalid --worker-pool")?;
                    ensure!(!workers.adaptive, "adaptive pools require aos ci run");
                    options.workers = Some(workers);
                }
                "--toolchain" if options.toolchain.is_none() => {
                    options.toolchain = Some(Toolchain::parse(value()?)?);
                }
                _ => bail!(USAGE),
            }
        }
        Ok(options)
    }
}

/// Keep command arguments as OS strings. No JSON, Git discovery, shell
/// interpolation or project files are needed to budget this single step.
pub fn foreground(args: &[OsString]) -> Result<()> {
    let sep = args.iter().position(|s| s == "--").context(USAGE)?;
    let (flags, argv) = (&args[..sep], &args[sep + 1..]);
    let program = argv.first().filter(|s| !s.is_empty()).context(USAGE)?;
    let mut options = Options::parse(flags)?;
    let paths = Paths::from_env();
    ensure!(paths.mode().ci, "CI is disabled on this host");
    ensure!(!paths.draining(), "maintenance pending");
    let chain = options.toolchain.map(Toolchain::select).transpose()?;

    let mut step = Step {
        id: "exec".into(),
        argv: Vec::new(),
        memory_mib: options.memory,
        cwd: None,
        after: Vec::new(),
        threads: None,
        cpu_millicores: None,
        worker_tasks: None,
        worker_share: None,
        coordinator_tasks: 0,
        exclusive: None,
        timeout_ms: None,
    };
    step.validate()?;
    let mut target = if let Some(w) = &mut options.workers {
        // This parallel list is only used to recognize the ASCII placeholder.
        // Never feed a lossy spelling back to the program.
        step.argv = argv
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        w.target(&mut step, 0)?
    } else {
        Target::build(MAX_LANES)
    };
    let inherited = env::var("AOS_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0);
    target.max = target
        .max
        .min(options.max.unwrap_or(MAX_LANES))
        .min(inherited.unwrap_or(MAX_LANES));
    let plan = Plan {
        steps: vec![step],
        parallelism: Some(MAX_LANES),
        timeout_ms: None,
    };
    let budget = Budget::ci();
    let mut pool = Pool::new(&plan, budget)?;
    // Pool::new checked the full first-worker reservation. Charge each
    // extra worker through exactly the same allocator as a pipeline.
    pool.active.push(0);
    let targets = [target];
    pool.distribute(&[0], &targets);
    let allocation = pool.allocation(0);
    let n = allocation.threads;
    // Plan the same command we would execute. No argument, executable
    // path or inherited environment value is copied into the preview.
    let bytes = Bytes::new(options.native_bytes);
    let mut cmd = bytes.program(program, &argv[1..]);
    if options.preview {
        let mut info = json!({
            "preview":true, "budget":budget, "threads":n,
            "reserved_mib":allocation.memory_mib,
            "worker_pool":options.workers.as_ref().map(|w| w.report(allocation)),
            "limited_by":pool.worker_limit(0,&targets),
        });
        bytes.report(&mut info);
        println!("{info}");
        return Ok(());
    }

    bytes.apply(&mut cmd);
    let workers = options.workers.as_ref();
    for (index, value) in argv.iter().enumerate().skip(1) {
        let bound = workers.and_then(|w| w.argument(index, &plan.steps[0].argv[index], n));
        cmd.arg(bound.as_ref().unwrap_or(value));
    }
    // Preserve the caller's CI mode, reporter, environment and streams.
    Step::thread_env(&mut cmd, if workers.is_some() { 1 } else { n });
    if let Some(w) = workers {
        w.apply(&mut cmd, allocation);
    } else {
        cmd.env("AOS_THREADS", n.to_string());
    }
    if let Some(selected) = chain {
        selected.apply(&mut cmd);
    }
    Err(cmd.as_std_mut().exec()).context("cannot start CI command")
}
