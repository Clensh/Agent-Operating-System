"""Inspect one symbol in a trusted project. Language servers can load project code."""

import argparse
import hashlib
import json
import os
import signal
import stat
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import unquote, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
from language_rpc import ServerError, session

LANGUAGES = {
    ".rs": "rust",
    ".swift": "swift",
    ".py": "python",
    ".pyi": "python",
    ".go": "go",
    ".c": "c",
    ".h": "c",
    ".cc": "cpp",
    ".cpp": "cpp",
    ".cxx": "cpp",
    ".hpp": "cpp",
    ".mjs": "javascript",
    ".cjs": "javascript",
    ".js": "javascript",
    ".jsx": "javascriptreact",
    ".ts": "typescript",
    ".tsx": "typescriptreact",
    ".mts": "typescript",
    ".cts": "typescript",
}


def server(language):
    if language == "rust":
        return ["rust-analyzer"], {
            "cargo": {"buildScripts": {"enable": False}},
            "procMacro": {"enable": False},
            "checkOnSave": False,
            "cachePriming": {"enable": False},
            "numThreads": 1,
        }
    if language == "swift":
        return ["sourcekit-lsp"], {}
    if language == "python":
        return ["pylsp"], {}
    if language == "go":
        return ["gopls", "serve"], {}
    if language in ("c", "cpp"):
        return [
            "clangd",
            "-j=1",
            "--background-index=false",
            "--enable-config=false",
            "--clang-tidy=false",
            "--pch-storage=memory",
            "--log=error",
        ], {}
    return ["tsc", "--lsp", "--stdio"], {}


def source(path, expected):
    if path.resolve(strict=True) != path:
        raise ValueError("the file path has changed")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError("expected a regular file")
        raw = stream.read(512 * 1024 + 1)
    if len(raw) > 512 * 1024 or hashlib.sha256(raw).hexdigest() != expected:
        raise ValueError("file changed during inspection")
    return raw.decode("utf-8")


def position(text, line, column):
    lines = text.split("\n")
    if not 1 <= line <= len(lines) or column < 1:
        raise ValueError("position outside source")
    row = lines[line - 1].removesuffix("\r").encode("utf-16-le")
    offset = 2 * (column - 1)
    if offset > len(row):
        raise ValueError("column outside source")
    try:
        row[:offset].decode("utf-16-le")
    except UnicodeError as error:
        raise ValueError("column splits a UTF-16 surrogate pair") from error
    return {"line": line - 1, "character": column - 1}


def locations(root, items):
    if isinstance(items, dict):
        items = [items]
    found = []
    skipped = 0
    for item in items or []:
        link = "targetUri" in item
        uri = urlsplit(item["targetUri" if link else "uri"])
        path = Path(unquote(uri.path))
        if (
            uri.scheme != "file"
            or uri.netloc
            or not path.is_relative_to(root)
            or ".." in path.parts
            or len(found) >= 64
        ):
            skipped += 1
            continue
        try:
            if not path.resolve().is_relative_to(root.resolve()):
                skipped += 1
                continue
        except (OSError, RuntimeError, ValueError):
            skipped += 1
            continue
        start = item["targetSelectionRange" if link else "range"]["start"]
        found.append(
            {
                "path": path.relative_to(root).as_posix(),
                "line": start["line"] + 1,
                "column": start["character"] + 1,
            }
        )
    return found, skipped


def hover_text(reply):
    body = (reply or {}).get("contents", [])
    items = body if isinstance(body, list) else [body]
    return "\n".join(item if isinstance(item, str) else item["value"] for item in items)


def local_occurrences(rpc, base, root, result):
    # SourceKit can highlight this file before the workspace index is ready.
    # A highlight has no URI and can never establish cross-file coverage.
    try:
        highlights = rpc.call("textDocument/documentHighlight", base)
    except ServerError as error:
        result["errors"]["documentHighlight"] = error.code
        return
    items = ({"uri": base["textDocument"]["uri"], "range": h["range"]} for h in highlights or [])
    matches, skipped = locations(root, items)
    result["omitted"] += skipped
    if matches:
        result["references"] = matches
        result["reference_scope"] = "file"


