"""Exercise updater safety using real files, symlinks and service identity rules."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import idle
import slots


class Slots(unittest.TestCase):
    def test_idle_classification_binds_older_workers_to_their_service(self):
        worker = Path("/opt/agent-os/releases/64/bin/aos-worker")
        unit = "0::/agentos.slice/agent-worker.service"
        t3 = Path("/opt/agent-os/tools/t3-1.0.0/t3")
        self.assertTrue(idle.managed_process(worker, unit, t3))
        self.assertFalse(idle.managed_process(worker, unit.replace("worker", "desktop"), t3))
        self.assertFalse(idle.managed_process(Path("/tmp/bin/aos-worker"), unit, t3))
        self.assertFalse(idle.managed_process(t3, unit, t3))
        self.assertTrue(idle.managed_process(t3, unit.replace("worker", "t3"), t3))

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
