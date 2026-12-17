"""Exercise the gate, candidate switch and rollback with real release folders."""

import time
from contextlib import contextmanager
from functools import partial
from unittest.mock import patch

from update_host import UpdateHost
import activate
import common
import gate
import idle
import roles
import stage
import toolchain
import toolguard


class Activation(UpdateHost):
    def release_pair(self, runtime=False):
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
                version=folder.name,
                sequence=int(folder.name),
                expires=time.time() + 60,
                reboot=False,
            )
            common.save(folder / "metadata.json", signed)
        if runtime:
            support = self.slot / "os/update"
            support.mkdir()
            (support / "toolguard.py").write_text("# runtime activation protocol")
        activate.select(old)
        common.save(stage.LEDGER, signed)
        common.save(
            activate.PENDING,
            dict(
                signed,
                activation=stage.kind(self.slot),
                fingerprint=stage.slots.fingerprint(self.slot),
            ),
        )
        return base, current, old

    def test_new_work_during_verification_keeps_the_gateway_and_selection_unchanged(self):
        _, current, old = self.release_pair(runtime=True)
        for event in ("busy", "changed", "failed"):
            with self.subTest(event=event):
                called = []

                @contextmanager
                def before(*args):
                    self.assertFalse(activate.TRANSACTION.exists())
                    self.assertEqual(current.resolve(), old.resolve())
                    called.append("ready")
                    if event == "failed":
                        raise RuntimeError("offline verification failed")
                    if event == "changed":
                        (self.slot / "bin/aos-worker").write_text("modified")
                    yield lambda: self.fail("no permission to install")

                with patch.object(toolguard, "verified", before):
                    if event == "busy":
                        with patch.object(idle, "reason", return_value="work resumed"):
                            activate.apply()
                    else:
                        with self.assertRaises((ValueError, RuntimeError)):
                            activate.apply()
                self.assertEqual(called, ["ready"])
                self.service.assert_not_called()
                self.assertFalse(activate.TRANSACTION.exists())
                self.assertTrue(activate.PENDING.exists())
                self.assertEqual(current.resolve(), old.resolve())
                (self.slot / "bin/aos-worker").write_bytes(b"identical")

    def test_operator_hold_and_expiration_are_rechecked_before_interrupting_clients(self):
        base, current, previous = self.release_pair(runtime=True)
        for event in ("hold", "expire"):
            with self.subTest(event=event):
                ledger = common.load(stage.LEDGER)

                @contextmanager
                def before(*args):
                    if event == "hold":
                        (base / "hold").touch()
                    now = ledger["expires"] if event == "expire" else time.time()
                    with patch.object(time, "time", return_value=now):
                        yield lambda: self.fail("install after veto")

                with patch.object(toolguard, "verified", before):
                    activate.apply()
                self.service.assert_not_called()
                self.assertEqual(current.resolve(), previous.resolve())
                self.assertFalse(activate.TRANSACTION.exists())
                self.assertEqual(ledger, common.load(stage.LEDGER))
                self.assertEqual(activate.PENDING.exists(), event == "hold")
                self.assertEqual(
                    common.load(common.STATUS)["status"],
                    "On hold" if event == "hold" else "Expired",
                )
                (base / "hold").unlink(missing_ok=True)

    def test_activity_after_closing_the_gate_cancels_the_verified_install(self):
        _, current, previous = self.release_pair(runtime=True)

        @contextmanager
        def verified(*args):
            yield lambda: self.fail("activation after final activity check")

        with (
            patch.object(toolguard, "verified", verified),
            patch.object(idle, "reason", side_effect=[None, "session"]),
        ):
            activate.apply()
        self.assertEqual(current.resolve(), previous.resolve())
        self.assertFalse(activate.TRANSACTION.exists())
        self.assertTrue(activate.PENDING.is_file())
        self.assertEqual(
            [x.args for x in self.service.call_args_list],
            [
                ("stop", gate.PROXY, "agent-desktop.path"),
                ("start", "agent-desktop.path", gate.PROXY),
            ],
        )

    def test_runtime_checks_the_prepared_trees_once_after_the_switch(self):
        self.check_success(packages=False)

    def test_package_changes_keep_the_complete_synchronous_install(self):
        self.check_success(packages=True)

    def check_success(self, packages):
        base, current, previous = self.release_pair(runtime=True)
        actions = []

        def publish():
            self.assertTrue(activate.TRANSACTION.exists())
            self.service.assert_any_call("stop", activate.T3)
            self.assertEqual(current.resolve(), self.slot.resolve())
            actions.append("approved")

        @contextmanager
        def verified(*args):
            self.service.assert_not_called()
            self.assertEqual(current.resolve(), previous.resolve())
            actions.append("verified")
            yield publish

        with (
            patch.object(toolchain, "needs_provisioning", return_value=packages),
            patch.object(toolguard, "verified", verified),
            patch.object(stage, "components") as complete,
            patch.object(activate.subprocess, "run"),
            patch.object(activate.health, "healthy") as health,
            patch.object(activate.health, "validate_providers"),
            patch.object(activate.slots, "prune"),
        ):
            activate.apply()
        if packages:
            complete.assert_called_once_with(self.slot, prepare=False)
            self.assertEqual(actions, [])
        else:
            complete.assert_not_called()
            self.assertEqual(actions, ["verified", "approved"])
        health.assert_called_once_with("87")
        self.assertEqual(current.resolve(), self.slot.resolve())
        self.assertEqual(common.load(base / "active.json"), {"current": 87, "previous": 86})
        self.assertFalse(activate.PENDING.exists() or activate.TRANSACTION.exists())

    def test_install_failure_restores_the_prior_runtime_with_a_fresh_check(self):
        _, current, old = self.release_pair(runtime=True)
        steps = []

        @contextmanager
        def before(*args):
            self.service.assert_not_called()
            self.assertFalse(activate.TRANSACTION.exists())
            steps.append("verified")

            def publish():
                self.assertTrue(activate.TRANSACTION.exists())
                self.assertEqual(current.resolve(), self.slot.resolve())
                self.service.assert_any_call("stop", activate.T3)
                steps.append("approved")
                raise RuntimeError("activation refused")

            yield publish

        with (
            patch.object(toolguard, "verified", before),
            patch.object(stage, "components") as verify,
            patch.object(activate.subprocess, "run"),
            patch.object(activate.health, "healthy"),
            patch.object(activate.health, "validate_providers"),
            self.assertRaisesRegex(RuntimeError, "activation refused"),
        ):
            activate.apply()
        self.assertEqual(steps, ["verified", "approved"])
        verify.assert_called_once_with(old, prepare=False)
        self.assertEqual(current.resolve(), old.resolve())
        self.assertEqual(common.load(common.STATUS)["status"], "Rolled back")
        self.assertFalse(activate.TRANSACTION.exists())

    def test_bad_ci_sdk_switch_restores_the_prior_worker_without_restarting_t3(self):
        base, current, old = self.release_pair()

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
