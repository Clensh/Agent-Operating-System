"""Integration checks with a real ephemeral repository and private job database."""

import sqlite3
import subprocess
from pathlib import Path


def fixture(home, env):
    root = home / "Projects/work"
    root.mkdir(parents=True)
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
    schema = Path(__file__).resolve().parents[2] / "src/jobs/schema.sql"
    db = sqlite3.connect(home / "jobs.db")
    try:
        db.executescript(schema.read_text())
    finally:
        db.close()

    def git(*args):
        subprocess.run(["git", *args], env=env, cwd=root, check=True)

    git("init", "-q")
    (root / "src").mkdir()
    file = root / "src/lib.rs"
    declaration = "pub fn from_private_test_fixture(){}\n"
    file.write_text(declaration)
    git("add", "src/lib.rs")
    git(
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "base",
    )
    file.write_text(declaration + "fn demo(){from_private_test_fixture()}\n")
    return root


def exercise(root, call):
    health = call("host_resources")
    assert health["workspace_free_bytes"] > 0 and health["cpu_cores"] >= 1
    env = call("workspace_capabilities")
    assert "git" in env["commands"]["source"] and "batch" in env["read_tools"]
    never = root / "no-execution"
    forecast = call(
        "plan_commands",
        steps=[
            {"id": "compile", "argv": ["touch", never.name]},
            {"id": "test", "argv": ["true"], "after": ["compile"]},
        ],
    )
    assert forecast["waves"] == [["compile"], ["test"]] and not never.exists()
    pack = call(
        "batch",
        calls=[
            {"tool": "project_map"},
            {"tool": "read_excerpt", "arguments": {"path": "../ignore"}},
            {"tool": "find_files", "arguments": {"query": "lib.rs"}},
            {"tool": "project_map"},
        ],
    )
    m, err, files, repeated = pack["results"]
    assert pack["unique_calls"] == 3 and m == repeated and m["result"]["files"] == 1
    assert "error" in err and files["result"]["results"] == ["src/lib.rs"]
    assert call("project_map")["files"] == 1
    assert call("workspace_storage", area=".git")["areas"][0]["files"] > 0
    assert call("directory_tree")["entries"][0]["path"] == "src"
    path = "src/lib.rs"
    outline = call("file_outline", path=path)
    assert outline["symbols"][0]["name"] == "from_private_test_fixture"
    assert call("find_files", query="lib.rs")["results"] == [path]
    query = {"query": "from_private_test_fixture", "directory": "src", "limit": 1}
    symbol = call("find_symbols", **query)
    assert symbol["results"][0]["path"] == path
    refs = call("find_references", **query)
    assert refs["results"][0]["line"] == 1
    more = call("find_references", **query, cursor=refs["next"])
    assert more["results"][0]["line"] == 2 and not more["truncated"]
    trace = call("trace_symbols", symbols=[query["query"], "demo"], directory="src")
    (row,) = trace["results"]
    assert row["symbols"]["demo"]["declarations"] == [2]
    assert row["symbols"][query["query"]]["lines"] == [1, 2]
    digest = row["sha256"]
    assert call("search_code", query="demo")["file_hashes"][path] == digest
    assert call("file_context", path=path)["sha256"] == digest
    preview = call(
        "preview_edits",
        edits=[
            {
                "path": path,
                "expected_sha256": digest,
                "changes": [{"old": "demo()", "new": "example()"}],
            }
        ],
    )
    assert not preview["applied"] and preview["files"][0]["after_sha256"] != digest
    content = call("read_excerpt", path=path, expected_sha256=digest)
    assert len(content["lines"]) == 2 and content["sha256"] == digest
    lines = call(
        "read_ranges",
        path=path,
        ranges=[{"start": 1}, {"start": 2}],
        expected_sha256=digest,
    )
    assert [row["line"] for row in lines["lines"]] == [1, 2]
    assert not call("find_duplicates", path=path, start=1, end=2)["results"]
    assert call("project_packages")["unassigned_files"] == 1
    assert call("file_dependencies", path=path)["supported"]
    assert call("change_impact", path=path)["scanned"] == 1
    found = call("build_diagnostics", log="src/lib.rs:2:5: error: type mismatch")
    assert found["locations"][0]["sha256"] == digest
    assert call("git_state")["modified"] == 1
    assert call("git_hunks", path=path)["hunks"][0]["new_start"] == 2
    old, new = call("git_line_history", path=path, expected_sha256=digest)["lines"]
    assert old["revision"] and new["revision"] is None
    assert call("git_history", path=path)[0]["subject"] == "base"
    committed = call("git_compare", base="HEAD")
    assert committed["ahead"] == 0 and not committed["changes"]["files"]
    assert call("git_review")["unstaged"]["files"][0]["added"] == 1
    before = call("git_fingerprint")
    assert before["changes"] == 1 and len(before["sha256"]) == 64
    assert call("verification_plan")["current"] == before
    status = call("verification_status")
    assert status["current"] == before and not status["tests"]
    file = root / path
    file.write_text(file.read_text().replace("demo()", "show()"))
    after = call("git_fingerprint")
    assert after["unverified"] == 0 and before["sha256"] != after["sha256"]
    (root / ".aos").mkdir()
    (root / ".aos/ci.json").write_text(
        '{"version":1,"steps":[{"id":"ci","argv":["touch","no-execution"]}]}'
    )
    assert call("ci_plan")["waves"] == [["ci"]] and not never.exists()
