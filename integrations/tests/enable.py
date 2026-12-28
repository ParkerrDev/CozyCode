"""The installed bundle put to work in a home folder of its own: commands,
skills, the browser extension and an enrolled machine's timer."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

bundle = Path(sys.argv[1]).resolve()

with tempfile.TemporaryDirectory() as folder:
    home = Path(folder)
    bin_dir = home / '.local/bin'
    runtime = home / 'runtime'
    stubs = home / 'stubs'
    for path in (bin_dir, runtime, stubs, home / '.claude/skills/keep', home / '.codex/skills',
                 home / '.config/opencode/skills', home / '.copilot/skills', home / '.config/agent-sync', home / '.config/systemd/user'):
        path.mkdir(parents=True)
    (stubs / 'systemctl').write_text('#!/bin/sh\necho "$@" >> "$HOME/systemctl"\n')
    (stubs / 'systemctl').chmod(0o700)
    (bin_dir / 'keep').write_text('an older keep')
    (bin_dir / 'elevate').write_text('an older elevate')
    (bin_dir / 'omarchycode').write_text('the app')
    (bin_dir / 'omarchycode').chmod(0o700)
    (bin_dir / 'boocode').symlink_to('omarchycode')
    (bin_dir / 'cozycode').symlink_to('omarchycode')
    settings = home / '.claude/settings.json'
    hooks = [dict(type='command', command=f'"{bin_dir / name}" hook pre-tool-use')
             for name in ('elevate', 'keep')]
    hooks.append(dict(type='command', command='custom'))
    hooks.append(dict(type='command', command=f'"{bin_dir / "boocode"}" sudo hook post-tool-use',
                      statusMessage='BooCode is checking for exposed credentials'))
    settings.write_text(json.dumps({'hooks': {'PreToolUse': [{'hooks': hooks}]}}))
    (bin_dir / 'agent-sync').symlink_to('/nonexistent/agent-sync')
    (home / '.config/agent-sync/config.json').write_text('{}')
    unit = home / '.config/systemd/user/agent-sync.service'
    unit.write_text('[Service]\nType=oneshot\nExecStart=python3 /home/x/agent-sync/agent-sync sync\nTimeoutStartSec=30min\n')
    env = {'HOME': folder, 'PATH': f'{stubs}:/usr/bin:/bin', 'XDG_RUNTIME_DIR': str(runtime)}

    def enable():
        done = subprocess.run([bundle / 'enable'], env=env, capture_output=True, text=True, timeout=60)
        assert done.returncode == 0, done.stderr
        return done.stdout

    markers = home / '.local/share/agent-sync/excluded/skills'
    markers.mkdir(parents=True)
    (markers / hashlib.sha256(b'*/cozycode-make').hexdigest()).touch()
    assert not (bundle / 'bin/keep').is_symlink()
    assert not (bundle / 'bin/keep').exists()
    enable()
    migrated = json.loads(settings.read_text())['hooks']['PreToolUse'][0]['hooks']
    assert [item['command'] for item in migrated] == [
        f'"{bin_dir / "cozycode"}" sudo hook pre-tool-use',
        f'"{bin_dir / "cozycode"}" passwords hook pre-tool-use', 'custom',
        f'"{bin_dir / "cozycode"}" sudo hook post-tool-use']
    assert migrated[-1]["statusMessage"] == 'CozyCode is checking for exposed credentials'
    for name, file in {'agent-browser': 'bin/agent-browser', 'mcp-lazy': 'bin/mcp-lazy',
                       'agent-browser-shared': 'agent-browser/shared.py',
                       'agent-browser-workspace': 'agent-browser/workspace.py',
                       'agent-sync': 'sync/agent-sync',
                       'chatgpt-agent': 'chatgpt/bin/chatgpt-agent'}.items():
        assert os.readlink(bin_dir / name) == str(bundle / file), name
        assert os.access(bin_dir / name, os.X_OK), name
    assert (bin_dir / 'keep').read_text() == 'an older keep'
    assert (bin_dir / 'elevate').read_text() == 'an older elevate'
    kept = next((home / '.local/share/omarchycode/backups').iterdir())
    assert os.readlink(kept / 'agent-sync') == '/nonexistent/agent-sync'
    assert not (home / '.claude/skills/keep').is_symlink(), 'a skill that is there stays'
    assert not (home / '.codex/skills/keep').exists()
    for agent in ('.codex', '.copilot', '.config/opencode'):
        assert (home / agent / 'skills/cozycode/SKILL.md').is_file()
        assert not (home / agent / 'skills/cozycode-make').exists()
    assert (home / '.config/opencode/plugins/cozycode-passwords.js').is_file()
    assert (home / '.local/share/agent-browser/extension/manifest.json').is_file()
    host = home / '.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/dev.agent_browser.host.json'
    assert json.loads(host.read_text())['path'] == str(bin_dir / 'agent-browser')
    assert unit.read_text() == ('[Service]\nType=oneshot\n'
                                f'ExecStart=python3 -B {bundle}/sync/agent-sync sync\nTimeoutStartSec=30min\n')
    assert enable() == '', 'a second run changes nothing'
    for old in ('keep', 'elevate'):
        (bin_dir / old).unlink()
        (bin_dir / old).symlink_to('omarchycode')
    plugins = home / '.config/opencode/plugins'
    (plugins / 'cozycode-passwords.js').rename(plugins / 'keep.js')
    assert enable() == ''
    assert (plugins / 'cozycode-passwords.js').is_file()
    assert not (plugins / 'keep.js').is_symlink()
    assert all(not (bin_dir / old).exists() for old in ('keep', 'elevate'))
    assert (home / 'systemctl').read_text() == '--user daemon-reload\n'
    assert len(list((home / '.local/share/omarchycode/backups').iterdir())) == 1
print('PASS bundle commands, skills, browser extension and timer, with the old ones kept')
