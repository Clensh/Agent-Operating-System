"""Use real durable state files and keep every service operation local to the test."""

import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import activate
import common
import gate
import idle
import main
import stage


class Maintenance(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name)
        self.slot = base / "releases/87"
        self.slot.mkdir(parents=True)
        for module, changes in (
            (common, {"PENDING": base / "pending", "STATUS": base / "status"}),
            (idle, {"DRAIN": base / "drain", "QUIET": base / "quiet", "CONFIG": base}),
            (stage, {"LEDGER": base / "ledger", "DATA": base}),
            (
                main,
                {
                    "PENDING": base / "pending",
                    "DRAIN": base / "drain",
                    "TRANSACTION": base / "transaction",
                    "DATA": base,
                },
            ),
            (
                activate,
                {
                    "PENDING": base / "pending",
                    "CONFIG": base,
                    "RELEASES": self.slot.parent,
                    "DATA": base,
                },
            ),
        ):
            self.enterContext(patch.multiple(module, **changes))
        boot = base / "boot"
        boot.write_text("A")
        self.enterContext(patch.multiple(gate, BOOT=boot, MARKER=base / "reboot-gate.json"))
        self.enterContext(patch.object(idle, "shutdown_pending", return_value=False))
        self.service = self.enterContext(patch.object(gate, "service"))
        self.enterContext(patch.object(activate, "service", self.service))
        self.enterContext(patch.object(activate.os, "sync"))

    def test_expired_slot_releases_admission_preserving_the_rollback_floor(self):
        signed = {"sequence": 87, "expires": int(time.time()) - 1}
        common.save(stage.LEDGER, signed)
        common.save(self.slot / "metadata.json", signed)
        common.save(common.PENDING, dict(signed, activation="worker"))
        common.save(idle.DRAIN, {})
        common.save(idle.QUIET, {"boot": "prior", "since": 10})
        main.command("maintain", None)
        self.service.assert_not_called()
        self.assertEqual(common.load(stage.LEDGER), signed)
        self.assertEqual(common.load(common.STATUS)["status"], "Expired")
        for marker in (idle.DRAIN, idle.QUIET, common.PENDING):
            self.assertFalse(marker.exists())
        with (
            patch.object(idle, "needs_reboot", return_value=True),
            patch.object(gate, "reboot") as restart,
        ):
            main.command("maintain", None)
            restart.assert_called_once()

    def test_periodic_check_does_not_hold_a_draining_machine_behind_the_network(self):
        common.save(idle.DRAIN, {})
        common.save(common.PENDING, {"sequence": 87})
        with (
            patch.object(stage, "stage") as download,
            patch.object(activate, "apply") as apply,
        ):
            main.command("check", None)
            apply.assert_called_once()
            download.assert_not_called()

    def test_a_login_during_a_slow_disk_flush_cancels_the_reboot_and_reopens_the_gate(
        self,
    ):
        common.save(idle.DRAIN, {})
        busy = []
        activate.os.sync.side_effect = lambda: busy.append("An interactive login is active.")
        with (
            patch.object(idle, "permitted", return_value=True),
            patch.object(idle, "reason", side_effect=lambda _: next(iter(busy), None)),
            patch.object(idle, "needs_reboot", return_value=True),
        ):
            gate.reboot()
        self.assertEqual([call.args[0] for call in self.service.call_args_list], ["stop", "start"])
        self.assertFalse(idle.DRAIN.exists())
        self.assertEqual(common.load(common.STATUS)["status"], "Deferred")

    def test_interrupted_reboot_recovers_even_if_the_public_drain_flag_was_lost(self):
        def power_loss(*_):
            self.assertEqual(common.load(gate.MARKER)["boot"], "A")
            raise SystemExit

        self.service.side_effect = power_loss
        with patch.object(idle, "permitted", return_value=True), self.assertRaises(SystemExit):
            gate.reboot()
        self.service.reset_mock(side_effect=True)
        self.assertTrue(gate.MARKER.exists())
        main.command("maintain", None)
        self.service.assert_called_once_with("start", "agent-desktop.path", gate.PROXY)
        self.assertFalse(gate.MARKER.exists())

    def test_boot_consumes_old_gate_without_a_recursive_service_start(self):
        common.save(gate.MARKER, {"boot": "A"})
        gate.BOOT.write_text("B")
        gate.recover(booting=True)
        self.service.assert_not_called()
        self.assertFalse(gate.MARKER.exists())
