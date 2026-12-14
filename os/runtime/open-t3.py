"""Open the existing T3 service from the private Xfce session."""

import http.server
import json
import os
import signal
import subprocess
import time
from pathlib import Path

ORIGIN = "http://127.0.0.1:4773"


def pair():
    raw = subprocess.check_output(
        [
            "/usr/local/bin/t3",
            "auth",
            "pairing",
            "create",
            "--base-url",
            ORIGIN,
            "--ttl",
            "45s",
            "--label",
            "Agent OS desktop",
            "--json",
        ],
        stdin=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=10,
    )
    url = json.loads(raw)["pairUrl"]
    if not url.startswith(ORIGIN + "/pair#token=") or not url.isascii() or not url.isprintable():
        raise ValueError("unexpected T3 response")
    return url


class Open(http.server.BaseHTTPRequestHandler):
    """Serve one browser navigation on workspace loopback, then exit.

    No bearer in argv, HTML, paths, logs or files. Reject links and requests
    initiated by other web pages. The workspace account is a single trust domain.
    """

    def setup(self):
        super().setup()
        self.connection.settimeout(2)

    def log_message(self, *_):
        pass

    def do_GET(self):
        if (
            self.path != "/open"
            or self.headers.get("Host") != self.server.authority
            or self.headers.get("Sec-Fetch-Site") != "none"
            or self.headers.get("Sec-Fetch-Mode") != "navigate"
            or self.headers.get("Sec-Fetch-Dest") != "document"
            or "Origin" in self.headers
            or "Referer" in self.headers
        ):
            self.send_error(403)
            return
        self.server.served = True
        try:
            url = pair()
        except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError):
            self.send_error(503, "T3 is unavailable. Reopen T3 Code after maintenance.")
            return
        self.send_response(303)
        self.send_header("Location", url)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Length", "0")
        self.end_headers()


def main():
    if os.getuid() == 0 or Path("/etc/agent-os/drain").exists():
        raise SystemExit("Cannot start a T3 session.")
    signal.alarm(40)
    with http.server.HTTPServer(("127.0.0.1", 0), Open) as server:
        server.served = False
        server.authority = "127.0.0.1:" + str(server.server_port)
        server.timeout = 1
        address = f"http://{server.authority}/open"
        subprocess.Popen(
            ["/usr/bin/firefox-esr", "--new-window", address],
            start_new_session=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        deadline = time.monotonic() + 25
        while not server.served and time.monotonic() < deadline:
            server.handle_request()


if __name__ == "__main__":
    main()
