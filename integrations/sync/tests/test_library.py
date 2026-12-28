"""Local-only library, using the installed adapter's actual CLI in isolated homes."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest

HERE = Path(__file__).resolve().parent


class Library(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.base = self.home / ".local/share/agent-sync"
        self.write(".codex/config.toml", '# Keep this\nmodel="mine"\n')
        self.write(".cursor/mcp.json", '{"other":42}')
        self.write(".config/opencode/opencode.json", '{"mcp":{"servers":{}}}')
        self.write(".copilot/skills/demo/SKILL.md", "hello")
        self.write(".claude/skills/.system/private/SKILL.md", "private")
        self.write(".agents/skills/shared/SKILL.md", "shared")
        self.write("project/.claude/skills/project/SKILL.md", "project")

    def write(self, path, body):
        path = self.home / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body)
        return path

    def cli(self, *args, ok=True):
        p = subprocess.run([sys.executable, "-B", str(HERE / "drive.py"), *args],
                           env=dict(os.environ, HOME=str(self.home), AGENT_SYNC_TEST_OS="linux"),
                           text=True, capture_output=True, timeout=15)
        self.assertEqual(p.returncode == 0, ok, p.stderr + p.stdout)
        return p.stdout + p.stderr

    def json(self, path):
        return json.loads((self.home / path).read_text())

    def exclude(self, kind, key):
        self.write(self.base / "excluded" / kind / hashlib.sha256(os.fsencode(key)).hexdigest(), "")

    def test_links_edits_conflicts_and_removal(self):
        dest = self.home / ".codex/skills/demo"
        source = self.home / ".copilot/skills/demo/SKILL.md"
        self.cli("library", "on")
        self.assertEqual(dest.resolve(), source.parent)
        self.assertFalse((dest.parent / "private").exists())
        self.assertFalse((dest.parent / "project").exists())
        self.assertFalse((self.home / ".grok").exists())
        self.assertIn("0 changes", self.cli("library"))
        self.write(source, "changed")
        self.assertEqual((dest / "SKILL.md").read_text(), "changed")
        dest.unlink()
        self.exclude("skills", str(dest))
        self.cli("library")
        self.assertFalse(dest.is_symlink())
        self.write(".codex/skills/different/SKILL.md", "one")
        self.write(".claude/skills/different/SKILL.md", "two")
        source.unlink()
        self.assertIn("different sources", self.cli("library"))
        self.assertFalse((self.home / ".cursor/skills/demo").is_symlink())
        self.assertFalse((self.home / ".cursor/skills/different").exists())

    def test_native_tables_edit_cleanup_and_private_settings(self):
        config = self.write(".codex/config.toml", '''# Keep
[mcp_servers.demo]
command="/bin/sh"
args=["serve"]
[mcp_servers.secret]
command="/bin/sh"
env={KEY="do-not-copy"}
[mcp_servers.private]
command="/bin/sh"
args=["--key", "do-not-copy"]
[mcp_servers.off]
command="/bin/sh"
enabled=false
[mcp_servers.remote]
url="https://example.invalid/do-not-copy"
''')
        self.cli("library", "on")
        oc = ".config/opencode/opencode.json"
        self.assertEqual(self.json(oc)["mcp"]["servers"], {"demo": {"command": ["/bin/sh","serve"], "type":"local"}})
        self.assertNotIn("do-not-copy", (self.base / "state.json").read_text())
        self.assertEqual(self.json(self.base / "state.json")["library"]["sources"], {"demo": ["codex"]})
        self.assertIn("0 changes", self.cli("library"))
        self.write(config, config.read_text().replace("serve\"", "mcp\""))
        self.cli("library")
        self.assertEqual(self.json(".cursor/mcp.json")["mcpServers"]["demo"]["args"], ["mcp"])
        self.assertEqual(self.json(self.base / "state.json")["library"]["sources"], {"demo": ["codex"]})
        self.write(config, "# original removed")
        self.cli("library")
        self.assertEqual(self.json(".cursor/mcp.json"), {"other": 42, "mcpServers": {}})
        self.assertEqual(self.json(oc)["mcp"]["servers"], {})

    def test_conflict_and_broken_config_are_preserved(self):
        self.write(".cursor/mcp.json", '{"mcpServers":{"demo":{"command":"/bin/sh"}}}')
        self.cli("library", "on")
        path = self.home / ".codex/config.toml"
        self.assertTrue(path.read_text().startswith("# Keep this"))
        self.assertEqual(tomllib.loads(path.read_text())["mcp_servers"]["demo"]["command"], "/bin/sh")
        self.write(path, path.read_text().replace("/bin/sh", "/bin/echo"))
        self.assertIn("differs", self.cli("library"))
        self.assertIn("/bin/echo", path.read_text())
        self.write(path, "broken[")
        self.assertIn("Cannot read codex", self.cli("library"))
        self.assertEqual(path.read_text(), "broken[")

    def test_manifest_restrictions_exclusions_and_future_clients(self):
        self.write(self.base / "hub/mcp.json", json.dumps({
            "legacy": {"any":{"command":"/bin/sh"}},
            "restricted": {"agents":["codex"],"any":{"command":"/bin/sh"}},
        }))
        self.write(".codex/config.toml", '[mcp_servers.restricted]\ncommand="/bin/sh"\n')
        self.exclude("skills", "*/shared")
        self.exclude("mcp", "copilot/legacy")
        self.cli("library", "on")
        self.assertFalse((self.home / ".cursor/skills/shared").exists())
        self.assertNotIn("mcpServers", self.json(".cursor/mcp.json"))
        self.assertFalse((self.home / ".copilot/mcp-config.json").exists())
        self.assertIn("legacy", self.json(".pi/agent/mcp.json")["mcpServers"])
        self.assertNotIn("restricted", self.json(".pi/agent/mcp.json")["mcpServers"])
        self.exclude("mcp", "*/legacy")
        (self.home / ".pi/agent/mcp.json").unlink()
        self.cli("library")
        self.assertFalse((self.home / ".pi/agent/mcp.json").exists())

    def test_local_mcp_exclusion_for_new_clients_and_bad_toml(self):
        self.write(".cursor/mcp.json", '{"mcpServers":{"extra":{"command":"/bin/sh"}}}')
        self.exclude("mcp", "*/extra")
        self.cli("library", "on")
        self.assertNotIn("extra", (self.home / ".codex/config.toml").read_text())
        self.assertFalse((self.home / ".pi/agent/mcp.json").is_file())
        path = self.write(".codex/config.toml", "mcp_servers = {}\n")
        self.write(".cursor/mcp.json", '{"mcpServers":{"new":{"command":"/bin/sh"}}}')
        self.assertIn("Could not update codex", self.cli("library"))
        self.assertEqual(path.read_text(), "mcp_servers = {}\n")
        self.assertIn("new", self.json(".pi/agent/mcp.json")["mcpServers"])

    def test_managed_copy_changes_do_not_erase_other_registrations(self):
        self.write(".cursor/mcp.json", '{"mcpServers":{"shared":{"command":"/bin/sh"}}}')
        self.cli("library", "on")
        edited = self.write(".codex/config.toml", '[mcp_servers.shared]\ncommand="/bin/echo"')
        self.assertIn("differs", self.cli("library"))
        self.assertIn("/bin/echo", edited.read_text())
        self.assertEqual(self.json(".pi/agent/mcp.json")["mcpServers"]["shared"]["command"], "/bin/sh")

    def test_local_status_pause_and_lock(self):
        self.cli("library", "on")
        state = json.loads(self.cli("status", "--json"))
        self.assertTrue(state["library"]["enabled"])
        self.assertFalse(state["enrolled"])
        self.assertEqual(state["library"]["clients"], 5)
        with (self.base / "run.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertIn("another sync", self.cli("library", "off", ok=False))
        self.cli("library", "off")
        self.assertTrue((self.home / ".codex/skills/demo").is_symlink())
        self.assertFalse(json.loads(self.cli("status", "--json"))["library"]["enabled"])
        self.cli("library", ok=False)
