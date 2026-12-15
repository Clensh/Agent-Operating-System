"""Use a signed local feed and a real request marker. No server or network."""

import json
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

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

    def test_manual_check_fetches_once_in_a_fresh_time_window(self):
        # Use the real marker, floor it to the public cooldown window and
        # exercise the full remote check down to the network boundary.
        self.enterContext(patch.multiple(updater, DATA=self.root, PENDING=self.root / "pending"))
        self.enterContext(patch.object(channel, "report"))
        user = SimpleNamespace(pw_uid=os.geteuid())
        self.enterContext(patch.object(channel.pwd, "getpwnam", return_value=user))
        refresh = self.enterContext(patch.object(updater.toolchain, "refresh"))
        download = self.enterContext(patch.object(artifact, "fetch", side_effect=OSError("offline")))
        url = f"{artifact.RELEASES_URL}/latest/download/agent-os.signed"
        for interval in (4, 5):
            channel.REQUEST.touch()
            with (
                patch.object(channel.time, "time", return_value=interval * channel.COOLDOWN + 35),
                self.assertRaisesRegex(OSError, "offline"),
            ):
                updater.check_remote()
            self.assertFalse(channel.REQUEST.exists())
            download.assert_called_once()
            self.assertEqual(download.call_args.args[0], f"{url}?check={interval}")
            self.assertEqual(download.call_args.args[2], artifact.MAX_SIGNED)
            refresh.assert_called_once_with(manual=True)
            download.reset_mock()
            refresh.reset_mock()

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

    def test_each_remote_check_authenticates_one_complete_release(self):
        key = self.root / "key"
        trust = self.root / "signers"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
        trust.write_text("agent-os " + key.with_suffix(".pub").read_text())
        source = self.root / "release"
        source.mkdir()
        (source / "file").write_bytes(b"fixture")
        project = Path(__file__).resolve().parents[1]
        with patch.object(sys, "path", sys.path.copy()), redirect_stdout(StringIO()):
            pack = runpy.run_path(str(project / "scripts/pack-release"))["create"]
            for number in (1, 2):
                pack(source, self.root / str(number), key, "a" * 40, number, f"1.0.{number}", False)

        first, second = self.root / "1", self.root / "2"
        body = (first / artifact.MANIFEST).read_bytes()
        signature = (first / artifact.SIGNATURE).read_bytes()
        packet = (first / "agent-os.signed").read_bytes()
        self.assertEqual(packet, body + signature)
        self.assertEqual(artifact.verify(first, trust), json.loads(body))
        # Offline checks still accept older releases with only the detached
        # files. When both forms are present they must agree byte for byte.
        signed = first / "agent-os.signed"
        signed.unlink()
        self.assertEqual(artifact.verify(first, trust), json.loads(body))
        signed.write_bytes((second / signed.name).read_bytes())
        with self.assertRaisesRegex(ValueError, "disagree"):
            artifact.verify(first, trust)
        downloads = []

        def fetch(url, path, limit):
            self.assertEqual(url, f"{artifact.RELEASES_URL}/latest/download/agent-os.signed")
            self.assertEqual(limit, 16384 + 4096)
            downloads.append(url)
            path.write_bytes(packet)

        def check():
            with tempfile.TemporaryDirectory(dir=self.root) as work:
                return channel.fetch(Path(work), trust)

        self.enterContext(patch.object(artifact, "fetch", fetch))
        data = json.loads(body)
        self.assertEqual(check(), data)
        self.assertEqual(check(), data)
        self.assertEqual(len(downloads), 2)
        with (
            patch.object(artifact.time, "time", return_value=data["expires"]),
            self.assertRaises(ValueError),
        ):
            check()
        # A CDN switch between two detached downloads used to combine
        # two different versions. Such a pair must still be rejected.
        packet = body + (second / artifact.SIGNATURE).read_bytes()
        with self.assertRaises(subprocess.CalledProcessError):
            check()
        packet = (second / "agent-os.signed").read_bytes()
        self.assertEqual(check()["sequence"], 2)
        trust.write_text("")
        with self.assertRaises(subprocess.CalledProcessError):
            check()
        self.assertEqual(len(downloads), 6)

        with patch.object(subprocess, "run", side_effect=AssertionError("invalid framing")):
            for packet in (
                body, signature, body + signature[:-1], body + signature + b"x",
                body + signature * 2, b"x" * 16384 + b"\n" + signature,
                body + signature.replace(b"\n", b"\n" + b"z" * 4096, 1),
            ):
                with self.assertRaises(ValueError):
                    check()

    def test_missing_signed_packet_does_not_fall_back_to_another_release(self):
        with patch.object(artifact, "fetch", side_effect=OSError("download failed")) as fetch:
            with self.assertRaisesRegex(OSError, "download failed"):
                channel.fetch(self.root)
        fetch.assert_called_once()
        self.assertTrue(fetch.call_args.args[0].endswith("/latest/download/agent-os.signed"))
