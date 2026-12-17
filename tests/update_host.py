"""Use real durable state files and keep every service operation local to the test."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/update"))
import activate
import common
import gate
import idle
import main
import roles
import stage


class UpdateHost(unittest.TestCase):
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