def inspect(root, path, text, cursor, *, wait_index=False):
    language = LANGUAGES.get(path.suffix.lower())
    if not language:
        raise ValueError("no language server for this file, try aos outline")
    if wait_index and language != "swift":
        raise ValueError("--wait-index is only supported for Swift")
    argv, options = server(language)
    document = {"uri": path.as_uri()}
    base = {"textDocument": document, "position": cursor}
    result = {"server": argv[0], "language": language, "omitted": 0, "errors": {}}
    with session(argv, root, options) as rpc:
        rpc.send(
            method="textDocument/didOpen",
            params={
                "textDocument": {**document, "languageId": language, "version": 1, "text": text}
            },
        )
        if wait_index:
            # SourceKit can return file highlights before its project index
            # has loaded. Only an explicit request may spend time waiting.
            started = time.monotonic()
            try:
                rpc.call("workspace/synchronize", {"index": True})
            except ServerError as error:
                result["errors"]["synchronize"] = error.code
            result["index_wait_ms"] = round((time.monotonic() - started) * 1000)
        for kind in ("definition", "references", "hover"):
            params = dict(base)
            if kind == "references":
                params["context"] = {"includeDeclaration": True}
            retries = (0, 0.08, 0.2, 0.45, 0.8)
            for delay in retries:
                if delay:
                    time.sleep(delay)
                try:
                    value = rpc.call(f"textDocument/{kind}", params)
                except ServerError as error:
                    if error.code in (-32801, -32802) and delay != retries[-1]:
                        continue
                    result["errors"][kind] = error.code
                    value = None
                if (
                    kind != "definition"
                    or language not in ("rust", "swift")
                    or value
                    or result["errors"]
                ):
                    break
            if kind == "hover":
                description = hover_text(value)
                result[kind] = description[:4096]
                result["hover_clipped"] = len(description) > 4096
            else:
                result[kind], skipped = locations(root, value)
                result["omitted"] += skipped
        result["reference_scope"] = "workspace" if result["references"] else "unavailable"
        if rpc.highlights and not result["references"] and "references" not in result["errors"]:
            local_occurrences(rpc, base, root, result)
    result["partial"] = bool(
        result["errors"]
        or result["omitted"]
        or result["hover_clipped"]
        or not result["definition"]
        or result["reference_scope"] != "workspace"
    )
    result["scope"] = (
        "Current-file highlights only. Cross-check other files with aos refs."
        if result["reference_scope"] == "file"
        else "Live server view. An empty result can mean indexing is incomplete. Cross-check with aos refs."
    )
    return result


def stop(signum, _):
    raise TimeoutError(
        "inspection timed out" if signum == signal.SIGALRM else "inspection cancelled"
    )


def main():
    parser = argparse.ArgumentParser(
        prog="aos inspect",
        allow_abbrev=False,
        description=__doc__,
        epilog="Lines and UTF-16 columns start at 1. Returns in-project locations only. "
        "Supports Rust, Swift, Python, C, C++, Go, TypeScript and JavaScript.",
    )
    parser.add_argument(
        "--wait-index", action="store_true",
        help="wait for the Swift workspace index within the same 20 second deadline",
    )
    parser.add_argument("path", type=Path)
    parser.add_argument("line", type=int)
    parser.add_argument("column", type=int)
    parser.add_argument("sha256", nargs="?", help="optional file digest verified by aos")
    args = parser.parse_args()
    for sig in (signal.SIGALRM, signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, stop)
    signal.alarm(20)
    start = time.monotonic()
    root = Path.cwd()
    path = root / args.path
    text = source(path, args.sha256)
    cursor = position(text, args.line, args.column)
    data = inspect(root, path, text, cursor, wait_index=args.wait_index)
    source(path, args.sha256)
    signal.alarm(0)
    data.update(
        path=str(args.path),
        sha256=args.sha256,
        line=args.line,
        column=args.column,
        coordinates="1-based UTF-16",
        elapsed_ms=round((time.monotonic() - start) * 1000),
    )
    print(json.dumps(data, ensure_ascii=False))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
    except (TypeError, KeyError, AttributeError, RecursionError):
        sys.exit("invalid language server response")
