"""Verify the Linux CLI for a single CI job or an explicit private directory."""

import os
import re
import sys
import tempfile
from contextlib import suppress
from pathlib import Path


def download(work: str, ref: str = "") -> str:
    import platform

    root = Path(__file__).resolve().parents[1]
    if sys.version_info < (3, 12):
        raise SystemExit(
            "Install Python 3.12+ for automatic download or pass the binary input"
        )
    import tomllib

    sys.path[:0] = [str(root / "os/update"), str(root / "scripts")]
    import cli_assets

    arch = platform.machine()
    if platform.system() != "Linux" or arch not in cli_assets.MACHINES:
        raise SystemExit("Download requires a Linux x86-64 or ARM64 runner")
    version = tomllib.loads((root / "Cargo.toml").read_text())["package"]["version"]
    return cli_assets.download(
        Path(work),
        root / "os/trust/release-signers",
        version,
        ref,
        arch,
    )


def install(dest: Path, commit: str) -> Path:
    """Never adopt an existing installation or mix artifacts across releases."""
    if not dest.is_absolute() or any(ord(c) < 32 or ord(c) == 127 for c in str(dest)):
        raise ValueError("use an absolute install path without control characters")
    if commit and not re.fullmatch(r"[a-fA-F0-9]{40}", commit):
        raise ValueError("a commit pin must be the full 40-character hash")
    dest.mkdir(mode=0o700)
    try:
        # Keep the download, verified copy and extracted files outside the
        # final runner directory until the whole package has been checked.
        with tempfile.TemporaryDirectory(dir=dest) as scratch:
            binary = Path(download(scratch, commit))
            binary.parents[1].rename(dest / "runner")
        return dest / "runner/bin/aos"
    except BaseException:
        # Only remove the directory we created and only when empty.
        # Preserve the verification error even on cleanup failure.
        with suppress(OSError):
            dest.rmdir()
        raise


def setup_action() -> None:
    parent = Path(os.environ.get("RUNNER_TEMP", ""))
    output = Path(os.environ.get("GITHUB_OUTPUT", ""))
    if not parent.is_absolute() or not output.is_absolute() or not output.is_file():
        raise SystemExit("setup-only needs RUNNER_TEMP and a GitHub step output file")
    ref = os.environ.get("AOS_ACTION_REF", "")
    pin = ref if re.fullmatch(r"[a-fA-F0-9]{40}", ref) else ""
    target = parent / ("agent-os-" + os.urandom(16).hex())
    with output.open("a", encoding="utf-8") as file:
        path = install(target, pin)
        file.write(f"binary={path}\n")


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="a new private directory under an existing parent")
    parser.add_argument("--commit", default="", help="require a particular signed release commit")
    options = parser.parse_args()
    print(install(options.destination, options.commit))
