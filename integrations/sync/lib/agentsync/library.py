"""Share user installations on this computer without publishing them to the hub."""

from __future__ import annotations

import hashlib
import json
import os
import re
import time
from pathlib import Path

from . import install, mcp
from .core import (HOME, MACHINE_FILE, Machine, Report, SyncError, excluded,
                   expand, load_machine, manifest, read_json, secrets, this_os)

# ActionShell reads the Claude and OpenCode skill roots and OpenCode's MCP table.
EXTRA = {"copilot": "~/.copilot/skills", "gemini": "~/.gemini/skills"}
PLAIN = re.compile(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}")
PRIVATE = {"keep", "elevate", "cozycode", "boocode", "node_repl", "cozycode-sudo",
           "cozycode-passwords", "boocode-sudo", "boocode-passwords"}


def folders():
    roots = install.present_skill_dirs()
    for client, folder in EXTRA.items():
        path = expand(folder)
        if path.parent.is_dir():
            roots[client] = path
    return roots


def skills(machine, previous, report):
    roots = folders()
    entries = manifest("skills")
    sources = {}
    for name, entry in entries.items():
        if isinstance(entry, dict):
            source = install.skill_source(name, entry, machine)
            if source and (source / "SKILL.md").is_file():
                sources[name] = source
    # Existing links we made are never independent sources. Otherwise a removed
    # extension would come back from the last client that still has its link.
    for root in [HOME / ".agents/skills", *roots.values()]:
        if not root.is_dir():
            continue
        for path in sorted(root.iterdir()):
            copied = path.is_symlink() and os.readlink(path) == previous.get(str(path))
            if (path.name in entries or not PLAIN.fullmatch(path.name)
                    or copied or not (path / "SKILL.md").is_file()):
                continue
            try:
                real = path.resolve(strict=True)
            except (OSError, RuntimeError):
                continue
            if any(x in real.parts for x in (".system", "plugins", ".trash")):
                continue
            if path.name in sources and sources[path.name] != real:
                sources[path.name] = None
            else:
                sources[path.name] = real
    made = {}
    for name, source in sources.items():
        if not source:
            report.problem(f"Skill {name} has different sources. Choose one in Settings.")
            for root in roots.values():
                dest = root / name
                if dest.is_symlink() and os.readlink(dest) == previous.get(str(dest)):
                    made[str(dest)] = previous[str(dest)]
            continue
        for root in roots.values():
            dest = root / name
            if excluded("skills", str(dest)) or excluded("skills", f"*/{name}"):
                continue
            if dest.is_symlink() and os.readlink(dest) == previous.get(str(dest)):
                if previous[str(dest)] == str(source):
                    made[str(dest)] = str(source)
                    continue
                dest.unlink()
            if dest.is_symlink() or dest.exists():
                if dest.resolve() != source.resolve():
                    report.problem(f"Kept a different skill at {dest}")
                continue
            root.mkdir(parents=True, exist_ok=True)
            dest.symlink_to(source)
            made[str(dest)] = str(source)
            report.did(f"linked {dest}")
    for path, source in previous.items():
        dest = Path(path)
        if (dest.parent in roots.values() and path not in made and dest.is_symlink()
                and os.readlink(dest) == source and dest.name not in sources):
            dest.unlink()
            report.did(f"unlinked {dest}")
    return made, len(roots)


def table(agent):
    """Read only the user table. A broken config is never an empty one."""
    if agent in ("codex", "grok"):
        try:
            import tomllib
        except ImportError as error:
            raise SyncError("Python 3.11 is needed to read TOML") from error
        path = HOME / f".{agent}/config.toml"
        return tomllib.loads(path.read_text()).get("mcp_servers", {}) if path.exists() else {}
    if agent == "opencode":
        data = read_json(HOME / ".config/opencode/opencode.json", {}).get("mcp", {})
        return {**{k: v for k, v in data.items() if k != "servers"}, **data.get("servers", {})}
    if agent == "claude":
        return read_json(HOME / ".claude.json", {}).get("mcpServers", {})
    if agent == "cursor":
        return read_json(HOME / ".cursor/mcp.json", {}).get("mcpServers", {})
    _, filename, key = mcp.JSON_CLIENTS[agent]
    return read_json(HOME / filename, {}).get(key, {})


def portable(value):
    """Only simple local launchers. Never infer grants from headers, secrets,
    project settings, disabled entries or client-specific environment fields."""
    if not isinstance(value, dict) or value.keys() - {"command", "args", "type", "env", "tools"}:
        return None
    if value.get("type", "stdio") not in ("local", "stdio") or value.get("env"):
        return None
    if value.get("tools", ["*"]) != ["*"]:
        return None
    cmd, args = value.get("command"), value.get("args", [])
    if isinstance(cmd, list) and cmd and not args:
        cmd, args = cmd[0], cmd[1:]
    if not isinstance(cmd, str) or not isinstance(args, list) or len(args) > 12:
        return None
    if not all(isinstance(arg, str) for arg in args):
        return None
    if Path(cmd).name == "mcp-lazy" and len(args) >= 4 and args[0] == "--name" and args[2] == "--":
        cmd, args = args[3], args[4:]
    if not cmd or not (os.path.isabs(cmd) or PLAIN.fullmatch(cmd)):
        return None
    if not all(a in ("mcp", "serve", "stdio", "--stdio", "--mcp", "-B")
               or (os.path.isabs(a) and a.endswith((".js", ".mjs", ".py", ".ts", ".sh")))
               for a in args):
        return None
    return {"command": cmd, "args": args}


