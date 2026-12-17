"""An isolated tool verifier lives for one activation only.

The private socket carries no paths, flags or persistent verification tokens.
Losing the manager before approval leaves the current installation untouched.
"""

from __future__ import annotations

import socket
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path

READY, INSTALL, DONE = b"R", b"I", b"D"


def _stop(process: subprocess.Popen) -> None:
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


@contextmanager
def verified(program: Path, manifest: Path, root: Path = Path("/")):
    manager, verifier = socket.socketpair()
    with manager, verifier:
        argv = [
            sys.executable,
            "-IB",
            str(program),
            str(manifest),
            "--root",
            str(root),
            "--activate-only",
            "--ready-fd",
            str(verifier.fileno()),
        ]
        manager.settimeout(1700)
        with subprocess.Popen(argv, pass_fds=(verifier.fileno(),)) as child:
            verifier.close()
            try:
                if manager.recv(1) != READY:
                    raise RuntimeError("offline tool verification failed")
                used = False

                def install() -> None:
                    nonlocal used
                    if used:
                        raise RuntimeError("tool activation already attempted")
                    used = True
                    try:
                        manager.sendall(INSTALL)
                        if manager.recv(1) != DONE or child.wait(timeout=10) != 0:
                            raise RuntimeError("tool activation failed")
                    except BaseException:
                        # Rollback cannot run concurrently with this installer.
                        _stop(child)
                        raise

                yield install
            finally:
                _stop(child)
