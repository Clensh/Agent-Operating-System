"""Use real durable state files and keep every service operation local to the test."""

import sys
import tempfile
import time
import unittest
from functools import partial
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import activate
import common
import gate
import idle
import main
import packages
import roles
import stage
import toolchain


class Maintenance(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name)
        self.enterContext(patch.multiple(roles, CONFIG=base, LINK=base / "mode"))
        self.enterContext(patch.object(main.mode, "JOURNAL", base / "mode-change"))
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

    def native_profile(self):
        base = self.slot.parent.parent
        native = self.slot / "os/native"
        native.mkdir(parents=True)
        (native / "development.txt").write_text("tmux\n")
        (base / "owner").touch()
        common.save(self.slot / "metadata.json", {"sequence": 87, "version": "0.4.2"})
        paths = {"CURRENT": self.slot, "CONFIG": base, "PROFILE": base / "inventory"}
        self.enterContext(patch.multiple(common, **paths, DATA=base))
        self.enterContext(
            patch.multiple(toolchain, **paths, REQUIRED=base / "required", PENDING=base / "daily")
        )
        self.enterContext(
            patch.multiple(activate, CURRENT=self.slot, TRANSACTION=base / "transaction")
        )
        self.enterContext(patch.object(activate.subprocess, "run"))
        self.enterContext(patch.object(activate.slots, "prune"))

    def test_verified_binary_updates_refresh_the_inventory_without_reusing_old_plans(self):
        self.native_profile()
        with patch.object(packages, "installed", return_value={"tmux": "3.4-2"}) as inspect:
            for kind in ("worker", "live"):
                with self.subTest(kind=kind):
                    common.save(toolchain.PROFILE, {"sequence": 86, "versions": {"tmux": "3.4-1"}})
                    common.save(toolchain.PENDING, {"sequence": 86, "plan": {"targets": ["old"]}})
                    tx = {"new": 87, "old": 86, "reboot": False, "kind": kind}
                    activate.finish(tx)
                    self.assertFalse(toolchain.PENDING.exists())
                    self.assertEqual(common.load(common.STATUS)["development"]["installed"], 1)
                    state = common.load(toolchain.PROFILE)
                    self.assertEqual(state["sequence"], 87)
                    self.assertEqual(state["versions"], {"tmux": "3.4-2"})
                    self.assertTrue(toolchain.due(500, state))
                    common.save(toolchain.PENDING, {"sequence": 87})
                    activate.finish(tx)
                    self.assertTrue(toolchain.PENDING.is_file())
            self.assertEqual(inspect.call_count, 2)

    def test_failed_inventory_read_keeps_a_verified_release_bootable_and_retries(self):
        self.native_profile()
        common.save(activate.TRANSACTION, {"phase": "verified"})
        common.save(toolchain.PROFILE, {"sequence": 86, "versions": {"tmux": "old"}})
        with (
            patch.object(packages, "installed", side_effect=RuntimeError("busy")),
            patch("builtins.print"),
        ):
            activate.finish({"new": 87, "old": 86, "kind": "worker", "reboot": False})
        self.assertFalse(activate.TRANSACTION.exists())
        self.assertEqual(common.load(common.STATUS)["status"], "Active")
        self.assertIsNone(common.load(common.STATUS)["development"])
        with (
            patch.object(packages, "installed", return_value={"tmux": "3.4"}),
            patch.object(packages, "prepare", return_value={"targets": []}),
        ):
            toolchain.refresh()
        self.assertEqual(common.load(toolchain.PROFILE)["sequence"], 87)
        self.assertEqual(common.load(toolchain.PROFILE)["status"], "Up to date")

    def test_bad_ci_sdk_switch_restores_the_prior_worker_without_restarting_t3(self):
        base = self.slot.parent.parent
        current = base / "current"
        old = self.slot.with_name("86")
        self.enterContext(
            patch.multiple(common, CURRENT=current, RELEASES=self.slot.parent, DATA=base)
        )
        self.enterContext(
            patch.multiple(
                activate, BASE=base, CURRENT=current, TRANSACTION=base / "switch", BOOT=gate.BOOT
            )
        )
        self.enterContext(patch.object(stage, "kind", partial(stage.kind, active=current)))
        self.enterContext(patch.object(idle, "permitted", return_value=True))
        self.enterContext(patch.object(idle, "reason", return_value=None))
        self.enterContext(patch.object(roles, "enabled", return_value=True))

        for folder in (old, self.slot):
            (folder / "os/runtime/ci").mkdir(parents=True)
            (folder / "os/runtime/ci/bytes.wasm").write_text(folder.name)
            (folder / "os/providers.json").write_text("{}")
            (folder / "bin").mkdir()
            (folder / "bin/aos-worker").write_bytes(b"identical")
            signed = dict(
                version=folder.name, sequence=int(folder.name), expires=time.time() + 60,
                reboot=False,
            )
            common.save(folder / "metadata.json", signed)
        activate.select(old)
        common.save(stage.LEDGER, signed)
        common.save(
            activate.PENDING,
            dict(signed, activation="worker", fingerprint=stage.slots.fingerprint(self.slot)),
        )

        seen = []

        def check(version):
            self.assertEqual((current / "os/runtime/ci/bytes.wasm").read_text(), version)
            seen.append((version, common.load(common.STATUS).get("status")))
            if version == "87":
                raise RuntimeError("unhealthy worker")

        with (
            patch.object(activate.health, "healthy", check),
            patch.object(activate, "configure", side_effect=AssertionError("runtime reinstall")),
            self.assertRaisesRegex(RuntimeError, "unhealthy worker"),
        ):
            activate.apply()
        self.assertEqual([version for version, _ in seen], ["87", "86"])
        self.assertEqual(seen[0][1], "Activating")
        self.assertEqual(current.resolve(), old.resolve())
        self.assertTrue((base / "failed-87").exists())
        self.assertFalse(activate.PENDING.exists() or activate.TRANSACTION.exists())
        self.assertEqual(common.load(common.STATUS)["status"], "Rolled back")
        self.assertTrue(all(activate.T3 not in call.args for call in self.service.call_args_list))

    def test_a_missing_required_tool_forces_provisioning_on_an_unchanged_runtime(self):
        self.native_profile()
        (self.slot / "bin").mkdir()
        (self.slot / "bin/aos-worker").touch()
        common.save(toolchain.REQUIRED, {"sequence": 86})
        self.assertEqual(stage.kind(self.slot, self.slot), "live")
        with (
            patch.object(packages, "installed", return_value={}),
            patch.object(packages, "prepare", return_value={"targets": ["tmux"]}),
        ):
            toolchain.provision(self.slot, prepare=True)
        self.assertEqual(stage.kind(self.slot, self.slot), "runtime")
        with patch.object(packages, "installed", return_value={"tmux": "3.4-2"}):
            toolchain.provision(self.slot, prepare=True)
        self.assertEqual(stage.kind(self.slot, self.slot), "live")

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