def stamp(entry):
    return hashlib.sha256(json.dumps(entry, sort_keys=True, default=str).encode()).hexdigest()


def catalog(tables, prior, reserved, report):
    """Re-read originals every time. Keep only fingerprints of our copies."""
    entries, conflicts, sources = {}, set(), {}
    for agent, current in tables.items():
        for name, value in current.items():
            if (name in reserved or name in PRIVATE or not PLAIN.fullmatch(name)
                    or prior.get(agent, {}).get(name) == stamp(value)):
                continue
            spec = portable(value)
            if name in entries and entries[name] != spec:
                report.problem(f"MCP {name} differs between agents. Kept their settings.")
                conflicts.add(name)
            entries[name] = spec
            if spec:
                sources.setdefault(name, []).append(agent)
    return entries, conflicts, {name: sorted(agents) for name, agents in sources.items()
                                if name not in conflicts}


def plan(agent, current, previous, machine, servers, originals, keys, report):
    want, drop = {}, set()
    for name in sorted(servers.keys() | originals.keys() | previous.keys()):
        if excluded("mcp", f"{agent}/{name}") or excluded("mcp", f"*/{name}"):
            continue
        ours = name in current and previous.get(name) == stamp(current[name])
        if name in current and not ours:
            continue
        if name in servers:
            entry = servers[name]
            if not isinstance(entry, dict):
                continue
            # The hub handles its normal targets. Extend only implicit defaults.
            if "agents" in entry or agent in mcp.LEGACY_AGENTS or name in PRIVATE:
                if ours and isinstance(entry.get("agents"), list) and agent not in entry["agents"]:
                    drop.add(name)
                continue
            entry = dict(entry, agents="all")
        elif name in originals:
            if not originals[name]:
                if ours:
                    drop.add(name)
                continue
            entry = {"agents": "all", "any": originals[name]}
        else:
            if ours:
                drop.add(name)
            continue
        try:
            spec = mcp.resolve(name, entry, machine, agent, keys)
        except SyncError:
            if ours:
                report.problem(f"{agent}: cannot refresh {name} here")
            continue
        if spec is not None:
            want[name] = spec
        elif ours:
            drop.add(name)
    return want, drop


def servers(machine, prior, report):
    tables = {}
    agents = mcp.present_agents()
    for agent in agents:
        try:
            current = table(agent)
            if not isinstance(current, dict):
                raise ValueError
            tables[agent] = current
        except (SyncError, OSError, ValueError, TypeError, AttributeError):
            report.problem(f"Cannot read {agent} MCP settings. Left them alone.")
    hub = manifest("mcp")
    originals, conflicts, sources = catalog(tables, prior, hub, report)
    keys = secrets()
    saved = dict(prior)
    for agent, current in tables.items():
        previous = prior.get(agent, {})
        want, drop = plan(agent, current, previous, machine, hub, originals, keys, report)
        for name in conflicts:
            want.pop(name, None)
            drop.discard(name)
        if len(tables) != len(agents):
            drop.clear()  # A missing original may be in an unreadable client.
        try:
            if want or drop:
                if table(agent) != current:
                    report.problem(f"{agent} MCP settings changed. Refresh to try again.")
                    continue
                mcp.write_agent(agent, want, drop, report)
            after = table(agent)
            if not want.keys() <= after.keys() or drop & after.keys():
                report.problem(f"{agent} did not apply every MCP change.")
            saved[agent] = {name: stamp(after[name]) for name in want if name in after}
            for name, digest in previous.items():
                if name in after and stamp(after[name]) == digest:
                    saved[agent][name] = digest
        except (SyncError, OSError, ValueError, TypeError, AttributeError):
            report.problem(f"Could not update {agent} MCP settings.")
    return saved, len(tables), sources


def refresh(state, report, machine=None):
    if machine is None:
        machine = load_machine() if MACHINE_FILE.exists() else Machine("local", this_os(), {})
        for name, entry in manifest("projects").items():
            if not isinstance(entry, dict) or "path" not in entry:
                continue
            path = expand(entry.get("place", {}).get(machine.name, entry["path"]))
            if path.is_dir() and (entry.get("owner") == machine.name or (path / install.PROJECT_MARK).exists()):
                machine.projects[name] = str(path)
    old = state.get("library", {})
    first = len(report.problems)
    copies, clients, sources = servers(machine, old.get("servers", {}), report)
    links, roots = skills(machine, old.get("links", {}), report)
    state["library"] = {"enabled": True, "links": links, "servers": copies, "sources": sources,
                        "roots": roots, "clients": clients, "at": time.strftime("%Y-%m-%d %H:%M:%S"),
                        "problems": report.problems[first:]}


def status(state):
    lib = state.get("library", {})
    return {k: lib.get(k) for k in ("enabled", "roots", "clients", "at", "problems") if k in lib}
