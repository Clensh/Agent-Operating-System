"""Compare private local console processes. Never touch live credentials or jobs."""

import base64
import contextlib
import hmac
import http.client
import json
import secrets
import socket
import subprocess
import time
from pathlib import Path


def read_count(proc):
    rows = Path(f"/proc/{proc.pid}/io").read_text().splitlines()
    return int(next(row.split()[1] for row in rows if row.startswith("syscr:")))


@contextlib.contextmanager
def temporary_server(root, binary):
    root.mkdir(mode=0o700)
    (root / "Projects").mkdir()
    seed = secrets.token_bytes(48)
    (root / "access").write_bytes(seed)
    env = dict.fromkeys(
        [
            "HOME",
            "CREDENTIALS_DIRECTORY",
            "AOS_DATA",
            "AOS_WEB",
            "AOS_CONFIG",
            "AOS_RUNTIME",
        ],
        str(root),
    )
    with subprocess.Popen([binary], cwd=root, env=env) as proc:
        try:
            path = root / "console.sock"
            until = time.monotonic() + 5
            while not path.is_socket():
                if proc.poll() is not None or time.monotonic() > until:
                    raise RuntimeError("test console failed to start")
                time.sleep(0.01)

            def get(resource, token, method="GET"):
                with contextlib.closing(
                    http.client.HTTPConnection("127.0.0.1", 4710, timeout=4)
                ) as conn:
                    conn.sock = socket.socket(socket.AF_UNIX)
                    conn.sock.settimeout(4)
                    conn.sock.connect(str(path))
                    conn.request(
                        method,
                        f"/api/{resource}",
                        headers={
                            "Origin": "http://127.0.0.1:4710",
                            "Authorization": f"Bearer {token}",
                        },
                    )
                    with conn.getresponse() as resp:
                        if resp.status != 200:
                            raise RuntimeError(f"{resource} returned {resp.status}")
                        return json.load(resp)

            message = f"grant.{int(time.time()) + 55}.{secrets.token_hex(16)}"
            signature = (
                base64.urlsafe_b64encode(hmac.digest(seed, message.encode(), "sha256"))
                .rstrip(b"=")
                .decode()
            )
            session = get("claim", f"{message}.{signature}", "POST")["key"]
            yield proc, lambda name: get(name, session)
        finally:
            proc.terminate()


def verify(root, binaries):
    with contextlib.ExitStack() as stack:
        servers = [
            stack.enter_context(
                temporary_server(root / str(i), Path(b).with_name("aosd"))
            )
            for i, b in enumerate(binaries)
        ]
        time.sleep(1.2)
        start = [read_count(proc) for proc, _ in servers]
        time.sleep(17)
        end = [read_count(proc) for proc, _ in servers]
        reports = []
        for i, (_, get) in enumerate(servers):
            before = time.time()
            now = get("status")
            history = get("history")
            assert now["version"] and now["metrics"]["mem_total"] > 0
            assert 14 <= len(history) <= 60
            reports.append(
                {
                    "version": now["version"],
                    "idle_reads": end[i] - start[i],
                    "points": len(history),
                    "age_s": int(before) - now["at"],
                }
            )
        assert reports[-1]["age_s"] <= 1, "stale console on reconnect"
        print(json.dumps({"idle_seconds": 17, "consoles": reports}))
