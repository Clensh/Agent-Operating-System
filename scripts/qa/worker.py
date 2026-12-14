"""Run a real worker with a private home, job store and runtime directory."""

import contextlib
import os
import subprocess
import time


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
