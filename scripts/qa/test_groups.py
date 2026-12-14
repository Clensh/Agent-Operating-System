"""Discover this repository's independent groups without parsing target paths.

Cargo chooses the package, target kinds and current executable versions.
Only this project's conventional libtest binaries are independent. Keep
unittest discovery together so module and class fixtures run exactly once.
"""

import json
import subprocess
import sys
from pathlib import Path


def rust():
    args = [
        "cargo",
        "test",
        "--locked",
        "--lib",
        "--tests",
        "--no-run",
        "--message-format=json",
        "--quiet",
    ]
    output = subprocess.run(args, stdout=subprocess.PIPE, text=True, check=False)
    groups = []
    for line in output.stdout.splitlines():
        event = json.loads(line)
        if event["reason"] == "compiler-message":
            print(event["message"]["rendered"], file=sys.stderr, end="")
            continue
        if event["reason"] != "compiler-artifact" or not event["profile"]["test"]:
            continue
        target = event["target"]
        executable = event.get("executable")
        if not executable or not Path(executable).is_file():
            raise RuntimeError(f"missing test executable for {target['name']}")
        groups.append(
            {
                "id": f"{target['kind'][0]}.{target['name']}",
                "argv": [executable, "--quiet", "--test-threads", "1"],
                "report": "libtest",
            }
        )
    output.check_returncode()
    if not groups:
        raise RuntimeError("Cargo produced no test binaries")
    return sorted(groups, key=lambda group: group["id"])


def python():
    return {
        "id": "python",
        "argv": [
            sys.executable,
            "-B",
            "-m",
            "unittest",
            "discover",
            "-s",
            "tests",
            "-p",
            "test_*.py",
        ],
        "report": "unittest",
    }


if __name__ == "__main__":
    print(json.dumps([python(), *rust()]))
