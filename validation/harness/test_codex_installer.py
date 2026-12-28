"""Cross-platform Codex installer regression; fake Codex client, no model or user settings."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import unittest

from common import REPO, codaris_binary
from mcp_client import McpProcess


@unittest.skipUnless(os.name == "nt", "Windows PowerShell Codex installer")
class WindowsCodexInstallerTests(unittest.TestCase):
    def test_locked_runtime_upgrade_repeat_and_corrupt_cache_preserve_configuration(self):
        binary = codaris_binary("current").resolve()
        self.assertTrue(binary.is_file(), "Build the release binary before offline validation")
        with tempfile.TemporaryDirectory(prefix="codaris-install-") as folder:
            root = Path(folder)
            source = root / "Source plugin with spaces"
            shutil.copytree(REPO / "plugin", source, ignore=shutil.ignore_patterns("bin"))
            (source / "bin").mkdir()
            shutil.copy2(binary, source / "bin/codaris.exe")
            appdata = root / "Local App Data"
            installed = appdata / "Codaris/codex-plugin-marketplace/plugin"
            (installed / "bin").mkdir(parents=True)
            legacy = installed / "bin/codaris.exe"
            shutil.copy2(binary, legacy)
            config = installed / ".mcp.codex.json"
            config.write_text('{"prior":"preserve if runtime validation fails"}', encoding="utf-8")
            fake = root / "fake-codex.ps1"
            fake.write_text("Write-Output '{}'\nexit 0\n", encoding="utf-8")
            env = dict(os.environ, LOCALAPPDATA=str(appdata), CODEX_HOME=str(root / "Codex home"))
            argv = ["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                    "-File", str(source / "scripts/install-codex.ps1"), "-Binary", str(binary), "-Codex", str(fake)]

            def install():
                return subprocess.run(argv, env=env, cwd=root, capture_output=True,
                                      text=True, encoding="utf-8", errors="replace", timeout=30)

            old = McpProcess(legacy, root, env)
            current = None
            try:
                upgraded = install()
                self.assertEqual(upgraded.returncode, 0, upgraded.stderr)
                bound = Path(json.loads(config.read_text(encoding="utf-8"))["mcpServers"]["codaris"]["command"])
                catalog = appdata / "Codaris/codex-plugin-marketplace/.agents/plugins/marketplace.json"
                self.assertEqual(json.loads(catalog.read_text(encoding="utf-8"))["name"], "codaris-local")
                digest = hashlib.sha256(binary.read_bytes()).hexdigest()
                self.assertEqual(bound.parent.name, digest)
                self.assertEqual(hashlib.sha256(bound.read_bytes()).hexdigest(), digest)
                self.assertNotEqual(bound, legacy)
                self.assertEqual(old.request("ping")[0]["result"], {})
                current = McpProcess(bound, root, env)
                repeated = install()
                self.assertEqual(repeated.returncode, 0, repeated.stderr)
                self.assertEqual(current.request("ping")[0]["result"], {})
            finally:
                if current:
                    current.close()
                old.close()
            previous = config.read_bytes()
            bound.write_bytes(b"tampered runtime")
            refused = install()
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn("runtime hash mismatch", refused.stderr)
            self.assertEqual(config.read_bytes(), previous)


@unittest.skipIf(os.name == "nt", "POSIX Codex installer")
class UnixCodexInstallerTests(unittest.TestCase):
    def test_unix_install_repeat_and_tampered_runtime_rejection(self):
        binary = codaris_binary("current").resolve()
        self.assertTrue(binary.is_file(), "Build the release binary before offline validation")
        with tempfile.TemporaryDirectory(prefix="codaris-install-unix-") as folder:
            root = Path(folder)
            source = root / "Source plugin with spaces"
            shutil.copytree(REPO / "plugin", source, ignore=shutil.ignore_patterns("bin"))
            installer = source / "scripts" / "install-codex.sh"
            installer.chmod(installer.stat().st_mode | stat.S_IXUSR)
            state_dir = root / "Local State"
            fake = root / "fake-codex"
            fake.write_text("#!/bin/sh\necho '{}'\nexit 0\n", encoding="utf-8")
            fake.chmod(0o755)
            env = dict(os.environ, CODARIS_STATE_DIR=str(state_dir), CODEX_HOME=str(root / "Codex home"))
            argv = ["/bin/sh", str(installer), "--binary", str(binary), "--codex", str(fake)]

            def install():
                return subprocess.run(argv, env=env, cwd=root, capture_output=True,
                                      text=True, encoding="utf-8", errors="replace", timeout=30)

            res = install()
            self.assertEqual(res.returncode, 0, res.stderr)
            config = state_dir / "codex-plugin-marketplace" / "plugin" / ".mcp.codex.json"
            bound = Path(json.loads(config.read_text(encoding="utf-8"))["mcpServers"]["codaris"]["command"])
            digest = hashlib.sha256(binary.read_bytes()).hexdigest()
            self.assertEqual(bound.parent.name, digest)
            self.assertEqual(hashlib.sha256(bound.read_bytes()).hexdigest(), digest)

            proc = McpProcess(bound, root, env)
            try:
                self.assertEqual(proc.request("ping")[0]["result"], {})
                repeated = install()
                self.assertEqual(repeated.returncode, 0, repeated.stderr)
            finally:
                proc.close()

            previous = config.read_bytes()
            bound.write_bytes(b"tampered runtime")
            refused = install()
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn("SHA-256 mismatch", refused.stderr)
            self.assertEqual(config.read_bytes(), previous)


if __name__ == "__main__":
    unittest.main()
