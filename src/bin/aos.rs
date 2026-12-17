#[path = "aos/queries.rs"]
mod queries;
use agent_os::{VERSION, protocol, tools::Toolset};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    env,
    io::{self, Read},
};

fn input_bytes() -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(protocol::MAX_REQUEST + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= protocol::MAX_REQUEST,
        "request too large"
    );
    Ok(bytes)
}

fn input() -> Result<serde_json::Value> {
    serde_json::from_slice(&input_bytes()?)
        .context("expected a JSON object on stdin, see aos guide")
}

fn main() -> Result<()> {
    let argv: Vec<_> = env::args_os().skip(1).collect();
    if let [group, action, rest @ ..] = &argv[..]
        && group == "ci"
        && action == "exec"
    {
        return agent_os::run::ci::foreground(rest);
    }
    let mut args = argv
        .into_iter()
        .map(|s| {
            s.into_string()
                .ok()
                .context("expected UTF-8 command arguments")
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter();
    let command = args.next().unwrap_or_else(|| "help".into());
    let mut tools = if command == "mcp" {
        Toolset::new(env::current_dir()?)
    } else {
        Toolset::once(env::current_dir()?)
    };
    let (name, params) = match command.as_str() {
        "with" => return agent_os::run::ci::launch(&args.collect::<Vec<_>>()),
        "ci" => return agent_os::run::ci::terminal(&args.collect::<Vec<_>>()),
        "mode" => {
            ensure!(
                args.next().is_none(),
                "use agent-mode as administrator to switch modes"
            );
            let mode = agent_os::system::Paths::from_env().mode();
            println!("{}", serde_json::to_string(&mode)?);
            return Ok(());
        }
        "resources" => ("host_resources", json!({})),
        "capabilities" => ("workspace_capabilities", json!({})),
        "tools" => {
            let list = if let Some(name) = args.next() {
                ensure!(args.next().is_none(), "expected aos tools [TOOL]");
                agent_os::tools::definition(&name).context("unknown tool, see aos tools")?
            } else {
                serde_json::Value::Object(
                    agent_os::tools::descriptions()
                        .map(|(name, description)| (name.to_owned(), description.into()))
                        .collect(),
                )
            };
            println!("{}", serde_json::to_string_pretty(&list)?);
            return Ok(());
        }
        "call" => {
            let name = args
                .next()
                .context("expected aos call TOOL < arguments.json")?;
            ensure!(
                args.next().is_none(),
                "expected aos call TOOL < arguments.json"
            );
            let params = input()?;
            ensure!(params.is_object(), "expected an argument object on stdin");
            let value = tools.call(&name, &params)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
            return Ok(());
        }
        "batch" => ("batch", input()?),
        "plan" => {
            ensure!(args.next().is_none(), "expected aos plan < plan.json");
            return agent_os::run::terminal(input()?, true);
        }
        "diagnose" => {
            let input = match args.next() {
                Some(id) if args.next().is_none() => json!({"job_id":id}),
                None => json!({"log":String::from_utf8_lossy(&input_bytes()?)}),
                _ => bail!("expected aos diagnose [JOB_ID]"),
            };
            ("build_diagnostics", input)
        }
        "run" => {
            let preview = match args.next().as_deref() {
                None => false,
                Some("--plan") if args.next().is_none() => true,
                _ => bail!("expected aos run [--plan]"),
            };
            return agent_os::run::terminal(input()?, preview);
        }
        "update" => {
            let paths = agent_os::system::Paths::from_env();
            let action = args.next().context("expected aos update status or check")?;
            ensure!(args.next().is_none(), "unexpected update arguments");
            let result = match action.as_str() {
                "status" => paths
                    .update_details()
                    .context("no update status available")?,
                "check" => json!({"requested":true, "new":paths.request_update()?}),
                _ => bail!("expected aos update status or check"),
            };
            println!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }
        "github" => return agent_os::system::github::terminal(&args.collect::<Vec<_>>()),
        "desktop" | "browser" | "inspect" => {
            return agent_os::system::terminal::host(&command, &args.collect::<Vec<_>>());
        }
        "edit" | "patch" => {
            let apply = match args.next().as_deref() {
                None => false,
                Some("--apply") if args.next().is_none() => true,
                _ => bail!("expected aos {command} [--apply]"),
            };
            let execute = if command == "edit" {
                agent_os::project::edit_file
            } else {
                agent_os::project::patch
            };
            let result = execute(&env::current_dir()?, input()?, apply)?;
            println!("{result}");
            return Ok(());
        }
        "guide" => {
            print!("{}", include_str!("guide.txt"));
            return Ok(());
        }
        "check" | "jobs" | "job" | "wait" | "cancel" => {
            return agent_os::jobs::cli::run(&command, &args.collect::<Vec<_>>());
        }
        "activity" => {
            let paths = agent_os::system::Paths::from_env();
            let activity = paths.activity()?;
            let db = rusqlite::Connection::open_with_flags(
                paths.database(),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            db.busy_timeout(std::time::Duration::from_secs(2))?;
            db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
            let jobs: i64 =
                db.query_row("SELECT count(*) FROM jobs WHERE ended IS NULL", [], |row| {
                    row.get(0)
                })?;
            println!(
                "{}",
                json!({"turns":activity.active, "sessions":activity.sessions, "jobs":jobs})
            );
            return Ok(());
        }
        "worktree" => {
            let name = args.next().context("expected worktree name")?;
            let result = agent_os::project::worktree(&env::current_dir()?, &name)?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }
        "pr" => {
            let result = agent_os::project::pull_request(&env::current_dir()?)?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }
        "mcp" => {
            ensure!(
                agent_os::system::Paths::from_env().mode().agents,
                "agent services disabled"
            );
            return protocol::stdio(&mut tools);
        }
        "version" | "--version" => {
            println!("Agent OS {VERSION}");
            return Ok(());
        }
        "-h" | "--help" | "help" => {
            println!(
                "Agent OS {VERSION} · terminal tools\n  aos guide\n  aos mode\n  aos github login | status | clone OWNER/REPO [NAME]\n  aos ci init [--scratch-mib N] [--toolchain node24] [RUNNER ...]\n  aos ci exec [--plan] [--native-bytes] [--max-threads N] [--memory-mib N] [--worker-pool JSON] [--toolchain node24] -- COMMAND [ARG ...]\n  aos ci browsers ENGINE [ENGINE ...]\n  aos ci sdk [--include | --object | --library | --json-library | --records-library | --node-preload]\n  aos ci reduce OP[,OP...] COUNT MAX_MIB\n  aos ci assert-json COUNT MAX_MIB [--sequence]\n  aos ci assert-records COUNT MAX_MIB [--nul]\n  aos with node24 -- COMMAND [ARG ...]\n  aos ci plan [--base REF]\n  aos ci prime [--patch < edits.json]\n  aos ci run [--fresh] [--expect SHA256] [--base REF] [--summary]\n  aos capabilities\n  aos tools [TOOL]\n  aos call TOOL < arguments.json\n  aos resources\n  aos batch < request.json\n  aos plan < plan.json\n  aos run [--plan] < plan.json\n  aos edit [--apply] < edit.json\n  aos patch [--apply] < edits.json\n  aos inspect [--wait-index] PATH LINE COLUMN [SHA256]\n  aos desktop --help\n  aos browser --help\n  aos update status | check"
            );
            println!(
                "Agent OS {VERSION} · run from a Git working directory\n  aos map\n  aos storage [DIRECTORY [AREA]]\n  aos packages [DIRECTORY [OFFSET INVENTORY_SHA256]]\n  aos test-plan\n  aos diagnose [JOB_ID]  (or pipe a log on stdin)\n  aos tree [DIRECTORY] [CURSOR]\n  aos find TEXT\n  aos grep TEXT [DIRECTORY] [CURSOR]\n  aos read PATH [FIRST_LINE [SHA256]]\n  aos symbols NAME [DIRECTORY] [CURSOR]\n  aos refs NAME [DIRECTORY] [CURSOR]\n  aos trace NAME[,NAME...] [DIRECTORY] [CURSOR]\n  aos context PATH\n  aos deps PATH [SHA256]\n  aos impact PATH [DEPTH [DIRECTORY [SHA256]]]\n  aos outline PATH [OFFSET SHA256]\n  aos duplicates PATH START END [DIRECTORY [CURSOR [SHA256]]]\n  aos lines PATH 1-3,9 [SHA256]\n  aos history [PATH]\n  aos blame PATH [LINE [COUNT [SHA256]]]\n  aos hunks PATH [staged|unstaged [OFFSET PATCH_SHA256]]\n  aos git\n  aos compare BASE [TIP]\n  aos fingerprint\n  aos evidence\n  aos review\n  aos worktree NAME\n  aos pr\n  aos mcp\n{}",
                agent_os::jobs::cli::HELP
            );
            return Ok(());
        }
        _ => queries::parse(&command, args)?,
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&tools.call(name, &params)?)?
    );
    Ok(())
}
