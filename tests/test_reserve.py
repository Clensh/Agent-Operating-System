"""Reclaim only unused extents of the root-owned Agent OS loop volume."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import stage


class UpdateSpace(unittest.TestCase):
    def setUp(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.host = base / "agent-os-host"
        self.volume = self.host / "volume"
        self.disk = self.host / "disk.btrfs"
        self.host.mkdir(mode=0o700)
        self.volume.mkdir()
        self.disk.touch(mode=0o600)
        self.disk.write_bytes(b"keep every file")
        self.block = base / "block"
        self.backing = self.block / "loop42/loop/backing_file"
        self.backing.parent.mkdir(parents=True)
        self.backing.write_text(str(self.disk) + "\n")
        self.enterContext(patch.multiple(stage, DATA=base, RELEASES=base))
        self.enterContext(patch.multiple(
            stage.reserve, HOST=self.host, BLOCK=self.block, OWNER=os.getuid(),
            IMAGE_BYTES=self.disk.stat().st_size,
        ))
        self.remaining = 0

        def space(path):
            return SimpleNamespace(free=self.remaining if path == base else 4 << 30)

        self.enterContext(patch("shutil.disk_usage", side_effect=space))
        self.source = "btrfs /dev/loop42 /\n"
        self.freed = 0
        self.calls = []
        self.enterContext(patch("subprocess.run", side_effect=self.execute))

    def execute(self, args, **options):
        self.assertTrue(options["check"])
        self.assertGreater(options["timeout"], 0)
        if args[0] == "/usr/bin/findmnt":
            self.assertEqual(args[-2:], ["--mountpoint", str(self.volume)])
            return subprocess.CompletedProcess(args, 0, stdout=self.source)
        self.assertEqual(args, ["/usr/sbin/fstrim", "--minimum", "1048576", "--", str(self.volume)])
        self.calls.append(args)
        self.remaining += self.freed
        return subprocess.CompletedProcess(args, 0)

    def test_only_a_verified_dedicated_mount_is_eligible_for_reclaim(self):
        self.remaining = 3 << 30
        stage.space()
        self.remaining = 0
        for wrong in ("btrfs /dev/nvme0n1 /\n", "btrfs /dev/loop42 /other\n",
                      "ext4 /dev/loop42 /\n", ""):
            self.source = wrong
            with self.assertRaisesRegex(OSError, "disk reserve"):
                stage.space()
        self.source = "btrfs /dev/loop42 /\n"
        self.backing.write_text("/other/object\n")
        with self.assertRaisesRegex(OSError, "disk reserve"):
            stage.space()
        self.backing.write_text(str(self.disk) + "\n")
        self.host.chmod(0o777)
        with self.assertRaisesRegex(OSError, "disk reserve"):
            stage.space()
        self.host.chmod(0o700)
        self.disk.rename(self.host / "other")
        self.disk.symlink_to("other")
        with self.assertRaisesRegex(OSError, "disk reserve"):
            stage.space()
        self.assertFalse(self.calls)

    def test_recheck_actual_space_and_rate_limit_unproductive_attempts(self):
        self.freed = (3 << 30) - 1
        for _ in range(2):
            with self.assertRaisesRegex(OSError, "disk reserve"):
                stage.space()
        self.assertEqual(len(self.calls), 1)
        self.remaining += 1
        stage.space()
        self.assertEqual(len(self.calls), 1)

    def test_no_retry_after_a_timeout_and_no_trim_during_ordinary_checks(self):
        marker = stage.DATA / "last-reclaim.json"
        with patch.object(stage.channel, "fetch", side_effect=ValueError("invalid signature")):
            with self.assertRaisesRegex(ValueError, "signature"):
                stage.stage(stage.DATA, remote=True)
        self.assertFalse(marker.exists())
        with patch("subprocess.run", side_effect=[
            subprocess.CompletedProcess([], 0, stdout=self.source),
            subprocess.TimeoutExpired("fstrim", 15),
        ]):
            with self.assertRaisesRegex(OSError, "disk reserve"):
                stage.space()
        self.assertTrue(marker.exists())
        self.freed = 4 << 30
        with self.assertRaisesRegex(OSError, "disk reserve"):
            stage.space()
        self.assertFalse(self.calls)

    def test_expired_cooldown_does_not_override_invalid_markers_or_a_linked_image(self):
        marker = stage.DATA / "last-reclaim.json"
        self.freed = 4 << 30
        for invalid in (
            "null", "[]", "{}", '{"attempt":99999999999}',
            '{"attempt":true}', '{"attempt":-1}', "broken",
        ):
            marker.write_text(invalid)
            with self.assertRaisesRegex(OSError, "disk reserve"):
                stage.space()
            self.assertFalse(self.calls)
        marker.write_text('{"attempt":1}')
        second = self.host / "second"
        os.link(self.disk, second)
        with self.assertRaisesRegex(OSError, "disk reserve"):
            stage.space()
        second.unlink()
        self.assertFalse(self.calls)
        stage.space()
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.disk.read_bytes(), b"keep every file")

    def test_preserve_contents_and_proceed_only_if_the_reserve_recovers(self):
        self.freed = 3 << 30
        stage.space()
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.disk.read_bytes(), b"keep every file")
