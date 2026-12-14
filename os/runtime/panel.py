"""Seed a native Xfce workspace before xfconfd starts. Keep personal layouts."""

import hashlib
import re
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).absolute().parent
RELEASE = HERE.parent.parent
# The previous stock Xfce layout has timestamped .desktop references.
STOCK = "79e361ae7e18cf833b631cb911fa9981228a21cf5daf33cc866866238d81897a"
STOCK_LAUNCHERS = "c8144ad327f8f9e6546fd47a92cd473115f283df0cb1b013de5af5f715698746"
APPS = {
    "projects": ("Projects", "thunar /home/agent/Projects"),
    "terminal": ("Terminal", "xfce4-terminal --working-directory=/home/agent/Projects"),
    "t3": ("T3 Code", f"/usr/bin/python3 -IB {HERE}/open-t3.py"),
    "browser": ("Firefox", "firefox-esr --new-window about:home"),
    "editor": ("Text Editor", "mousepad"),
}
ICONS = {
    "projects": ("org.xfce.thunar", "Thunar", "system-file-manager"),
    "terminal": ("org.xfce.terminal", "xfce4-terminal", "utilities-terminal"),
    "browser": ("firefox-esr", "firefox"),
    "editor": ("org.xfce.mousepad", "mousepad"),
}


def install_icons(home):
    icons = home / ".local/share/icons/AgentOS"
    if icons.exists() or icons.is_symlink():
        return
    directory = icons / "scalable/apps"
    directory.mkdir(parents=True)
    for key, names in ICONS.items():
        for name in names:
            (directory / f"{name}.svg").symlink_to(RELEASE / f"web/dock/{key}.svg")
    (icons / "index.theme").symlink_to(HERE / "icons.theme")


def is_stock(config, previous):
    canonical = re.sub(rb"\b[0-9]+\.desktop\b", b"-launcher-", previous)
    if hashlib.sha256(canonical).hexdigest() != STOCK:
        return False
    files = sorted((config / "panel").glob("launcher-*/*.desktop"))
    if len(files) != 3 or any(f.is_symlink() or not f.is_file() for f in files):
        return False
    entries = b"".join(f.read_bytes() for f in files)
    return hashlib.sha256(entries).hexdigest() == STOCK_LAUNCHERS


def seed(home):
    base = home / ".config"
    config = base / "xfce4"
    panel = config / "xfconf/xfce-perchannel-xml/xfce4-panel.xml"
    state = base / "agent-os"
    state.mkdir(parents=True, exist_ok=True)
    marker = state / "panel-v2"
    if marker.exists():
        return
    if panel.is_symlink():
        return
    previous = panel.read_bytes() if panel.is_file() else b""
    if previous:
        if not is_stock(config, previous):
            return
        backup = state / "panel-before-v2.xml"
        if not backup.exists():
            with backup.open("xb") as file:
                file.write(previous)
    tree = ET.parse(HERE / "panel.xml")
    plugins = tree.find("property[@name='plugins']")
    for number, (key, (name, command)) in enumerate(APPS.items(), 41):
        folder = config / "panel" / f"launcher-{number}"
        folder.mkdir(parents=True, exist_ok=True)
        app = folder / f"aos-{key}.desktop"
        data = (
            f"[Desktop Entry]\nVersion=1.0\nType=Application\nName={name}\n"
            f"Exec={command}\nIcon={RELEASE}/web/dock/{key}.svg\n"
            "Terminal=false\nStartupNotify=false\n"
        )
        if app.is_symlink():
            return
        if not app.exists():
            with app.open("x") as f:
                f.write(data)
        elif app.read_text() != data:
            return
        item = ET.SubElement(
            plugins, "property", name=f"plugin-{number}", type="string", value="launcher"
        )
        items = ET.SubElement(item, "property", name="items", type="array")
        ET.SubElement(items, "value", type="string", value=app.name)
    css = base / "gtk-3.0/gtk.css"
    if not css.exists() and not css.is_symlink():
        css.parent.mkdir(parents=True, exist_ok=True)
        css.symlink_to(HERE / "panel.css")
    panel.parent.mkdir(parents=True, exist_ok=True)
    install_icons(home)
    terminal = panel.with_name("xfce4-terminal.xml")
    if (
        not (config / "terminal/terminalrc").exists()
        and not terminal.exists()
        and not terminal.is_symlink()
    ):
        with terminal.open("xb") as file:
            file.write((HERE / "terminal.xml").read_bytes())
    with tempfile.NamedTemporaryFile(dir=panel.parent, delete=False) as file:
        tmp = Path(file.name)
        try:
            tree.write(file, encoding="utf-8", xml_declaration=True)
            file.flush()
            tmp.replace(panel)
        finally:
            tmp.unlink(missing_ok=True)
    marker.touch()


if __name__ == "__main__":
    try:
        seed(Path.home())
    except (OSError, ValueError, ET.ParseError) as error:
        sys.exit(f"Keeping the existing panel ({type(error).__name__})")
