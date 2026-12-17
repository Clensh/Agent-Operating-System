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
            status, value = self.job_status, dict(self.jobs[-1], ended=None, state="queued")
        response = io.BytesIO(json.dumps(value).encode())
        response.status = status
        return response


class Progress(unittest.TestCase):
    def test_scheduling_floor_needs_a_complete_interval_and_cannot_exceed_it(self):
        show = ci.__globals__["report_steps"]
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            for floor in (None, 305123, 700000, "spoof"):
                show([{"id": "unit", "state": "passed", "suite": {
                    "groups": 8, "execution_ms": 405, "lower_bound_us": floor,
                }}], {})
        self.assertEqual(stream.getvalue().count("scheduling floor"), 1)
        self.assertIn("405 ms execution · 305 ms scheduling floor", stream.getvalue())

    def test_short_groups_keep_submillisecond_detail_without_rounding_up(self):
        show = ci.__globals__["report_steps"]
        for us, expected in ((0, "0 µs"), (999, "999 µs"), (1000, "1 ms"), (2874, "2 ms")):
            stream = io.StringIO()
            with contextlib.redirect_stdout(stream):
                show([{"id": "unit", "state": "passed", "suite": {
                    "groups": 2, "execution_ms": 2, "lower_bound_us": us,
                    "slowest": {"id": "one", "elapsed_us": us},
                }}], {})
            self.assertIn(f"slowest one {expected}", stream.getvalue())
            self.assertEqual("scheduling floor" in stream.getvalue(), us >= 1000)

    def test_partial_reports_show_first_failure_without_repeating_every_file(self):
        show = ci.__globals__["report_steps"]
        seen = {}
        row = {"id": "browser", "state": "running", "workers": 2}
        final = "partial · 13 file reports · 52 tests listed · 2 failed files · 0 failed tests"
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            show([dict(row, test_detail="partial · 1 file report · 1 test listed\npassed   other")], seen)
            for i in range(2, 14):
                progress = f"partial · {i} file reports · {i * 4} tests listed"
                if i >= 11:
                    progress += " · " + ("1 failed file" if i == 11 else "2 failed files") + " · 0 failed tests"
                for _ in range(2):
                    show([dict(row, test_detail=progress)], seen)
            show([dict(row, state="failed", test_detail=final, elapsed_ms=1200)], seen)
        lines = stream.getvalue().splitlines()
        self.assertEqual(len(lines), 6)
        self.assertEqual(lines[0], "running  browser · 2 workers")
        for line, count in zip(lines[1:-1], (2, 4, 8, 11)):
            self.assertIn(f"partial · {count} file reports", line)
        self.assertIn("1 failed file", lines[-2])
        self.assertIn("1200 ms · 2 workers · " + final, lines[-1])
        self.assertNotIn("other", stream.getvalue())

    def test_worker_count_and_file_failures_survive_reconnect_without_duplicate_lines(self):
        show = ci.__globals__["report_steps"]
        seen = {}
        running = {"id": "browser", "state": "running", "workers": 2}
        detail = "8 passed · 0 failed tests · 1 failed file · 1 skipped · 83% of tracked time in tests"
        failed = dict(running, state="failed", test_detail=detail, elapsed_ms=1791)
        unsafe = dict(failed, id="other", workers=0, test_detail="private\npassed   example")
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            for snapshot in (running, running, failed, failed, unsafe):
                show([snapshot], seen)
        lines = stream.getvalue().splitlines()
        self.assertEqual(len(lines), 3)
        self.assertEqual(lines[0], "running  browser · 2 workers")
        self.assertIn("2 workers · " + detail, lines[1])
        self.assertNotIn("private", lines[2])
        self.assertNotIn("workers", lines[2])


    def test_worker_range_keeps_both_limits_and_ignores_invalid_lows(self):
        show = ci.__globals__["report_steps"]
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            for low in (1, 0, True, 4, 5, "invalid"):
                show([dict(id="check", state="running", min_workers=low, workers=4)], {})
        self.assertEqual(stream.getvalue().splitlines(), [
            "running  check · 1–4 workers",
            *(["running  check · 4 workers"] * 5),
        ])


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


