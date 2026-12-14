"""Prove readiness with the sockets and jobs that clients actually use."""

from __future__ import annotations

import json
import re
import subprocess
import time
from pathlib import Path

import roles
from common import CONFIG, CURRENT, active, load, run_agent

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
    agents, ci = roles.enabled("agents"), roles.enabled("ci")
    required = ["agent-console.socket", "agent-console.service"]
    if agents:
        required += [
            "agent-t3.service",
            "agent-desktop.path",
            "agent-t3-gateway.socket",
        ]
    if ci:
        required.append("agent-worker.service")
    deadline = time.monotonic() + 38
    while time.monotonic() < deadline:
        if (
            subprocess.run(
                [
                    "systemctl",
                    "is-failed",
                    "--quiet",
                    *required,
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
            if (
                agents
                and (CURRENT / "os/runtime/tools.json").exists()
                and not read_socket(
                    "console.sock", "http://127.0.0.1:4710/novnc/core/rfb.js"
                )
            ):
                raise ValueError("desktop client unavailable")
            for unit in required:
                subprocess.run(
                    ["systemctl", "is-active", "--quiet", unit], timeout=3, check=True
                )
            if ci != Path("/run/agent-os-user/wakeup.sock").is_socket():
                raise ValueError("unexpected worker state")
            if not ci and active("agent-worker.service"):
                raise ValueError("worker active in agents mode")
            if agents:
                if not read_socket("t3.sock", "http://127.0.0.1:4773/"):
                    raise ValueError("empty T3 response")
            elif any(
                active(unit)
                for unit in (
                    "agent-t3.service",
                    "agent-t3-gateway.socket",
                    "agent-t3-gateway.service",
                    "agent-desktop.service",
                    "agent-desktop.path",
                )
            ):
                raise ValueError("agent services active in CI mode")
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
    tools = load(CURRENT / "os/runtime/tools.json")
    pins = json.loads((CURRENT / "os/providers.json").read_bytes())
    if not pins or pins != load(CONFIG / "providers.json"):
        raise RuntimeError("installed provider pins differ from the selected release")
    commands = {"/usr/local/bin/" + name: spec for name, spec in pins.items()}
    for name, tool in tools.items():
        if name != "novnc":
            commands["/opt/agent-os/sdk/bin/" + name] = tool
    if "uv" in tools:
        commands["/opt/agent-os/sdk/bin/uvx"] = tools["uv"]
    if "node" in tools:
        for name in ("npm", "npx"):
            commands["/opt/agent-os/sdk/bin/" + name] = {
                "version": tools["node"]["npm"]
            }
    for binary, spec in commands.items():
        option = "version" if binary.endswith("/zig") else "--version"
        version = run_agent(binary, option, timeout=20).decode().partition("\n")[0]
        if not re.search(
            r"(?<![0-9.])" + re.escape(spec["version"]) + r"(?![0-9.])", version
        ):
            raise RuntimeError(f"unexpected {binary} version")
