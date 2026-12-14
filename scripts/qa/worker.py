"""Run a real worker with a private home, job store and runtime directory."""

import contextlib
import json
import os
import subprocess
import threading
import time
from pathlib import Path


@contextlib.contextmanager
def isolated_worker(home, binary):
    if not os.path.isfile("/proc/meminfo"):
        raise RuntimeError("The test worker requires Linux /proc for job admission")
    runtime = home / "runtime"
    runtime.mkdir()
    env = {
        "PATH": os.environ["PATH"],
        "LANG": "C.UTF-8",
        "HOME": str(home),
        "CARGO_BUILD_JOBS": "1",
        "AOS_DATA": str(runtime),
        "AOS_RUNTIME": str(runtime),
        "AOS_CONFIG": str(runtime),
        "DOTNET_GENERATE_ASPNET_CERTIFICATE": "false",
        "DOTNET_NOLOGO": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_CONFIG_NOSYSTEM": "1",
        "DOTNET_CLI_TELEMETRY_OPTOUT": "1",
        "DOTNET_CLI_USE_MSBUILD_SERVER": "0",
        "UseSharedCompilation": "false",
        "GOMAXPROCS": "1",
    }
    worker = subprocess.Popen([binary.with_name("aos-worker")], env=env, cwd=home)
    try:
        until = time.monotonic() + 8
        while not (runtime / "wakeup.sock").is_socket():
            if time.monotonic() > until or worker.poll() is not None:
                raise RuntimeError("worker unavailable")
            time.sleep(0.025)
        yield env
    finally:
        worker.terminate()
        worker.wait(timeout=5)


def release_task_slots(home, binary):
    """Free slots without sending a second request to wake the worker."""
    relative = Path("/proc/self/cgroup").read_text().strip().removeprefix("0::/")
    group = Path("/sys/fs/cgroup") / relative
    if (group / "pids.max").read_text().strip() != "24":
        raise RuntimeError("run --held in a dedicated 24-task cgroup")

    def available():
        return 24 - int((group / "pids.current").read_text())

    project = home / "Projects/queue"
    (project / ".aos").mkdir(parents=True)
    (project / ".gitignore").write_text("started\n")
    (project / ".aos/ci.json").write_text(json.dumps({
        "version": 1, "steps": [{"id": "test", "argv": ["touch", "started"]}]
    }))
    for args in (["init", "--quiet"], ["add", "."]):
        subprocess.run(["git", *args], cwd=project, check=True, timeout=10)
    with isolated_worker(home, binary) as env:
        def command(*args):
            return json.loads(subprocess.check_output(
                [binary, *args], cwd=project, env=env, timeout=15
            ))

        start = project / "started"
        release = threading.Event()
        threads = []
        try:
            for _ in range(available() - 8):
                thread = threading.Thread(target=release.wait)
                thread.start()
                threads.append(thread)
            if not 6 <= available() <= 10:
                raise RuntimeError("unexpected task headroom")
            job = command("check", "ci")
            time.sleep(0.35)
            if command("job", job["id"])["state"] != "queued" or start.exists():
                raise RuntimeError("worker started before task slots were free")
        finally:
            released = time.monotonic()
            release.set()
            for thread in threads:
                thread.join()
        while not start.exists():
            if time.monotonic() - released >= 3:
                raise RuntimeError("no prompt dispatch, check memory and storage pressure")
            time.sleep(0.002)
        elapsed = (time.monotonic() - released) * 1000
        result = command("wait", job["id"], "10")
        if result["state"] != "passed" or result["verified_sha256"] != job["expected_sha256"]:
            raise RuntimeError("held job did not verify the submitted inputs")
        return elapsed