class Reconnect(unittest.TestCase):
    def follow(self, changes=None, expire=False, before_submit=False):
        self.events = []
        self.line = io.StringIO()
        record = {}
        attempts = 0

        class Endpoint:
            def request(inner, method, path, body, headers):
                self.events.append((method, path))
                inner.path = path
                if path == "/api/jobs":
                    record.update(json.loads(body), ended=1, elapsed_ms=2, state="passed",
                                  verified_sha256=source["sha256"])
                    # The worker accepted this submission, but the reply was lost.
                    raise ConnectionResetError()

            def getresponse(inner):
                status = 200
                if inner.path == "/api/claim":
                    if before_submit:
                        raise ConnectionResetError()
                    data = {"key": "session"}
                elif inner.path == "/api/tool":
                    data = ready
                else:
                    self.assertEqual(inner.path, "/api/jobs/" + record["id"])
                    if expire or attempts == 2:
                        status = 503
                    data = dict(record, **(changes or {}))
                response = io.BytesIO(json.dumps(data).encode())
                response.status = status
                return response

        def connect(args, folder):
            nonlocal attempts
            attempts += 1
            ci(Endpoint(), "new grant", args)

        options = SimpleNamespace(provider="ci", project="demo", commit=source["revision"], detach=False)
        with patch.dict(ci.__globals__, connect=connect), patch("time.sleep"), \
                contextlib.redirect_stdout(self.line), contextlib.redirect_stderr(self.line):
            ci.__globals__["dispatch"](options)

    def test_a_lost_receipt_can_only_reconnect_to_its_original_job(self):
        self.follow()
        self.assertIn("verified " + source["sha256"][:12], self.line.getvalue())
        self.assertEqual(self.events.count(("POST", "/api/jobs")), 1)
        self.assertEqual(self.events.count(("POST", "/api/tool")), 1)
        reads = [p for method, p in self.events if method == "GET"]
        self.assertEqual(len(reads), 2)
        self.assertEqual(reads[0], reads[1])

    def test_a_changed_identity_or_unverified_result_cannot_pass(self):
        for attr in ("id", "task", "project", "expected_sha256", "verified_sha256"):
            with self.subTest(attr=attr), self.assertRaises(SystemExit) as failure:
                self.follow({attr: "sensitive"})
            self.assertNotIn("sensitive", str(failure.exception) + self.line.getvalue())
            self.assertNotIn("Passed", self.line.getvalue())
            self.assertEqual(self.events.count(("POST", "/api/jobs")), 1)

    def test_outage_is_bounded_and_gives_a_read_only_resume_command(self):
        with self.assertRaisesRegex(SystemExit, r"agent-os ci --resume [a-f0-9-]{36}"):
            self.follow(expire=True)
        self.assertEqual(self.events.count(("POST", "/api/jobs")), 1)
        self.assertLessEqual(len(self.events), 15)
        with self.assertRaises(ConnectionResetError):
            self.follow(before_submit=True)
        self.assertEqual(self.events, [("POST", "/api/claim")])

    def test_incomplete_or_contradictory_receipts_fail_closed(self):
        for bad in (
            {"state": "passed", "ended": "unknown"},
            {"state": "running", "ended": 1},
            {"state": "unknown"},
            {"state": "passed", "ended": True},
        ):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                self.follow(bad)

    def test_eof_on_live_stream_reconnects_to_the_same_id_once(self):
        job = "e8f644e2-90e6-4179-9b67-a341558922a8"
        run = ci.__globals__["Run"](job, "demo", source["sha256"])
        args = SimpleNamespace(provider="ci", run=run, detach=False)
        row = dict(id=job, project="demo", task="ci", expected_sha256=source["sha256"],
                   state="running", ended=None)
        calls = []
        data = {"jobRevision": 10, "pipeline": {"id": job, "steps": []}}

        def request(client, key, path, body=None):
            calls.append(path)
            if path == "events":
                self.assertLessEqual(client.timeout, 30)
                response = io.BytesIO(b"data: " + json.dumps(data).encode() + b"\n\n")
            else:
                self.assertIn(path, ("claim", "jobs/" + job))
                if calls.count("claim") == 2:
                    row.update(ended=1, state="passed", verified_sha256=source["sha256"])
                value = {"key": "session"} if path == "claim" else row
                response = io.BytesIO(json.dumps(value).encode())
            response.status = 200
            return response

        def connect(opts, folder):
            ci(SimpleNamespace(path=folder + "/test"), "grant", opts)

        output = io.StringIO()
        with patch.dict(ci.__globals__, request=request, connect=connect), patch("time.sleep"), \
                contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            ci.__globals__["dispatch"](args)
        read = "jobs/" + job
        self.assertEqual(calls, ["claim", read, "events", read, "claim", read])
        self.assertEqual(output.getvalue().count("· resumed"), 1)
        self.assertEqual(output.getvalue().count("Passed ·"), 1)
