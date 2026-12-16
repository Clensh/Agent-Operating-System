"""Exercise updater safety using real files, symlinks and service identity rules."""

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import artifact
import idle
import slots
import stage


def release_pair(root: Path):
    candidate, active = root / "new", root / "old"
    for slot in (candidate, active):
        (slot / "bin").mkdir(parents=True)
        (slot / "bin/aos-worker").write_bytes(b"worker")
        (slot / "os/runtime/ci").mkdir(parents=True)
        doc = slot / "os/runtime/instructions.md"
        doc.write_text("previous")
        doc.chmod(0o644)
    return candidate, active


class Slots(unittest.TestCase):
    def test_instruction_edits_follow_current_without_restarting_t3(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home, link = root / "home", root / "current"
            candidate, active = release_pair(root)
            runtime = candidate / "os/runtime"
            instructions = runtime / "instructions.md"
            link.symlink_to(active)
            # Match the stable link created by os/runtime/guidance.
            tips = home / ".codex/AGENTS.md"
            tips.parent.mkdir(parents=True)
            tips.symlink_to(link / "os/runtime/instructions.md")
            self.assertEqual(tips.read_text(), "previous")
            before = slots.fingerprint(candidate)
            instructions.write_text("updated")
            self.assertNotEqual(slots.fingerprint(candidate), before)
            self.assertEqual(stage.kind(candidate, link), "live")
            (root / "next").symlink_to(candidate)
            (root / "next").replace(link)
            self.assertEqual(tips.read_text(), "updated")

            (root / "next").symlink_to(active)
            (root / "next").replace(link)
            self.assertEqual(tips.read_text(), "previous")
            (runtime / "ci/sdk").write_text("updated")
            self.assertEqual(stage.kind(candidate, link), "worker")

    def test_instruction_shortcut_excludes_modes_names_and_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            new, old = release_pair(Path(tmp))
            doc = new / "os/runtime/instructions.md"
            doc.write_text("updated")
            self.assertEqual(stage.kind(new, old), "live")
            for mode in (0o755, 0o664, 0o600):
                doc.chmod(mode)
                self.assertEqual(stage.kind(new, old), "runtime")
            # Matching executable modes must not qualify as live data either.
            prior = old / "os/runtime/instructions.md"
            for item in (prior, doc):
                item.chmod(0o755)
            self.assertEqual(stage.kind(new, old), "runtime")
            prior.chmod(0o644)
            doc.unlink()
            self.assertEqual(stage.kind(new, old), "runtime")
            doc.symlink_to(old / "os/runtime/instructions.md")
            self.assertEqual(stage.kind(new, old), "runtime")
            doc.unlink()
            doc.write_text("new")
            doc.chmod(0o644)
            (old / "os/instructions.md").write_text("old")
            (new / "os/instructions.md").write_text("new")
            self.assertEqual(stage.kind(new, old), "runtime")

    def test_ci_sdk_changes_only_restart_the_worker(self):
        with tempfile.TemporaryDirectory() as tmp:
            candidate, active = release_pair(Path(tmp))
            for slot in (candidate, active):
                (slot / "os/runtime/ci/libaos_bytes.so.1").write_bytes(b"old")
                (slot / "os/runtime/install").write_bytes(b"install")

            self.assertEqual(stage.kind(candidate, active), "live")
            sdk = candidate / "os/runtime/ci"
            fingerprint = slots.fingerprint(candidate)
            (sdk / "libaos_bytes.so.1").write_bytes(b"new")
            self.assertNotEqual(slots.fingerprint(candidate), fingerprint)
            self.assertEqual(stage.kind(candidate, active), "worker")
            (sdk / "libaos_bytes.so.1").unlink()
            (sdk / "bytes.wasm").touch()
            self.assertEqual(stage.kind(candidate, active), "worker")

            # An unrelated change always wins, even with a changed worker.
            (candidate / "bin/aos-worker").write_bytes(b"updated")
            installer = candidate / "os/runtime/install"
            installer.chmod(0o755)
            self.assertEqual(stage.kind(candidate, active), "runtime")
            installer.chmod((active / "os/runtime/install").stat().st_mode & 0o777)
            self.assertEqual(stage.kind(candidate, active), "worker")
            (candidate / "os/runtime/tools.json").write_text("{}")
            self.assertEqual(stage.kind(candidate, active), "runtime")

    def test_comparison_does_not_skip_unexpected_links_or_other_ci_directories(self):
        with tempfile.TemporaryDirectory() as tmp:
            target, current = release_pair(Path(tmp))
            for slot in (current, target):
                (slot / "os/ci").mkdir(parents=True)
                (slot / "os/ci/config").write_bytes(b"same")
            other = target / "os/ci/config"
            other.write_bytes(b"changed")
            self.assertEqual(stage.kind(target, current), "runtime")
            other.unlink()
            other.symlink_to(current / "os/ci/config")
            self.assertEqual(stage.kind(target, current), "runtime")
            other.unlink()
            other.write_bytes(b"same")
            folder = target / "os/runtime/ci"
            folder.rmdir()
            self.assertEqual(stage.kind(target, current), "runtime")
            folder.symlink_to(current / "os/runtime/ci")
            self.assertEqual(stage.kind(target, current), "runtime")

    def test_idle_classification_binds_older_workers_to_their_service(self):
        worker = Path("/opt/agent-os/releases/64/bin/aos-worker")
        unit = "0::/agentos.slice/agent-worker.service"
        t3 = Path("/opt/agent-os/tools/t3-1.0.0/t3")
        self.assertTrue(idle.managed_process(worker, unit, t3))
        self.assertFalse(idle.managed_process(worker, unit.replace("worker", "desktop"), t3))
        self.assertFalse(idle.managed_process(Path("/tmp/bin/aos-worker"), unit, t3))
        self.assertFalse(idle.managed_process(t3, unit, t3))
        self.assertTrue(idle.managed_process(t3, unit.replace("worker", "t3"), t3))

    def test_digest_preserves_order_modes_aliases_and_the_last_partial_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            folder = root / "a"
            folder.mkdir(mode=0o755)
            folder.chmod(0o755)
            body = bytes(range(256)) * 1024 + b"tail"
            source = folder / 'data"λ'
            source.write_bytes(body)
            source.chmod(0o755)
            (root / "a!").touch(mode=0o644)
            (root / "a!").chmod(0o644)
            (root / "empty").mkdir()
            (root / "empty").chmod(0o700)
            (root / "link").symlink_to('a/data"λ')
            records = [
                ["a", 0o755, None],
                ['a/data"λ', 0o755, hashlib.sha256(body).hexdigest()],
                ["a!", 0o644, hashlib.sha256(b"").hexdigest()],
                ["empty", 0o700, None],
                ["link", "link", 'a/data"λ'],
            ]
            encoded = b"".join(json.dumps(r, separators=(",", ":")).encode() for r in records)
            self.assertEqual(
                slots.fingerprint(root, internal_links=True), hashlib.sha256(encoded).hexdigest()
            )

    def test_a_source_changed_during_a_verified_read_is_not_certified(self):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "data"
            file.write_bytes(b"0123456789")
            original = file.stat()
            with self.assertRaisesRegex(ValueError, "changed"):
                with artifact.regular_file(file) as stream:
                    self.assertEqual(stream.read(4), b"0123")
                    file.write_bytes(b"truncated")
                    stream.read()
            with self.assertRaisesRegex(ValueError, "changed"):
                with artifact.regular_file(file, original):
                    self.fail("read a replacement")

    def test_staged_file_corruption_replacement_and_mode_changes_are_visible(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "aos"
            cli.write_text("original")
            expected = slots.fingerprint(root)
            cli.write_text("modified")
            self.assertNotEqual(slots.fingerprint(root), expected)
            cli.write_text("original")
            cli.chmod(0o755)
            self.assertNotEqual(slots.fingerprint(root), expected)
            cli.unlink()
            cli.symlink_to("/dev/null")
            with self.assertRaises(ValueError):
                slots.fingerprint(root)

    def test_prune_keeps_current_previous_shared_pins_and_unmanaged_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            releases = Path(tmp) / "releases"
            tools = Path(tmp) / "tools"
            for seq in range(1, 5):
                slot = releases / str(seq)
                (slot / "os").mkdir(parents=True)
                (slot / "metadata.json").write_text(json.dumps({"sequence": seq}))
                pins = {"t3": {"version": f"1.0.{seq}"}, "codex": {"version": "2.0.0"}}
                (slot / "os/providers.json").write_text(json.dumps(pins))
                (slot / "os/runtime").mkdir()
                tools_pin = {"gh": {"version": f"1.0.{seq}"}}
                (slot / "os/runtime/tools.json").write_text(json.dumps(tools_pin))
                for name, spec in (pins | tools_pin).items():
                    path = tools / f"{name}-{spec['version']}"
                    path.mkdir(parents=True, exist_ok=True)
                    (path / ".digest").touch()
            (releases / "0").mkdir()
            (releases / "partial").symlink_to(tools)
            (tools / "other").mkdir()
            slots.prune(3, 2, releases, tools)
            self.assertEqual({p.name for p in releases.iterdir()}, {"0", "2", "3", "4", "partial"})
            self.assertEqual(
                {p.name for p in tools.iterdir()},
                {
                    "t3-1.0.2",
                    "t3-1.0.3",
                    "t3-1.0.4",
                    "codex-2.0.0",
                    "gh-1.0.2",
                    "gh-1.0.3",
                    "gh-1.0.4",
                    "other",
                },
            )
