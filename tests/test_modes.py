"""Exercise the real selector and crash journal without touching the service manager."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import common
import gate
import idle
import mode
import roles


class ModeTests(unittest.TestCase):
    def setUp(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.multiple(roles, CONFIG=base, LINK=base / "mode"))
        self.enterContext(
            patch.multiple(
                mode,
                DATA=base,
                JOURNAL=base / "change",
                CURRENT=base,
                TRANSACTION=base / "tx",
                PENDING=base / "pending",
                DRAIN=base / "drain",
            )
        )
        self.enterContext(patch.multiple(idle, DRAIN=mode.DRAIN, QUIET=base / "quiet"))
        self.enterContext(patch.object(gate, "MARKER", base / "gate"))
        self.enterContext(patch.object(idle, "needs_reboot", return_value=False))
        self.enterContext(patch.object(idle, "shutdown_pending", return_value=False))
        self.reason = self.enterContext(patch.object(idle, "reason", return_value=None))
        self.service = self.enterContext(patch.object(mode, "service"))
        self.enterContext(patch.object(gate, "service", self.service))
        self.health = self.enterContext(patch.object(mode.health, "healthy"))
        common.save(base / "metadata.json", {"version": "test"})
        roles.provision()

    def test_persistent_modes_and_no_restart_of_unchanged_services(self):
        self.assertEqual(roles.current(), "both")
        mode.change("agents")
        self.service.assert_any_call("stop", mode.WORKER)
        self.service.reset_mock()
        mode.change("ci")
        self.service.assert_any_call("stop", "agent-t3-gateway.service", mode.T3)
        self.service.assert_any_call("start", mode.WORKER)
        gate.reopen()
        self.assertFalse(
            any(
                gate.PROXY in c.args and c.args[0] == "start"
                for c in self.service.call_args_list
            )
        )
        roles.provision()
        self.assertEqual(roles.current(), "ci")
        self.assertFalse((roles.LINK / "agents").exists())
        self.service.reset_mock()
        mode.change("ci")
        self.service.assert_not_called()
        mode.change("both")
        self.service.assert_any_call("start", "agent-initialize.service", timeout=100)
        self.assertEqual(roles.current(), "both")
        self.assertFalse(mode.DRAIN.exists() or mode.JOURNAL.exists())

    def test_first_boot_only_installs_selected_gates_and_rejects_bad_markers(self):
        roles.LINK.unlink()
        roles.provision("ci")
        self.assertEqual(roles.current(), "ci")
        with self.assertRaises(ValueError):
            roles.provision("agents")
        (roles.LINK / "agents").touch()
        with self.assertRaises(ValueError):
            roles.current()

    def test_running_work_and_activation_block_a_switch(self):
        mode.PENDING.touch()
        with self.assertRaisesRegex(RuntimeError, "pending"):
            mode.change("ci")
        mode.PENDING.unlink()
        self.reason.return_value = "jobs in progress"
        with self.assertRaisesRegex(RuntimeError, "jobs"):
            mode.change("agents")
        self.service.assert_not_called()
        self.reason.side_effect = [None, "terminal opened"]
        with self.assertRaisesRegex(RuntimeError, "terminal"):
            mode.change("ci")
        self.assertEqual(roles.current(), "both")
        self.assertFalse(mode.DRAIN.exists())
        self.assertFalse(
            any(
                mode.T3 in c.args and c.args[0] == "stop"
                for c in self.service.call_args_list
            )
        )

    def test_unhealthy_switch_and_interrupted_recovery_return_to_original_mode(self):
        self.health.side_effect = [RuntimeError("unhealthy"), None]
        with self.assertRaisesRegex(RuntimeError, "unhealthy"):
            mode.change("ci")
        self.assertEqual(roles.current(), "both")
        self.assertFalse(mode.JOURNAL.exists())
        self.health.side_effect = KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            mode.change("agents")
        self.assertEqual(roles.current(), "agents")
        self.assertTrue(mode.DRAIN.exists())
        self.service.reset_mock()
        self.assertTrue(mode.recover(booting=True))
        self.service.assert_not_called()
        self.assertEqual(roles.current(), "both")
        self.assertFalse(mode.JOURNAL.exists() or mode.DRAIN.exists())
