"""Check the first-session migration with real Xfce preferences on disk."""

import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "os/runtime"))
import panel


class Desktop(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.config = self.home / ".config"
        self.channels = self.config / "xfce4/xfconf/xfce-perchannel-xml"
        self.channels.mkdir(parents=True)
        self.layout = self.channels / "xfce4-panel.xml"

    def test_existing_layout_or_symlink_suppresses_migration(self):
        previous = self.home / "custom-panel.xml"
        previous.write_text('<channel name="xfce4-panel" version="1.0"/>')
        self.layout.symlink_to(previous)
        panel.seed(self.home)
        self.assertTrue(self.layout.is_symlink())
        self.layout.unlink()
        self.layout.write_bytes(previous.read_bytes())
        panel.seed(self.home)
        self.assertEqual(self.layout.read_bytes(), previous.read_bytes())
        self.assertFalse((self.config / "agent-os/panel-v2").exists())
        self.assertFalse((self.config / "xfce4/panel").exists())

    def test_first_boot_wires_launchers_and_preserves_personal_settings(self):
        css = self.config / "gtk-3.0/gtk.css"
        css.parent.mkdir()
        terminal = self.channels / "xfce4-terminal.xml"
        css.write_text("button { padding: 1px; }")
        terminal.write_text('<channel name="xfce4-terminal" version="1.0"/>')
        originals = {path: path.read_bytes() for path in (css, terminal)}
        panel.seed(self.home)
        plugins = ET.parse(self.layout).find("property[@name='plugins']")
        launchers = plugins.findall("property[@value='launcher']")
        self.assertEqual(len(launchers), len(panel.APPS))
        for launcher in launchers:
            number = launcher.get("name").split("-")[-1]
            name = launcher.find("property/value").get("value")
            desktop = self.config / "xfce4/panel" / f"launcher-{number}" / name
            icon = next(
                line[5:] for line in desktop.read_text().splitlines() if line.startswith("Icon=")
            )
            self.assertTrue(Path(icon).is_file())
        icons = self.home / ".local/share/icons/AgentOS"
        self.assertTrue((icons / "index.theme").is_file())
        for names in panel.ICONS.values():
            for name in names:
                self.assertTrue((icons / "scalable/apps" / f"{name}.svg").is_file())
        self.layout.write_text("user moved launchers")
        panel.seed(self.home)
        self.assertEqual(self.layout.read_text(), "user moved launchers")
        self.assertEqual({path: path.read_bytes() for path in originals}, originals)
