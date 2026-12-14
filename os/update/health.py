"""Prove readiness with the sockets and jobs that clients actually use."""

from __future__ import annotations

import json
import subprocess
import time
from pathlib import Path

from common import CONFIG, run_agent

LINK = Path("/run/agent-os-link")


def read_socket(socket: str, url: str) -> bytes:
    return subprocess.run(
        [
            "curl",
            "--disable",
            "--noproxy",
            "*",
            "--silent",
            "--fail",
            "--max-filesize",
            "4000000",
            "--max-time",
            "3",
            "--unix-socket",
            str(LINK / socket),
            url,
        ],
        check=True,
        timeout=5,
        capture_output=True,
    ).stdout


def healthy(version: str) -> None:
    deadline = time.monotonic() + 38
    while time.monotonic() < deadline:
        if (
            subprocess.run(
                [
                    "systemctl",
                    "is-failed",
                    "--quiet",
                    "agent-console.socket",
                    "agent-console.service",
                    "agent-t3.service",
                    "agent-worker.service",
                ],
                timeout=5,
                check=False,
            ).returncode
            == 0
        ):
            raise RuntimeError("required service exhausted its restart budget")
        try:
            status = read_socket("console.sock", "http://127.0.0.1:4710/health")
            if json.loads(status)["version"] != version:
                raise ValueError("unexpected console version")
            if not Path("/run/agent-os-user/wakeup.sock").is_socket():
                raise ValueError("worker unavailable")
            subprocess.run(
                ["systemctl", "is-active", "--quiet", "agent-worker.service"], timeout=3, check=True
            )
            if not read_socket("t3.sock", "http://127.0.0.1:4773/"):
                raise ValueError("empty T3 response")
            if (
                not run_agent("/usr/local/bin/aos", "--version")
                .decode()
                .strip()
                .endswith(" " + version)
            ):
                raise ValueError("agent tools version mismatch")
            activity = json.loads(run_agent("/usr/local/bin/aos", "activity"))
            if not all(type(activity[k]) is int for k in ("jobs", "sessions", "turns")):
                raise ValueError("incompatible agent state")
            return
        except (OSError, ValueError, KeyError, subprocess.SubprocessError):
            time.sleep(1)
    raise RuntimeError("installed release failed health checks")


def validate_providers() -> None:
    for name, spec in json.loads((CONFIG / "providers.json").read_bytes()).items():
        result = run_agent("/usr/local/bin/" + name, "--version", timeout=20)
        if spec["version"] not in result.decode().splitlines()[0]:
            raise RuntimeError(f"unexpected {name} version")
