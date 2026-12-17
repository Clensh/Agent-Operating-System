"""Installation does not run code from the checkout or publish a partial path."""
import os
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import runner_setup


class RunnerSetup(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.output = self.root / "step output"
        self.output.touch()
        self.commit = "d" * 40

    def fake_download(self, work, ref):
        self.assertEqual(ref, self.commit)
        path = Path(work) / "runner/bin/aos"
        path.parent.mkdir(parents=True)
        path.write_text("test runner")
        (path.parent.parent / "sdk").write_text("paired SDK")
        (Path(work) / "unpacked.gz").write_bytes(b"discard")
        return str(path)

    def test_setup_only_downloads_once_and_leaves_the_job_a_private_command(self):
        action = runpy.run_path(str(ROOT / "scripts/run-action"))
        env = dict(RUNNER_TEMP=str(self.root), GITHUB_OUTPUT=str(self.output),
                   AOS_ACTION_SETUP="true", AOS_ACTION_REF=self.commit)
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(runner_setup, "download", self.fake_download),
            patch("subprocess.run", side_effect=AssertionError("setup ran tests")),
            patch("shutil.which", side_effect=AssertionError("expected verified download")),
        ):
            self.assertEqual(action["main"](), 0)
        line, = self.output.read_text().splitlines()
        key, value = line.split("=", 1)
        self.assertEqual(key, "binary")
        path = Path(value)
        self.assertEqual(path.read_text(), "test runner")
        self.assertEqual((path.parents[1] / "sdk").read_text(), "paired SDK")
        self.assertEqual(path.parents[2].stat().st_mode & 0o777, 0o700)
        self.assertFalse(any(self.root.rglob("*.gz")))

    def test_cannot_reuse_a_directory_or_damage_a_previous_install_on_failure(self):
        dest = self.root / "explicit location"
        with patch.object(runner_setup, "download", self.fake_download):
            path = runner_setup.install(dest, self.commit)
        with patch.object(runner_setup, "download", side_effect=ValueError("digest failed")):
            with self.assertRaises(FileExistsError):
                runner_setup.install(dest, self.commit)
            link = self.root / "linked"
            link.symlink_to(dest)
            with self.assertRaises(FileExistsError):
                runner_setup.install(link, self.commit)
            other = self.root / "next version"
            with self.assertRaisesRegex(ValueError, "digest failed"):
                runner_setup.install(other, self.commit)
            self.assertFalse(other.exists())
        self.assertEqual(path.read_text(), "test runner")

    def test_ambiguous_setup_and_output_injection_stop_before_downloading(self):
        action = runpy.run_path(str(ROOT / "scripts/run-action"))
        env = dict(RUNNER_TEMP=str(self.root), GITHUB_OUTPUT=str(self.output),
                   AOS_ACTION_SETUP="true", AOS_ACTION_REF=self.commit)
        for override in [
            {"AOS_ACTION_BINARY": "aos"}, {"AOS_ACTION_BASE": "HEAD"}, {"AOS_ACTION_SETUP": "tru"},
            {"RUNNER_TEMP": "relative"}, {"RUNNER_TEMP": str(self.root / "bad\nother=1")},
            {"RUNNER_TEMP": ""}, {"GITHUB_OUTPUT": ""},
        ]:
            with (
                self.subTest(override),
                patch.dict(os.environ, {**env, **override}, clear=True),
                patch.object(runner_setup, "download", side_effect=AssertionError("downloaded")),
                self.assertRaises((ValueError, SystemExit)),
            ):
                action["main"]()
        self.assertEqual(self.output.read_text(), "")

    def test_install_uses_an_absolute_destination_and_rejects_an_invalid_pin(self):
        with patch.object(runner_setup, "download", side_effect=AssertionError("downloaded")):
            with self.assertRaises(ValueError):
                runner_setup.install(Path("relative"), self.commit)
            with self.assertRaises(ValueError):
                runner_setup.install(self.root / "new", "short")
        self.assertFalse((self.root / "new").exists())
