"""Verify live file counts across the worker, event stream and Mac CLI."""
import io
import json


def verify(home, file, run):
    gate = home / "received-progress"
    partial = "partial · 1 file report · 7 tests listed"

    class ReleaseOnReport(io.StringIO):
        def write(self, text):
            if text == f"running  site · {partial}":
                gate.touch()
            return super().write(text)

    # Release the process when the actual client sees its first file.
    # This still exercises the running state on a fast machine.
    step = {
        "id": "site",
        "timeout_ms": 7000,
        "argv": [
            "sh", "-ec",
            'printf "%s\\n" "$1"; until test -e "$2"; do sleep 0.02; done; printf "%s\\n" "$3"',
            "probe",
            " ✓ private-note.test.ts (7 tests) 14ms",
            str(gate),
            " Test Files  1 passed (1)\n Tests  7 passed (7)\n Start at  13:06:28\n Duration  14ms",
        ],
        "report": "vitest",
        "memory_mib": 64,
    }
    file.write_text(json.dumps({"version": 1, "steps": [step]}))
    report = run(None, output=ReleaseOnReport())
    if not gate.exists() or report.count(partial) != 1 or report.count("7 passed") != 1:
        raise RuntimeError("live file count did not give way to the final report")
    if "private-note" in report:
        raise RuntimeError("test path in progress feed")

    # A failed setup hook can fail a file with all seven assertions green.
    step["argv"] = ["printf", " ❯ private-note.test.ts (7 tests) 14ms\n"]
    file.write_text(json.dumps({"version": 1, "steps": [step]}))
    report = run(None, "did not verify")
    expected = f"{partial} · 1 failed file · 0 failed tests"
    if expected not in report or "7 passed" in report or "private-note" in report:
        raise RuntimeError("missing or unsafe interrupted file count")
