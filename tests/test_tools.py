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
import sdk_bundle


class WorkspaceTools(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Share only immutable bytes. Every test gets fresh files and still
        # exercises the real installer, integrity checks and rollback paths.
        with tempfile.TemporaryDirectory() as work:
            seeds = Path(work)
            cls.make_fixtures(seeds)
            cls.fixtures = tuple(
                (path.relative_to(seeds), path.read_bytes())
                for path in seeds.rglob("*")
                if path.is_file()
            )

    @staticmethod
    def make_fixtures(seeds):
        trees = {}
        (seeds / "runtime").mkdir()
        for file in (seeds / "providers.json", seeds / "runtime/tools.json"):
            pins = json.loads((OS / file.relative_to(seeds)).read_bytes())
            for name, spec in pins.items():
                suffix, mode = ("tar.xz", "w:xz") if name in sdk_bundle.XZ else ("tgz", "w:gz")
                archive = seeds / f"{name}.{suffix}"
                entries = [spec["entry"], *sdk_bundle.COMPANIONS.get(name, {}).values()]
                if name == "node24":
                    entries.extend(sdk_bundle.COMPANIONS["node"].values())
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
                with tempfile.TemporaryDirectory() as work:
                    trees[name] = {
                        "version": "1.0.0",
                        "tree_sha256": sdk_bundle.extract(name, pins[name], Path(work), seeds),
                        "staging_bytes": 4096 * (len(trees) + 1),
                    }
            file.write_text(json.dumps(pins))
        (seeds / "runtime/trees.json").write_text(json.dumps(trees))

    def setUp(self):
        cache = tempfile.TemporaryDirectory()
        self.addCleanup(cache.cleanup)
        self.cache = Path(cache.name)
        self.root = self.cache / "host"
        self.sdk = self.root / "opt/agent-os/sdk"
        self.manifest = self.cache / "providers.json"
        self.support = self.cache / "runtime/tools.json"
        self.trees = self.support.with_name("trees.json")
        for folder in ("usr/local/bin", "etc/agent-os"):
            (self.root / folder).mkdir(parents=True)
        self.support.parent.mkdir()
        for path, data in self.fixtures:
            (self.cache / path).write_bytes(data)

    def test_isolated_node_keeps_matching_npm_and_detects_a_redirect(self):
        providers.provision(self.manifest, self.root, self.cache)
        home = self.root / "opt/agent-os/tools/node24-1.0.0"
        self.assertEqual(
            (self.sdk / "bin/node24").readlink(), Path("/opt/agent-os/tools/node24-1.0.0/bin/node")
        )
        for name in ("npm", "npx"):
            alias = home / "bin" / name
            expected = home / "lib/node_modules/npm/bin" / f"{name}-cli.js"
            self.assertEqual(alias.resolve(strict=True), expected.resolve())
            self.assertEqual(
                (self.sdk / "bin" / name).readlink(),
                Path("/opt/agent-os/tools/node-1.0.0/lib/node_modules/npm/bin") / f"{name}-cli.js",
            )
        self.assertFalse((home / "bin/corepack").is_symlink())
        alias = home / "bin/npm"
        alias.unlink()
        alias.symlink_to("../lib/node_modules/npm/bin/npx-cli.js")
        with self.assertRaises(ValueError):
            providers.prepare(self.manifest, self.root, None, offline=True)

    def test_alternate_node_rejects_an_undocumented_package_manager_link(self):
        archive = self.cache / "node24.tar.xz"
        with tarfile.open(archive, "w:xz") as tgz:
            link = tarfile.TarInfo("node/bin/corepack")
            link.type = tarfile.SYMTYPE
            link.linkname = "../lib/node_modules/other/plugin.js"
            tgz.addfile(link)
        with self.assertRaisesRegex(ValueError, "unexpected archive member"):
            sdk_bundle.unpack(archive, self.root, "node24")

    def test_node_archive_never_extracts_links_into_the_installation(self):
        archive = self.cache / "node.tar.xz"
        with tarfile.open(archive, "w:xz") as tgz:
            for target in ("../lib/node_modules/npm/bin/npm-cli.js", "../../outside"):
                link = tarfile.TarInfo("node/bin/npm")
                link.type = tarfile.SYMTYPE
                link.linkname = target
                tgz.addfile(link)
        with self.assertRaisesRegex(ValueError, "unexpected archive member"):
            sdk_bundle.unpack(archive, self.root, "node")
        self.assertFalse((self.root / "bin/npm").is_symlink())

    def test_corrupt_or_missing_prepared_files_block_an_offline_switch(self):
        programs = providers.prepare(self.manifest, self.root, self.cache)
        self.assertEqual(list(programs), list(providers.tools_for(self.manifest)))
        entry = programs["t3"]
        previous = entry.read_bytes()
        entry.write_bytes(b"xx" * len(previous))
        with self.assertRaisesRegex(ValueError, "installed files differ"):
            providers.provision(self.manifest, self.root, None, offline=True)
        self.assertFalse((self.root / "usr/local/bin/t3").is_symlink())
        entry.write_bytes(previous)
        companion = programs["uv"].with_name("uvx")
        companion.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "installed files differ"):
            providers.provision(self.manifest, self.root, None, offline=True)
        companion.chmod(0o755)
        entry.parent.rename(entry.parent.with_name("disappeared"))
        with self.assertRaisesRegex(ValueError, "missing from prepared"):
            providers.provision(self.manifest, self.root, None, offline=True)
        self.assertFalse((self.sdk / "bin/uv").is_symlink())

    def test_swift_internal_aliases_never_allow_external_writes_or_reads(self):
        archive = self.cache / "aliases.tgz"
        for target in ("../../outside", "/bin/sh", "swift-driver"):
            with self.subTest(target=target), tempfile.TemporaryDirectory() as work:
                root = Path(work)
                with tarfile.open(archive, "w:gz") as tgz:
                    link = tarfile.TarInfo("tool/bin/swift")
                    link.type, link.linkname = tarfile.SYMTYPE, target
                    tgz.addfile(link)
                    tgz.addfile(tarfile.TarInfo("tool/bin/swift-driver"))
                if target != "swift-driver":
                    with self.assertRaisesRegex(ValueError, "unsafe tool alias"):
                        sdk_bundle.unpack(archive, root, "swift")
                    self.assertFalse((root / "bin/swift").is_symlink())
                    continue
                sdk_bundle.unpack(archive, root, "swift")
                self.assertEqual((root / "bin/swift").readlink(), Path("swift-driver"))
                sdk_bundle.tree_digest("swift", root)
                with self.assertRaises(ValueError):
                    sdk_bundle.tree_digest("zig", root)
                (root / "bin/swift").unlink()
                (root / "bin/swift").symlink_to(self.manifest)
                with self.assertRaises(ValueError):
                    sdk_bundle.tree_digest("swift", root)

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
            "bin/swiftc",
            "bin/swift-format",
            "bin/sourcekit-lsp",
            "bin/zig",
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
        with self.assertRaisesRegex(ValueError, "inconsistent tool integrity metadata"):
            providers.provision(self.manifest, self.root, self.cache)
        old_trees = self.trees.read_bytes()
        trees = json.loads(old_trees)
        trees["uv"]["version"] = "1.0.1"
        self.trees.write_text(json.dumps(trees))
        providers.provision(self.manifest, self.root, self.cache)
        self.assertEqual(
            (self.sdk / "bin/uvx").readlink(), Path("/opt/agent-os/tools/uv-1.0.1/uvx")
        )
        self.support.write_bytes(old)
        self.trees.write_bytes(old_trees)
        providers.provision(self.manifest, self.root, None)
        self.assertEqual((self.sdk / "bin/uv").readlink(), Path("/opt/agent-os/tools/uv-1.0.0/uv"))
        self.assertEqual(
            (self.root / "etc/agent-os/providers.json").read_bytes(), self.manifest.read_bytes()
        )

    def verified(self):
        import toolguard

        return toolguard.verified(OS / "runtime/providers.py", self.manifest, self.root)

    def test_approval_is_required_after_offline_verification(self):
        providers.prepare(self.manifest, self.root, self.cache)
        entry = self.sdk / "bin/uv"
        with self.verified():
            self.assertFalse(entry.is_symlink())
        self.assertFalse(entry.is_symlink())
        self.assertFalse((self.root / "etc/agent-os/providers.json").exists())
        with self.verified() as install:
            self.assertFalse(entry.is_symlink())
            install()
            self.assertTrue(entry.is_symlink())
            with self.assertRaises(RuntimeError):
                install()
        self.assertEqual(entry.readlink(), Path("/opt/agent-os/tools/uv-1.0.0/uv"))

    def test_changed_tool_aborts_before_linking_even_with_the_original_size_and_mtime(self):
        import os

        providers.prepare(self.manifest, self.root, self.cache)
        tool = self.root / "opt/agent-os/tools/uv-1.0.0/uv"
        old = tool.stat()
        with self.verified() as install:
            different = tool.with_suffix(".tmp")
            different.write_bytes(b"x" * old.st_size)
            different.chmod(old.st_mode)
            os.utime(different, ns=(old.st_atime_ns, old.st_mtime_ns))
            different.replace(tool)
            with self.assertRaisesRegex(RuntimeError, "activation"):
                install()
        self.assertFalse((self.sdk / "bin/uv").is_symlink())
        with self.assertRaisesRegex(RuntimeError, "verification"):
            with self.verified():
                self.fail("corruption must fail before closing the gate")

    def test_a_new_file_in_a_verified_directory_cancels_the_switch(self):
        providers.prepare(self.manifest, self.root, self.cache)
        with self.verified() as install:
            (self.root / "opt/agent-os/tools/uv-1.0.0/unexpected").touch()
            with self.assertRaisesRegex(RuntimeError, "activation"):
                install()
        self.assertFalse((self.sdk / "bin/uv").is_symlink())

    def test_manifest_and_permissions_must_still_match_at_approval(self):
        providers.prepare(self.manifest, self.root, self.cache)
        entry = self.root / "opt/agent-os/tools/uv-1.0.0/uv"
        original = self.trees.read_bytes()
        for event in ("manifest", "permissions", "missing"):
            with self.subTest(event=event):
                with self.verified() as install:
                    if event == "manifest":
                        trees = json.loads(original)
                        trees["uv"]["tree_sha256"] = "0" * 64
                        self.trees.write_text(json.dumps(trees))
                    elif event == "permissions":
                        mode = entry.stat().st_mode
                        entry.chmod(mode | 0o002)
                    else:
                        entry.unlink()
                    with self.assertRaisesRegex(RuntimeError, "activation"):
                        install()
                self.assertFalse((self.sdk / "bin/uv").is_symlink())
                self.assertFalse((self.root / "etc/agent-os/providers.json").exists())
                if event == "manifest":
                    self.trees.write_bytes(original)
                elif event == "permissions":
                    entry.chmod(mode)
