use agent_os::{VERSION, protocol, tools::Toolset};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    env,
    io::{self, Read},
};

fn input() -> Result<serde_json::Value> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(protocol::MAX_REQUEST + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= protocol::MAX_REQUEST,
        "request too large"
    );
    serde_json::from_slice(&bytes).context("expected a JSON object on stdin, see aos guide")
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    let mut tools = if command == "mcp" {
        Toolset::new(env::current_dir()?)
    } else {
        Toolset::once(env::current_dir()?)
    };
    let (name, params) = match command.as_str() {
        "resources" => ("host_resources", json!({})),
        "capabilities" => ("workspace_capabilities", json!({})),
        "batch" => ("batch", input()?),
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
        "desktop" | "browser" | "inspect" => {
            return agent_os::system::terminal::host(&command, &args.collect::<Vec<_>>());
        }
        "edit" => {
            let apply = match args.next().as_deref() {
                None => false,
                Some("--apply") if args.next().is_none() => true,
                _ => bail!("expected aos edit [--apply]"),
            };
            let result = agent_os::project::edit_file(&env::current_dir()?, input()?, apply)?;
            println!("{result}");
            return Ok(());
        }
        "guide" => {
            print!("{}", include_str!("guide.txt"));
            return Ok(());
        }
        "map" => ("project_map", json!({})),
        "tree" => (
            "directory_tree",
            json!({"path":args.next(),"cursor":args.next()}),
        ),
        "review" => ("git_review", json!({})),
        "find" => ("find_files", json!({"query":args.next()})),
        "grep" | "symbols" | "refs" => {
            let tool = match command.as_str() {
                "grep" => "search_code",
                "symbols" => "find_symbols",
                _ => "find_references",
            };
            (
                tool,
                json!({"query":args.next(),"directory":args.next(),"cursor":args.next()}),
            )
        }
        "trace" => {
            let names = args
                .next()
                .context("expected comma-separated identifiers")?;
            (
                "trace_symbols",
                json!({
                    "symbols": names.split(',').collect::<Vec<_>>(),
                    "directory":args.next(), "cursor":args.next()
                }),
            )
        }
        "context" => ("file_context", json!({"path":args.next()})),
        "outline" => (
            "file_outline",
            json!({"path":args.next(),
            "offset":args.next().map(|n|n.parse::<u64>()).transpose()?, "expected_sha256":args.next()}),
        ),
        "history" => ("git_history", json!({"path":args.next()})),
        "evidence" => ("verification_status", json!({})),
        "fingerprint" => ("git_fingerprint", json!({})),
        "git" => ("git_state", json!({})),
        "check" | "jobs" | "job" | "wait" | "cancel" => {
            return agent_os::jobs::cli::run(&command, &args.collect::<Vec<_>>());
        }
        "activity" => {
            let paths = agent_os::system::Paths::from_env();
            let activity = agent_os::system::t3::activity(&paths.home)?;
            let db = rusqlite::Connection::open_with_flags(
                paths.database(),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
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
        "read" => {
            let path = args.next().context("expected a file path")?;
            let first = args
                .next()
                .map(|s| s.parse::<u64>())
                .transpose()?
                .unwrap_or(1);
            let mut params = json!({"path":path,"start":first});
            if let Some(hash) = args.next() {
                params["expected_sha256"] = json!(hash);
            }
            ("read_excerpt", params)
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
        "mcp" => return protocol::serve(io::stdin().lock(), io::stdout().lock(), &mut tools),
        "version" | "--version" => {
            println!("Agent OS {VERSION}");
            return Ok(());
        }
        "-h" | "--help" | "help" => {
            println!(
                "Agent OS {VERSION} · terminal tools\n  aos guide\n  aos capabilities\n  aos resources\n  aos batch < request.json\n  aos run [--plan] < plan.json\n  aos edit [--apply] < edit.json\n  aos inspect PATH LINE COLUMN [SHA256]\n  aos desktop --help\n  aos browser --help\n  aos update status | check"
            );
            println!(
                "Agent OS {VERSION} · run from a Git working directory\n  aos map\n  aos tree [DIRECTORY] [CURSOR]\n  aos find TEXT\n  aos grep TEXT [DIRECTORY] [CURSOR]\n  aos read PATH [FIRST_LINE [SHA256]]\n  aos symbols NAME [DIRECTORY] [CURSOR]\n  aos refs NAME [DIRECTORY] [CURSOR]\n  aos trace NAME[,NAME...] [DIRECTORY] [CURSOR]\n  aos context PATH\n  aos outline PATH [OFFSET SHA256]\n  aos history [PATH]\n  aos git\n  aos fingerprint\n  aos evidence\n  aos review\n  aos worktree NAME\n  aos pr\n  aos mcp\n{}",
                agent_os::jobs::cli::HELP
            );
            return Ok(());
        }
        _ => bail!("unknown command, try aos --help"),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&tools.call(name, &params)?)?
    );
    Ok(())
}
