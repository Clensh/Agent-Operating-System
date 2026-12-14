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
    assert call("project_map")["files"] == 1
    assert call("directory_tree")["entries"][0]["path"] == "src"
    path = "src/lib.rs"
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
    content = call("read_excerpt", path=path, expected_sha256=digest)
    assert len(content["lines"]) == 2 and content["sha256"] == digest
    assert call("git_state")["modified"] == 1
    assert call("git_history", path=path)[0]["subject"] == "base"
    assert call("git_review")["unstaged"]["files"][0]["added"] == 1
    before = call("git_fingerprint")
    assert before["changes"] == 1 and len(before["sha256"]) == 64
    status = call("verification_status")
    assert status["current"] == before and not status["tests"]
    file = root / path
    file.write_text(file.read_text().replace("demo()", "show()"))
    after = call("git_fingerprint")
    assert after["unverified"] == 0 and before["sha256"] != after["sha256"]
