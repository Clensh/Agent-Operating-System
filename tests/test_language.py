"""Guard the boundary between a project and a single language-server process."""

import io
import json
import sys
import tempfile
import unittest
from contextlib import nullcontext
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/runtime"))
import language
from language_rpc import Client


def message(**fields):
    body = json.dumps({"jsonrpc": "2.0", **fields}).encode()
    return f"Content-Length: {len(body)}\r\n\r\n".encode() + body


class Language(unittest.TestCase):
    def test_file_highlights_are_bound_to_the_open_document(self):
        cursor = {"line": 1, "character": 5}
        target = {"range": {"start": cursor}, "uri": "file:///unexpected/elsewhere"}
        rpc = Client(io.BytesIO(message(id=1, result=[target])), io.BytesIO(), {})
        result = {"reference_scope": "unavailable", "omitted": 0}
        base = {"textDocument": {"uri": "file:///project/main.swift"}, "position": cursor}
        language.local_occurrences(rpc, base, Path("/project"), result)
        self.assertEqual(result["reference_scope"], "file")
        self.assertEqual(result["references"], [{"path": "main.swift", "line": 2, "column": 6}])

    def test_swift_index_failure_does_not_promote_a_partial_result(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            other = root / "Other.swift"
            location = {
                "uri": other.as_uri(),
                "range": {"start": {"line": 0, "character": 1}},
            }
            source = io.BytesIO(
                message(id=1, error={"code": -32601, "message": "unsupported"})
                + message(id=2, result=[location])
                + message(id=3, result=[location])
                + message(id=4, result={"contents": "answer"})
            )
            output = io.BytesIO()
            rpc = Client(source, output, {})
            with patch.object(language, "session", return_value=nullcontext(rpc)):
                result = language.inspect(
                    root, root / "Main.swift", "answer()", {"line": 0, "character": 1},
                    wait_index=True,
                )
            self.assertTrue(result["partial"])
            self.assertEqual(result["errors"], {"synchronize": -32601})
            self.assertEqual(result["references"][0]["path"], "Other.swift")
            outgoing = Client(io.BytesIO(output.getvalue()), None, {})
            self.assertEqual(outgoing.read()["method"], "textDocument/didOpen")
            request = outgoing.read()
            self.assertEqual(request["method"], "workspace/synchronize")
            self.assertEqual(request["params"], {"index": True})
            with self.assertRaisesRegex(ValueError, "Swift"):
                language.inspect(root, root / "file.py", "", {}, wait_index=True)

    def test_external_link_targets_are_excluded(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            checkout = root / "repo"
            checkout.mkdir()
            link = checkout / "file.swift"
            link.symlink_to(root / "private.swift")
            item = {"uri": link.as_uri(), "range": {"start": {"line": 0, "character": 0}}}
            self.assertEqual(language.locations(checkout, [item]), ([], 1))

    def test_positions_handle_unicode_and_reject_external_locations(self):
        text = "first\r\n🙂answer()\r\n"
        start = language.position(text, 2, 3)
        self.assertEqual(start, {"line": 1, "character": 2})
        for column in (0, 2, 16):
            with self.assertRaises(ValueError):
                language.position(text, 2, column)
        locations, skipped = language.locations(
            Path("/project"),
            [
                {"uri": uri, "range": {"start": start}}
                for uri in (
                    "file:///project/lib%20a.ts",
                    "file:///project/%2e%2e/key",
                    "file:///project-other/file",
                    "https://example.test/other",
                    "file://host/project/file",
                )
            ],
        )
        self.assertEqual(skipped, 4)
        self.assertEqual(locations, [{"path": "lib a.ts", "line": 2, "column": 3}])

    def test_reverse_edit_is_refused_without_losing_the_outstanding_reply(self):
        source = io.BytesIO(
            message(id=2, method="workspace/applyEdit", params={})
            + message(method="window/logMessage", params={})
            + message(id=1, result=[])
        )
        output = io.BytesIO()
        server = Client(source, output, {})
        self.assertEqual(server.call("textDocument/references", {}), [])
        replies = Client(io.BytesIO(output.getvalue()), None, {})
        self.assertEqual(replies.read()["method"], "textDocument/references")
        self.assertEqual(replies.read()["error"]["code"], -32601)

    def test_bad_framing_fails_before_large_reads(self):
        for frame in (
            b"Content-Length: 1000000000\r\n\r\n",
            b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            b"Content-Length: 200\r\n\r\n{}",
            b"Content-Length: -1\r\n\r\n",
        ):
            with self.subTest(frame=frame), self.assertRaises(ValueError):
                Client(io.BytesIO(frame), None, {}).read()
