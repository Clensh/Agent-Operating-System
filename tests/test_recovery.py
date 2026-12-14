"""Crash windows exercised on disposable release and workspace directories."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import activate
import idle
import t3state
from common import load, save


class Recovery(unittest.TestCase):
    def test_profile_copy_reserves_space_and_cleans_up_an_interrupted_candidate(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            source = home / ".t3"
            source.mkdir()
            state = source / "data"
            state.write_bytes(b"live")
            with patch.object(t3state.shutil, "disk_usage") as space:
                space.return_value = SimpleNamespace(free=t3state.RESERVE)
                with self.assertRaises(OSError):
                    t3state.checkpoint(home, 9, "save")
                space.return_value = SimpleNamespace(free=t3state.RESERVE + 512)
                self.assertEqual(t3state.clone_policy(source), "always")
                space.return_value = SimpleNamespace(free=t3state.RESERVE + 1024**2)
                self.assertEqual(t3state.clone_policy(source), "auto")

                def interrupted(argv, **kwargs):
                    self.assertIn("--reflink=auto", argv)
                    partial = Path(argv[-1])
                    partial.mkdir()
                    (partial / "data").write_bytes(b"partial")
                    raise subprocess.TimeoutExpired("cp", 100)

                with (
                    patch.object(t3state.subprocess, "run", side_effect=interrupted),
                    self.assertRaises(subprocess.TimeoutExpired),
                ):
                    t3state.checkpoint(home, 9, "save")
            self.assertEqual(list(home.iterdir()), [source])
            self.assertEqual(state.read_bytes(), b"live")

    def test_interrupted_worker_switch_rolls_back_before_boot_and_does_not_repeat(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            slots = root / "releases"
            for seq in ("11", "12"):
                (slots / seq).mkdir(parents=True)
            tx = root / "transaction.json"
            pending = root / "pending.json"
            drain = root / "drain"
            save(tx, {"new": 12, "old": 11, "phase": "switching", "kind": "worker"})
            save(pending, {"sequence": 12})
            drain.touch()
            with (
                patch.multiple(
                    activate,
                    BASE=root,
                    RELEASES=slots,
                    CURRENT=root / "current",
                    DATA=root,
                    TRANSACTION=tx,
                    PENDING=pending,
                ),
                patch.multiple(idle, DRAIN=drain, QUIET=root / "quiet"),
                patch.multiple("common", STATUS=root / "status", PENDING=pending),
            ):
                activate.select(slots / "12")
                activate.recover(booting=True)
                activate.recover(booting=True)
            self.assertEqual((root / "current").resolve(), slots / "11")
            self.assertTrue((root / "failed-12").is_file())
            self.assertFalse(any(f.exists() for f in (tx, pending, drain)))
            self.assertEqual(load(root / "status")["status"], "Rolled back")

    def test_restore_survives_another_crash_between_the_two_renames(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            target = home / ".t3"
            saved = home / ".t3.before-7"
            failed = home / ".t3.failed-7"
            for folder, body in [(saved, "original"), (target, "unsuccessful migration")]:
                folder.mkdir()
                (folder / "state").write_text(body)
            target.rename(failed)
            t3state.checkpoint(home, 7, "restore")
            t3state.checkpoint(home, 7, "restore")
            self.assertEqual((target / "state").read_text(), "original")
            self.assertEqual((failed / "state").read_text(), "unsuccessful migration")
            os.symlink(target, saved)
            with self.assertRaises(ValueError):
                t3state.checkpoint(home, 7, "discard")
            self.assertEqual((target / "state").read_text(), "original")
