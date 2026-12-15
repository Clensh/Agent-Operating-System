"""Fast real signature and parser tests. No network, root or service manager."""

import hashlib
import json
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
from io import BytesIO
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import artifact
import idle


def release():
    now = int(time.time())
    return {
        "schema": 1,
        "repo": artifact.REPOSITORY,
        "target": "linux-x86_64",
        "channel": "stable",
        "sequence": 73,
        "issued": now - 5,
        "expires": now + 86400,
        "reboot": False,
        "version": "0.2.0",
        "size": 8,
        "sha256": "a" * 64,
        "commit": "b" * 40,
    }


class Updates(unittest.TestCase):
    def test_offline_metadata_requires_bounded_regular_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            body = root / artifact.MANIFEST
            sig = root / artifact.SIGNATURE
            reference = root / "reference"
            reference.write_bytes(b"input")
            sig.write_bytes(b"signature")
            body.symlink_to(reference)
            with self.assertRaisesRegex(ValueError, "regular file"):
                artifact.verify(root)
            body.unlink()
            body.write_bytes(b"a" * 16385)
            with self.assertRaisesRegex(ValueError, "oversized"):
                artifact.verify(root)
            body.write_bytes(b"valid size")
            sig.write_bytes(b"a" * 4097)
            with self.assertRaisesRegex(ValueError, "oversized"):
                artifact.verify(root)
            sig.unlink()
            sig.symlink_to(reference)
            with self.assertRaisesRegex(ValueError, "regular file"):
                artifact.verify(root)

    def test_operator_import_exposes_only_the_bytes_that_were_verified(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "input"
            original = b"example!" * 40000
            source.write_bytes(original)
            meta = {"size": len(original), "sha256": hashlib.sha256(original).hexdigest()}
            frozen = artifact.verify_bundle(source, meta, Path(tmp) / "private")
            alias = Path(tmp) / "link"
            alias.symlink_to(source)
            with self.assertRaisesRegex(ValueError, "regular file"):
                artifact.verify_bundle(alias, meta)
            source.write_bytes(b"changed!" * 40000)
            self.assertEqual(frozen.read_bytes(), original)
            with self.assertRaises(ValueError):
                artifact.verify_bundle(source, meta, Path(tmp) / "rejected")

    def test_signed_metadata_is_bound_to_exact_bytes_namespace_and_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            key = root / "test"
            file = root / artifact.MANIFEST
            trust = root / "allowed"
            subprocess.run(
                ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", str(key)],
                check=True,
            )
            trust.write_text("agent-os " + key.with_suffix(".pub").read_text())
            file.write_text(json.dumps(release()))
            subprocess.run(
                ["ssh-keygen", "-q", "-Y", "sign", "-n", "agent-os-v1", "-f", str(key), str(file)],
                check=True,
            )
            meta = artifact.verify(root, trust)
            self.assertTrue(artifact.newer(meta, {}))
            self.assertFalse(artifact.newer(meta, meta))
            with self.assertRaises(ValueError):
                artifact.newer(dict(meta, sequence=72), meta)
            with self.assertRaises(ValueError):
                artifact.newer(dict(meta, version="0.9.9"), meta)
            file.write_bytes(file.read_bytes() + b" ")
            with self.assertRaises(subprocess.CalledProcessError):
                artifact.verify(root, trust)
            file.write_bytes(b"12345678")
            with self.assertRaises(ValueError):
                artifact.verify_bundle(file, meta)

    def test_wrong_target_expiration_and_policies_are_rejected(self):
        now = int(time.time())
        for data in [
            {"extra": "arbitrary"},
            {"target": "linux-arm64"},
            {"channel": "preview"},
            {"expires": now},
            {"issued": now + 7200},
            {"sequence": True},
            {"size": 2**31},
            {"reboot": "false"},
            {"version": "../untrusted"},
            {"repo": "other"},
        ]:
            with self.subTest(data=data), self.assertRaises(ValueError):
                artifact.validate(dict(release(), **data), now)

    def test_archive_cannot_escape_or_replace_an_entry(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for i, (name, kind) in enumerate(
                [
                    ("../evil", tarfile.REGTYPE),
                    ("/tmp/test", tarfile.REGTYPE),
                    ("bin/link", tarfile.SYMTYPE),
                    ("bin/blind", tarfile.LNKTYPE),
                    ("web/dev", tarfile.FIFOTYPE),
                    ("web/first", tarfile.REGTYPE),
                ]
            ):
                with self.subTest(name=name):
                    test = base / f"archive{i}"
                    with tarfile.open(test, "w:gz") as tar:
                        tar.addfile(tarfile.TarInfo("web/first"), BytesIO(b""))
                        info = tarfile.TarInfo(name)
                        info.type = kind
                        info.linkname = "../../evil"
                        tar.addfile(info, BytesIO(b""))
                    with self.assertRaisesRegex(ValueError, "invalid release entry"):
                        artifact.unpack(test, base / f"release{i}")
                    self.assertFalse((base / "evil").exists())

    def test_idle_time_must_be_continuous_across_both_windows(self):
        state = {}
        for tick in range(0, 120, 20):
            state, phase = idle.decide(state, "A", tick, None)
            self.assertEqual(phase, "quiet")
        state, phase = idle.decide(state, "A", 120, None)
        self.assertEqual(phase, "drain")
        self.assertEqual(idle.decide(state, "A", 177, "new turn"), ({}, "blocked"))
        self.assertEqual(idle.decide(state, "B", 190, None)[1], "quiet")
        self.assertEqual(idle.decide(state, "A", 330, None)[1], "quiet")
        self.assertEqual(idle.decide(state, "A", 179, None)[1], "drain")
        self.assertEqual(idle.decide(state, "A", 180, None)[1], "ready")
