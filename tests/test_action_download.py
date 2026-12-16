"""Verify native command downloads with a private release feed and no network."""
import json
import runpy
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "os/update"), str(ROOT / "scripts")]
import artifact
import cli_assets as cli


class ActionDownload(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name)
        cls.key = cls.root / "key"
        cls.trust = cls.root / "trust"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(cls.key)], check=True)
        cls.trust.write_text('agent-os namespaces="agent-os-v1" ' + cls.key.with_suffix(".pub").read_text())
        cls.binaries = {}
        # Minimal ELF headers are never executed. The production action is
        # also exercised against downloaded binaries during release checks.
        for arch, machine in cli.MACHINES.items():
            src = cls.root / arch / 'bin/aos'
            src.parent.mkdir(parents=True)
            src.write_bytes(b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x02\0" +
                            machine.to_bytes(2, "little") + bytes(44))
            for name in cli.archive.FILES[1:]:
                path = cls.root / arch / name
                path.parent.mkdir(parents=True, exist_ok=True)
                header = bytearray(src.read_bytes())
                header[16] = 1 if path.suffix == ".o" else 3
                path.write_bytes(header)
            cls.binaries[arch] = src
        now = int(time.time())
        cls.release = dict(schema=1, repo=artifact.REPOSITORY, target="linux-x86_64", channel="stable",
                           size=10, sha256="d" * 64, reboot=False, sequence=17, version="1.2.3",
                           commit="a" * 40, issued=now, expires=now + 3600)
        cli.publish(cls.binaries, cls.root, cls.key, cls.release)
        cls.packet = (cls.root / cli.INDEX).read_bytes()

    def test_selects_an_independent_signed_command_on_both_linux_targets(self):
        class Fetch(Exception):
            pass

        def check(url, path, limit):
            self.assertTrue(url.endswith("/aos-cli.signed"), url)
            self.assertEqual(limit, artifact.MAX_SIGNED)
            raise Fetch

        with (
            patch.object(sys, "path", sys.path.copy()),
            patch.object(artifact, "fetch", check),
            patch("platform.system", return_value="Linux"),
            tempfile.TemporaryDirectory() as work,
        ):
            download = runpy.run_path(str(ROOT / "scripts/run-action"))["download"]
            for arch in ("aarch64", "x86_64"):
                with self.subTest(arch=arch), patch("platform.machine", return_value=arch), self.assertRaises(Fetch):
                    download(work)
            with patch("platform.machine", return_value="armv7l"), self.assertRaises(SystemExit):
                download(work)

    def test_only_the_requested_command_is_fetched_and_its_bytes_are_checked(self):
        requests = []

        def fetch(url, dest, limit):
            self.assertEqual(url, f"{artifact.RELEASES_URL}/download/v1.2.3/{dest.name}")
            data = (self.root / dest.name).read_bytes()
            self.assertEqual(limit, artifact.MAX_SIGNED if dest.name == cli.INDEX else len(data))
            dest.write_bytes(data)
            requests.append(dest.name)

        for arch in cli.MACHINES:
            requests.clear()
            with patch.object(artifact, "fetch", fetch), tempfile.TemporaryDirectory() as work:
                path = Path(cli.download(Path(work), self.trust, "1.2.3", "A" * 40, arch))
                self.assertEqual(requests, [cli.INDEX, cli.name(arch)])
                self.assertEqual(path.read_bytes(), self.binaries[arch].read_bytes())
                self.assertEqual(path.stat().st_mode & 0o777, 0o700)

    def test_command_download_includes_the_whole_matching_test_sdk(self):
        for arch in cli.MACHINES:
            def fetch(_url, dest, _limit):
                dest.write_bytes((self.root / dest.name).read_bytes())

            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as work, patch.object(
                artifact, "fetch", fetch
            ):
                binary = Path(cli.download(Path(work), self.trust, "1.2.3", "a" * 40, arch))
                self.assertEqual(binary.parent.name, "bin")
                self.assertEqual(binary.parent.parent.parent, Path(work))
                sdk = binary.parent.parent / "os/runtime/ci"
                for member in ("aos_bytes.h", "bytes.wasm", "byte-kernel.cjs", "aos_checks.py",
                               "libaos_bytes.so.1", "libaos_json.so.1", "bytes.node", "checks.node"):
                    self.assertTrue((sdk / member).is_file())
                self.assertEqual((sdk / "bytes.node").read_bytes()[18:20], binary.read_bytes()[18:20])
                self.assertFalse((binary.parent / "aos-worker").exists())
                self.assertFalse((binary.parent.parent / "os/trust").exists())

    def test_incomplete_or_wrong_cpu_adapters_stop_the_download(self):
        for reject in ("missing", "extra", "wrong"):
            with self.subTest(reject=reject), tempfile.TemporaryDirectory() as work:
                source = self.root / "aarch64"
                members = cli.archive.FILES
                if reject == "missing":
                    members = members[:-1]
                elif reject == "extra":
                    members = (*members, "extra")
                    (source / "extra").write_bytes(b"unexpected")
                    self.addCleanup((source / "extra").unlink)
                else:
                    path = source / "os/runtime/ci/bytes.node"
                    self.addCleanup(path.write_bytes, path.read_bytes())
                    path.write_bytes((self.root / "x86_64/os/runtime/ci/bytes.node").read_bytes())
                bundle = Path(work) / cli.name("aarch64")
                cli.archive.write(source, bundle, members)
                with self.assertRaises(ValueError):
                    cli.archive.runner(bundle, "aarch64")

    def test_index_requires_a_valid_signature_correct_role_and_current_pin(self):
        for version, ref in [("1.2.3", "b" * 40), ("1.2.2", "main")]:
            with self.assertRaises(ValueError):
                cli.authenticate(self.packet, self.trust, version, ref)
        with patch("time.time", return_value=self.release["expires"]), self.assertRaises(ValueError):
            cli.authenticate(self.packet, self.trust, "1.2.3", "")
        with self.assertRaises(subprocess.CalledProcessError):
            cli.authenticate(self.packet.replace(b"1.2.3", b"1.2.4"), self.trust, "1.2.4", "")
        # A correctly signed CLI index cannot become a host update or vice versa.
        with self.assertRaises(ValueError):
            artifact.authenticate(*artifact.split_signed(self.packet), self.trust)
        path = self.root / "host.json"
        path.write_text(json.dumps(self.release) + "\n")
        with self.assertRaises(ValueError):
            cli.authenticate(cli.sign(path, self.key), self.trust, "1.2.3", "")

    def test_only_the_assembled_revision_and_cli_set_can_be_signed(self):
        import release_inputs

        for arm in (True, False):
            with self.subTest(arm=arm), tempfile.TemporaryDirectory() as work:
                build = Path(work)
                command = build / "release/bin/aos"
                command.parent.mkdir(parents=True)
                command.write_bytes(self.binaries["x86_64"].read_bytes())
                command.chmod(0o755)
                other = build / "release-arm64/bin/aos"
                if arm:
                    other.parent.mkdir(parents=True)
                    other.write_bytes(self.binaries["aarch64"].read_bytes())
                    other.chmod(0o755)
                commit = "d" * 40
                release_inputs.record(build, commit, arm)
                # Changes to inputs after validation cannot change signed bytes.
                with release_inputs.verified(build, commit) as (source, binaries):
                    self.assertEqual(source / "bin/aos", binaries["x86_64"])
                    self.assertEqual(arm, "aarch64" in binaries)
                    command.write_bytes(b"later build")
                    self.assertEqual(binaries["x86_64"].read_bytes(), self.binaries["x86_64"].read_bytes())
                self.assertFalse(source.exists())
                with self.assertRaises(ValueError), release_inputs.verified(build, commit):
                    self.fail("mismatched host tree")
                command.write_bytes(self.binaries["x86_64"].read_bytes())
                with self.assertRaises(ValueError), release_inputs.verified(build, "e" * 40):
                    self.fail("stale revision")
                if arm:
                    other.unlink()
                else:
                    other.parent.mkdir(parents=True)
                    other.write_bytes(self.binaries["aarch64"].read_bytes())
                with self.assertRaises(ValueError), release_inputs.verified(build, commit):
                    self.fail("stale or missing architecture")

    def test_swapped_corrupt_and_wrong_architecture_bytes_never_become_executable(self):
        records = cli.authenticate(self.packet, self.trust, "1.2.3", "")
        x86 = records["x86_64"]
        payload = (self.root / cli.name("x86_64")).read_bytes()
        for data, arch, info in [
            (payload, "x86_64", records["aarch64"]),
            (payload[:-1], "x86_64", x86),
            (bytes([payload[0] ^ 1]) + payload[1:], "x86_64", x86),
            (payload, "aarch64", x86),
            (payload, "x86_64", {**x86, "executable_sha256": "0" * 64}),
        ]:
            with tempfile.TemporaryDirectory() as work:
                src = Path(work) / "download"
                src.write_bytes(data)
                dest = Path(work) / "aos"
                with self.assertRaises(ValueError):
                    cli.unpack(src, info, arch, dest)
                self.assertFalse(dest.exists())
