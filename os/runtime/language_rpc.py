"""Small, bounded stdio LSP client for a single trusted workstation request."""

import json
import os
import signal
import subprocess
from contextlib import contextmanager


class ServerError(ValueError):
    def __init__(self, code):
        super().__init__(f"language server rejected the request ({code})")
        self.code = code


class Client:
    def __init__(self, reader, writer, folder):
        self.reader = reader
        self.writer = writer
        self.folder = folder
        self.sequence = 0
        self.highlights = False
        self.remaining = 8 * 1024**2
        self.messages = 1024

    def send(self, **fields):
        data = json.dumps({"jsonrpc": "2.0", **fields}, ensure_ascii=False).encode()
        self.writer.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
        self.writer.flush()

    def read(self):
        size = None
        self.messages -= 1
        if self.messages < 0:
            raise ValueError("language server message limit reached")
        for _ in range(16):
            line = self.reader.readline(4097)
            if line == b"\r\n":
                break
            if not line.endswith(b"\r\n") or len(line) > 4096:
                raise ValueError("language server disconnected or sent a malformed header")
            name, sep, value = line.partition(b":")
            if not sep:
                raise ValueError("invalid language server header")
            if name.lower() == b"content-length":
                if size is not None or not value.strip().isdigit():
                    raise ValueError("invalid language server frame size")
                size = int(value)
        else:
            raise ValueError("too many language server headers")
        if not size or size > self.remaining:
            raise ValueError("language server response exceeds the byte limit")
        self.remaining -= size
        body = self.reader.read(size)
        if len(body) != size:
            raise ValueError("incomplete language server response")
        message = json.loads(body)
        if not isinstance(message, dict) or message.get("jsonrpc") != "2.0":
            raise ValueError("invalid language server response")
        return message

    def answer(self, request):
        # No client-side commands, editor changes, browsing or filesystem access.
        tag = request["id"]
        method = request["method"]
        if method == "workspace/workspaceFolders":
            self.send(id=tag, result=[self.folder])
        elif method == "workspace/configuration":
            items = request["params"]["items"]
            if not isinstance(items, list) or len(items) > 128:
                raise ValueError("too many configuration items")
            self.send(id=tag, result=[None] * len(items))
        elif method in ("window/workDoneProgress/create", "client/registerCapability"):
            self.send(id=tag, result=None)
        else:
            self.send(id=tag, error={"code": -32601, "message": "Client method unavailable"})

    def call(self, method, params):
        self.sequence += 1
        self.send(id=self.sequence, method=method, **({} if params is None else {"params": params}))
        while True:
            msg = self.read()
            if "method" in msg:
                if "id" in msg:
                    self.answer(msg)
                continue
            if msg.get("id") != self.sequence:
                raise ValueError("unexpected language server reply")
            if "error" in msg:
                raise ServerError(msg["error"]["code"])
            return msg["result"]


@contextmanager
def session(argv, root, options):
    folder = {"uri": root.as_uri(), "name": root.name}
    env = dict(
        os.environ,
        GOTOOLCHAIN="local",
        GOPROXY="off",
        GOMAXPROCS="1",
        CARGO_NET_OFFLINE="true",
        RAYON_NUM_THREADS="1",
        PYTHONDONTWRITEBYTECODE="1",
    )
    child = subprocess.Popen(
        argv,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        env=env,
        cwd=root,
        start_new_session=True,
    )
    try:
        rpc = Client(child.stdout, child.stdin, folder)
        initial = rpc.call(
            "initialize",
            {
                "processId": os.getpid(),
                "rootUri": folder["uri"],
                "workspaceFolders": [folder],
                "initializationOptions": options,
                "capabilities": {
                    "general": {"positionEncodings": ["utf-16"]},
                    "textDocument": {"hover": {"contentFormat": ["plaintext", "markdown"]}},
                },
            },
        )
        if initial["capabilities"].get("positionEncoding", "utf-16") != "utf-16":
            raise ValueError("unsupported server position encoding")
        highlights = initial["capabilities"].get("documentHighlightProvider")
        rpc.highlights = highlights is True or isinstance(highlights, dict)
        rpc.send(method="initialized", params={})
        yield rpc
        rpc.call("shutdown", None)
        rpc.send(method="exit")
    finally:
        try:
            child.wait(timeout=0.15)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        child.wait(timeout=1)
        child.stdin.close()
        child.stdout.close()
