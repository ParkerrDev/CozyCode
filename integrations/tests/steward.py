"""Exercise the shipped command and migration in a disposable, offline home."""
from pathlib import Path
import json
import os
import shutil
import subprocess
import sys
import tempfile

src = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory() as folder:
    home = Path(folder)
    tools = home / '.local/share/omarchycode/integrations'
    env = dict(HOME=folder, PATH='/usr/bin:/bin', XDG_RUNTIME_DIR=folder)
    old = home / 'Dev/GitHub/steward'
    binary = home / '.local/bin/steward'
    unit = home / '.config/systemd/user/steward.service'
    plugin = home / '.config/omarchy/plugins/steward'
    widget = home / '.config/homescreen/widgets/steward'
    skills = home / '.codex/skills'
    skills.mkdir(parents=True)
    for f in (binary, plugin, widget, unit):
        f.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([src / 'stage-steward', sys.argv[1], tools], check=True)
    for part in ('enable', 'run'):
        shutil.copy2(src / part, tools)
    (tools / '.omarchycode-integrations').touch()
    shutil.copytree(src.parent / 'skills/organize-threads', tools.parent / 'skills/organize-threads')
    binary.write_text('another command')
    def enable():
        subprocess.run([tools / 'enable'], env=env, check=True, timeout=10)

    enable()
    assert binary.read_text() == 'another command'
    assert not unit.exists()
    assert (skills / 'organize-threads/SKILL.md').is_file()
    assert not (skills / 'prune').exists()
    shutil.copy2(tools / 'steward/systemd/steward.service', unit)
    for link, part in ((plugin, 'omarchy'), (widget, 'widget')):
        shutil.copytree(tools / 'steward' / part, old / part)
        link.symlink_to(old / part)
    enable()
    assert binary.read_text() == 'another command'
    shutil.copy2(tools / 'bin/steward', binary)
    enable()
    assert binary.samefile(tools / 'bin/steward')
    assert plugin.samefile(tools / 'steward/omarchy')
    assert widget.samefile(tools / 'steward/widget')
    assert (skills / 'prune/SKILL.md').is_file()
    old.rename(home / 'offline')
    enable()
    backups = list((tools.parent / 'backups').glob('*/steward'))
    assert len(backups) == 1 and backups[0].read_bytes() == binary.read_bytes()
    def run(*args, data=''):
        return subprocess.check_output([tools / 'run', 'steward', *args], env=env,
                                       input=data, timeout=12, text=True)
    assert 'steward' in run('version')
    assert json.loads(run('status', '--json'))['running'] is False
    assert json.loads(run('prune', 'list', '--limit', '5', '--json'))['total'] == 0
    reply = run('mcp', data='{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n')
    names = {tool['name'] for tool in json.loads(reply)['result']['tools']}
    assert {'prune_proposals', 'screen_time', 'memory', 'agent_usage'} <= names
    assert not {'prune_approve', 'prune_apply', 'prune_undo'} & names
    run('setup')
    assert binary.samefile(tools / 'bin/steward')
    assert plugin.samefile(tools / 'steward/omarchy')
    assert (unit.parent / 'steward-prune.timer').is_file()
    print(f'PASS Steward reports, {len(names)} MCP tools, local setup and migration without the source checkout')
