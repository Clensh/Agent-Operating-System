"""Exercise the CLI's read retries at the HTTP boundary without a live VPS."""
import contextlib
import io
import json
import runpy
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

ci = runpy.run_path(str(Path(__file__).resolve().parents[1] / "client/mac/agent-os"))["ci"]
source = {"revision": "a" * 40, "changes": 0, "sha256": "b" * 64}
ready = {"preflight": "ready", "source": source}


class Tunnel:
    def __init__(self, replies, job_status):
        self.replies = iter(replies)
        self.job_status = job_status
        self.actions = []
        self.jobs = []

    def request(self, method, path, body, headers):
        assert method == "POST"
        self.path = path
        action = path.removeprefix("/api/")
        if action == "tool":
            action = json.loads(body)["tool"]
        if action == "jobs":
            self.jobs.append(json.loads(body))
        self.actions.append(action)

    def getresponse(self):
        if self.path == "/api/claim":
            status, value = 200, {"key": "session"}
        elif self.path == "/api/tool":
            status, value = next(self.replies)
        else:
            status, value = self.job_status, {}
        response = io.BytesIO(json.dumps(value).encode())
        response.status = status
        return response


class Client(unittest.TestCase):
    def submit(self, replies, error=None, job_status=200):
        http = Tunnel(replies, job_status)
        args = SimpleNamespace(project="demo", commit=source["revision"], detach=True)
        with patch("time.sleep"), contextlib.redirect_stdout(io.StringIO()):
            if error is None:
                ci(http, "grant", args)
            else:
                with self.assertRaisesRegex(SystemExit, error) as failure:
                    ci(http, "grant", args)
                self.assertNotIn("sensitive", str(failure.exception))
        return http

    def test_only_preflight_reads_retry(self):
        for status in (200, 503):
            with self.subTest(status=status):
                http = self.submit(
                    [(429, {}), (503, {}), (200, {"preflight": "busy"}), (200, ready)],
                    None if status == 200 else "503", status,
                )
                self.assertEqual(http.actions, ["claim"] + ["ci_plan"] * 4 + ["jobs"])
                self.assertEqual(http.jobs[0]["expected_sha256"], source["sha256"])

    def test_legacy_plan_still_requires_a_fingerprint(self):
        plan = {"manifest_sha256": "d" * 64, "steps": []}
        http = self.submit([(200, plan), (503, {}), (200, source)])
        self.assertEqual(http.actions, ["claim", "ci_plan", "git_fingerprint", "git_fingerprint", "jobs"])
        self.assertEqual(http.jobs[0]["expected_sha256"], source["sha256"])

    def test_rejections_are_bounded_and_do_not_echo_the_server(self):
        for status, value, message in (
            (422, "sensitive", "ci_plan.*422"),
            (429, "sensitive", "ci_plan.*429"),
            (200, {"preflight": "busy"}, "capacity"),
            (200, {"preflight": "exceeds_limits"}, "limits"),
            (200, {"preflight": "manifest_excluded"}, "excluded"),
            (200, {"preflight": "sensitive", "source": source}, "preflight"),
        ):
            with self.subTest(status=status, value=value):
                http = self.submit([(status, value)] * 10, message)
                self.assertFalse(http.jobs)
                attempts = len(http.actions) - 1
                if status == 429 or value == {"preflight": "busy"}:
                    self.assertTrue(1 < attempts <= 6)
                else:
                    self.assertEqual(attempts, 1)
