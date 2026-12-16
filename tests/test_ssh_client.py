"""Exercise dial failures separately from requests that reached an Agent OS API."""
import contextlib
import io
import runpy
import subprocess
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

dispatch = runpy.run_path(str(Path(__file__).resolve().parents[1] / "client/mac/agent-os"))["dispatch"]
GRANT = b"grant.6." + b"a" * 32 + b"." + b"b" * 43 + b"\n"
REJECTED = b"ssh: connect to host private.example port 2222: Connection refused\r\n"


def failed(reason=REJECTED, output=b"", code=255):
    return subprocess.CalledProcessError(code, ["ssh"], output, reason)


class Dial(unittest.TestCase):
    def attempt(self, replies, run=None, delay=None):
        opts = SimpleNamespace(provider="github", action="clone", repository="org/repo", name=None)
        if run:
            opts = SimpleNamespace(provider="ci", run=dispatch.__globals__["Run"](run))
        self.output = io.StringIO()
        self.api = Mock()
        with patch("subprocess.check_output", side_effect=replies) as self.ssh, \
                patch("time.sleep", side_effect=delay) as self.wait, \
                contextlib.redirect_stderr(self.output), \
                patch.dict(dispatch.__globals__, request=self.api, receive=lambda _: None, ci=self.api):
            dispatch(opts)

    def test_only_one_request_after_a_temporary_outage(self):
        for reason in (b"Connection refused", b"Connection timed out", b"Operation timed out",
                       b"Network is unreachable", b"No route to host"):
            with self.subTest(reason=reason):
                self.attempt([failed(REJECTED.replace(b"Connection refused", reason)), failed(), GRANT])
                self.api.assert_called_once()
                self.assertEqual(self.api.call_args.args[2:], ("github", {
                    "action": "clone", "repository": "org/repo", "name": None,
                }))
                paths = set()
                for call in self.ssh.call_args_list:
                    cmd = call.args[0]
                    self.assertIn("BatchMode=yes", cmd)
                    self.assertEqual(call.kwargs["env"]["LC_ALL"], "C")
                    paths.add(cmd[cmd.index("-S") + 1])
                self.assertEqual(len(paths), 3)
                self.assertTrue(all(not Path(p).parent.exists() for p in paths))
                self.assertNotIn("private.example", self.output.getvalue())

    def test_rejects_unclassified_or_ambiguous_failures_immediately(self):
        for error in (failed(b"Host key verification failed.\n"), failed(b"Permission denied (publickey).\n"),
                      failed(b"banner\n" + REJECTED), failed(output=GRANT), failed(code=1),
                      failed(b"channel 2: open failed: connect failed: Connection refused\r\n")):
            for run in (None, "existing"):
                with self.subTest(kind=error.stderr, run=run), self.assertRaises((SystemExit, subprocess.CalledProcessError)):
                    self.attempt([error], run)
                self.wait.assert_not_called()
                self.api.assert_not_called()

    def test_an_outage_is_bounded_and_preserves_a_resume_instruction(self):
        for interruption in (None, KeyboardInterrupt):
            with self.assertRaisesRegex(SystemExit, "agent-os ci --resume existing"):
                self.attempt([failed()] * 20, "existing", interruption)
            self.api.assert_not_called()
            self.assertLessEqual(self.ssh.call_count, 12)
            if not interruption:
                delay = sum(call.args[0] for call in self.wait.call_args_list)
                self.assertTrue(60 <= delay <= 80)

    def test_lost_github_response_does_not_repeat_the_action(self):
        action = Mock(side_effect=ConnectionResetError())
        with patch("subprocess.check_output", return_value=GRANT), \
                patch.dict(dispatch.__globals__, request=action):
            with self.assertRaises(ConnectionResetError):
                dispatch(SimpleNamespace(provider="github", action="login"))
            action.assert_called_once()
