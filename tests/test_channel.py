"""Use a signed local feed and a real request marker. No server or network."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from test_updates import release

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import artifact
import channel
import main as updater


class Channel(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(
            patch.multiple(
                channel,
                REQUEST=self.root / "request",
                DRAIN=self.root / "drain",
                BOOT=self.root / "boot",
                LAST=self.root / "last",
                CACHE=self.root / "cache",
            )
        )
        channel.BOOT.write_text("boot-1")

    def test_channel_outage_does_not_block_independent_package_maintenance(self):
        pending = self.root / "pending"
        self.enterContext(patch.multiple(updater, DATA=self.root, PENDING=pending))
        self.enterContext(patch.object(channel, "report"))
        self.enterContext(patch.object(updater.stage, "stage", side_effect=ValueError("expired")))
        refresh = self.enterContext(patch.object(updater.toolchain, "refresh"))
        with self.assertRaisesRegex(ValueError, "expired"):
            updater.check_remote()
        refresh.assert_called_once_with(manual=False)
        pending.touch()
        with self.assertRaisesRegex(ValueError, "expired"):
            updater.check_remote()
        refresh.assert_called_once()

    def test_only_empty_owned_files_schedule_a_rate_limited_check(self):
        lookup = self.enterContext(patch.object(channel.pwd, "getpwnam"))
        lookup.return_value = SimpleNamespace(pw_uid=os.geteuid())
        self.enterContext(patch.object(channel, "report"))
        marker = channel.REQUEST
        marker.symlink_to(channel.BOOT)
        self.assertFalse(channel.due())
        marker.unlink()
        marker.write_text("another channel")
        self.assertFalse(channel.due())
        marker.write_bytes(b"")
        self.assertTrue(channel.due())
        channel.begin()
        self.assertFalse(marker.exists())
        marker.touch()
        self.assertFalse(channel.due())
        channel.LAST.write_text('{"boot":"boot-1"}')
        self.assertTrue(channel.due())
        channel.BOOT.write_text("boot-2")
        channel.DRAIN.touch()
        self.assertFalse(channel.due())
        channel.DRAIN.unlink()
        self.assertTrue(channel.due())
        lookup.return_value = SimpleNamespace(pw_uid=os.geteuid() + 1)
        self.assertFalse(channel.due())

    def test_cached_signature_still_checks_signers_and_expiration(self):
        key = self.root / "key"
        trust = self.root / "signers"
        file = self.root / artifact.MANIFEST
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
        trust.write_text("agent-os " + key.with_suffix(".pub").read_text())
        data = release()
        file.write_text(json.dumps(data))
        subprocess.run(
            ["ssh-keygen", "-q", "-Y", "sign", "-n", "agent-os-v1", "-f", str(key), str(file)],
            check=True,
        )
        downloads = []

        def fetch(url, path, limit):
            self.assertEqual(url, f"{artifact.RELEASES_URL}/latest/download/{path.name}")
            downloads.append(path.name)
            path.write_bytes((self.root / path.name).read_bytes())

        def check():
            with tempfile.TemporaryDirectory(dir=self.root) as work:
                return channel.fetch(Path(work), trust)

        self.enterContext(patch.object(artifact, "fetch", fetch))
        self.assertEqual(check(), data)
        self.assertEqual(check(), data)
        self.assertEqual(downloads, [artifact.MANIFEST, artifact.SIGNATURE, artifact.MANIFEST])
        intact = json.loads(channel.CACHE.read_text())
        for damaged in ("{", "[]", json.dumps(dict(intact, signature=None))):
            channel.CACHE.write_text(damaged)
            self.assertEqual(check(), data)
            self.assertEqual(downloads[-2:], [artifact.MANIFEST, artifact.SIGNATURE])
            self.assertEqual(json.loads(channel.CACHE.read_text()), intact)
        with (
            patch.object(artifact.time, "time", return_value=data["expires"]),
            self.assertRaises(ValueError),
        ):
            check()
        trust.write_text("")
        with self.assertRaises(subprocess.CalledProcessError):
            check()
        self.assertEqual(downloads[-1], artifact.SIGNATURE)
