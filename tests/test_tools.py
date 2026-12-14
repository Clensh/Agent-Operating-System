"""Install tiny real archives under a throwaway root, without a network or root."""

import hashlib
import json
import sys
import tarfile
import tempfile
import unittest
from io import BytesIO
from pathlib import Path

OS = Path(__file__).resolve().parents[1] / "os"
sys.path.insert(0, str(OS / "runtime"))
import providers


class WorkspaceTools(unittest.TestCase):
    def setUp(self):
        cache = tempfile.TemporaryDirectory()
        self.addCleanup(cache.cleanup)
        self.cache = Path(cache.name)
        self.root = self.cache / "host"
        self.sdk = self.root / "opt/agent-os/sdk"
        self.manifest = self.cache / "providers.json"
        self.support = self.cache / "runtime/tools.json"
        for folder in ("usr/local/bin", "etc/agent-os"):
            (self.root / folder).mkdir(parents=True)
        self.support.parent.mkdir()
        for file in (self.manifest, self.support):
            pins = json.loads((OS / file.relative_to(self.cache)).read_bytes())
            for name, spec in pins.items():
                suffix, mode = ("tar.xz", "w:xz") if name == "node" else ("tgz", "w:gz")
                archive = self.cache / f"{name}.{suffix}"
                entries = [spec["entry"]]
                if name == "uv":
                    entries.append("uvx")
                if name == "node":
                    entries.extend(
                        [
                            "lib/node_modules/npm/bin/npm-cli.js",
                            "lib/node_modules/npm/bin/npx-cli.js",
                        ]
                    )
                with tarfile.open(archive, mode) as tgz:
                    for entry in entries:
                        data = entry.encode()
                        item = tarfile.TarInfo(f"vendor/{entry}")
                        item.size = len(data)
                        tgz.addfile(item, BytesIO(data))
                pins[name] = {
                    "version": "1.0.0",
                    "entry": spec["entry"],
                    "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
                }
            file.write_text(json.dumps(pins))

    def test_node_archive_never_extracts_links_into_the_installation(self):
        archive = self.cache / "node.tar.xz"
        with tarfile.open(archive, "w:xz") as tgz:
            for target in ("../lib/node_modules/npm/bin/npm-cli.js", "../../outside"):
                link = tarfile.TarInfo("node/bin/npm")
                link.type = tarfile.SYMTYPE
                link.linkname = target
                tgz.addfile(link)
        with self.assertRaisesRegex(ValueError, "unexpected archive member"):
            providers.unpack(archive, self.root, "node")
        self.assertFalse((self.root / "bin/npm").is_symlink())

    def test_bad_archive_and_unmanaged_link_never_switch_working_tools(self):
        link = self.root / "usr/local/bin/t3"
        archive = self.cache / "uv.tgz"
        original = archive.read_bytes()
        archive.write_bytes(b"damage")
        with self.assertRaisesRegex(ValueError, "pinned digest"):
            providers.provision(self.manifest, self.root, self.cache)
        self.assertFalse(link.is_symlink())
        archive.write_bytes(original)
        (self.sdk / "bin").mkdir(parents=True, exist_ok=True)
        foreign = self.sdk / "bin/uv"
        foreign.symlink_to("/usr/local/bin/custom")
        with self.assertRaisesRegex(ValueError, "outside Agent OS"):
            providers.provision(self.manifest, self.root, self.cache)
        self.assertFalse(link.is_symlink())
        self.assertEqual(foreign.readlink(), Path("/usr/local/bin/custom"))

    def test_switch_and_rollback_without_network_or_provider_profile_changes(self):
        old = self.support.read_bytes()
        (self.sdk / "bin").mkdir(parents=True)
        for name in ("node", "npm", "npx"):
            (self.sdk / "bin" / name).symlink_to("/opt/agent-os/sdk/node-26.15.0/bin/" + name)
        providers.provision(self.manifest, self.root, self.cache)
        for link in (
            "bin/gh",
            "bin/uv",
            "bin/uvx",
            "bin/git-lfs",
            "bin/node",
            "bin/npm",
            "bin/npx",
            "novnc",
        ):
            pointed = self.root / (self.sdk / link).readlink().relative_to("/")
            if link == "novnc":
                self.assertEqual((pointed / "core/rfb.js").read_text(), "core/rfb.js")
            else:
                self.assertTrue(pointed.stat().st_mode & 0o111)
        pins = json.loads(old)
        pins["uv"]["version"] = "1.0.1"
        self.support.write_text(json.dumps(pins))
        providers.provision(self.manifest, self.root, self.cache)
        self.assertEqual(
            (self.sdk / "bin/uvx").readlink(), Path("/opt/agent-os/tools/uv-1.0.1/uvx")
        )
        self.support.write_bytes(old)
        providers.provision(self.manifest, self.root, None)
        self.assertEqual((self.sdk / "bin/uv").readlink(), Path("/opt/agent-os/tools/uv-1.0.0/uv"))
        self.assertEqual(
            (self.root / "etc/agent-os/providers.json").read_bytes(), self.manifest.read_bytes()
        )
