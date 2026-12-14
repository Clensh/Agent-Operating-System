"""Guard the boundary between a project and a single language-server process."""

import io
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/runtime"))
import language
from language_rpc import Client


def message(**fields):
    body = json.dumps({"jsonrpc": "2.0", **fields}).encode()
    return f"Content-Length: {len(body)}\r\n\r\n".encode() + body


class Language(unittest.TestCase):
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
