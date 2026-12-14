"""Exercise package trust, signed inputs and the idle gate without changing the host."""

import hashlib
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import common
import gate
import idle
import packages
import roles
import toolchain


class Packages(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def test_only_complete_nonremoving_transactions_from_trusted_ubuntu(self):
        sample = (
            "Inst tmux [3.4-1] (3.4-2 Ubuntu:24.04/noble-updates [amd64])\n"
            "Inst libdep:amd64 (1:2.0 Ubuntu:24.04/noble [amd64])\n"
            "Conf libdep:amd64 (1:2.0 Ubuntu:24.04/noble [amd64])\nConf tmux (3.4-2)\n"
        )
        self.assertEqual(packages.transaction(sample), {"tmux": "3.4-2", "libdep:amd64": "1:2.0"})
        for extra in (
            "Remv other",
            "Purg unrelated",
            "Conf other",
            "Inst tmux [3.4] (3.5)",
            "Inst broken",
        ):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                packages.transaction(sample + extra)
        trusted = SimpleNamespace(archive="noble-updates", origin="Ubuntu", trusted=True)
        self.assertTrue(packages.trusted(SimpleNamespace(origins=[trusted])))
        for field in ({"archive": "unstable"}, {"trusted": False}, {"origin": "Vendor"}):
            other = SimpleNamespace(**(vars(trusted) | field))
            self.assertFalse(packages.trusted(SimpleNamespace(origins=[trusted, other])))

    def test_recheck_disallows_substituted_and_unplanned_packages(self):
        file = self.base / "package.deb"
        file.write_bytes(b"fixture")
        plan = {"hashes": {"example": hashlib.sha256(file.read_bytes()).hexdigest()}}
        packages.verify(self.base, plan)
        other = self.base / "other.deb"
        other.write_bytes(b"fixture")
        with self.assertRaises(ValueError):
            packages.verify(self.base, plan)
        other.unlink()
        file.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            packages.verify(self.base, plan)
        file.unlink()
        file.symlink_to(self.base)
        with self.assertRaises(ValueError):
            packages.verify(self.base, plan)

    def test_daily_upgrades_require_idle_and_reopen_the_gate_on_failure(self):
        self.check_upgrade_failure("both")

    def test_failed_upgrade_in_ci_mode_keeps_agent_entry_points_closed(self):
        self.check_upgrade_failure("ci")

    def check_upgrade_failure(self, mode):
        self.enterContext(patch.multiple(roles, CONFIG=self.base, LINK=self.base / "mode"))
        roles.provision(mode)
        slot = self.base / "slot"
        native = slot / "os/native"
        native.mkdir(parents=True)
        (native / "development.txt").write_text("tmux\n")
        (self.base / "owner").touch()
        common.save(slot / "metadata.json", {"sequence": 88})
        pending = self.base / "packages.json"
        status = self.base / "development.json"
        marker = self.base / "gate"
        boot = self.base / "boot"
        boot.write_text("test")
        self.enterContext(
            patch.multiple(
                toolchain,
                CURRENT=slot,
                CONFIG=self.base,
                BOOT=boot,
                PENDING=pending,
                PROFILE=status,
            )
        )
        self.enterContext(patch.multiple(gate, MARKER=marker, BOOT=boot))
        self.enterContext(patch.object(toolchain, "active", return_value=False))
        self.enterContext(patch.object(toolchain, "configure"))
        self.enterContext(patch.object(toolchain, "report"))
        self.enterContext(patch.object(idle, "reset"))
        self.enterContext(patch.object(packages, "installed", return_value={"tmux": "3.4-1"}))
        service = self.enterContext(patch.object(gate, "service"))
        prepare = self.enterContext(
            patch.object(
                packages,
                "prepare",
                return_value={"targets": ["tmux=3.4-2"], "versions": {"tmux": "3.4-2"}},
            )
        )
        apply = self.enterContext(patch.object(packages, "apply", side_effect=ValueError("drift")))
        permitted = self.enterContext(patch.object(idle, "permitted", return_value=False))
        reason = self.enterContext(patch.object(idle, "reason", return_value="work resumed"))
        toolchain.refresh()
        self.assertTrue(pending.exists())
        toolchain.refresh(manual=True)
        prepare.assert_called_once()
        toolchain.maintain()
        self.assertTrue(pending.exists())
        service.assert_not_called()
        permitted.return_value = True
        toolchain.maintain()
        apply.assert_not_called()
        self.assertFalse(marker.exists())
        self.assertTrue(pending.exists())
        reason.return_value = None
        with self.assertRaisesRegex(ValueError, "drift"):
            toolchain.maintain()
        self.assertFalse(marker.exists())
        self.assertFalse(pending.exists())
        if mode == "both":
            self.assertEqual(service.call_args.args[0], "start")
        else:
            self.assertTrue(service.called)
            self.assertTrue(all(call.args[0] == "stop" for call in service.call_args_list))
        self.assertEqual(common.load(status)["status"], "Delayed")
        self.assertTrue(toolchain.due(500, {"checked": 600}))
        self.assertFalse(toolchain.due(500, {"checked": 400}))
        self.assertTrue(toolchain.due(400 + 86400, {"checked": 400}))
