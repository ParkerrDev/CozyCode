"""Exercise the retirement report against a fixture with no network or real settings."""
from pathlib import Path
import json
import os
import subprocess
import tempfile

here = Path(__file__).resolve().parents[1]
entries = json.loads((here / 'projects.json').read_text())
assert len(entries) == len({e['repo'] for e in entries})
for row in entries:
    assert (here.parent / row['source']).exists(), row['source']
with tempfile.TemporaryDirectory() as folder:
    home = Path(folder)
    env = {'HOME':folder, 'PATH':'/usr/bin:/bin', 'GIT_CONFIG_NOSYSTEM':'1'}
    root = home / 'repos'
    checkout = root / 'demo'
    checkout.mkdir(parents=True)
    def git(*args):
        return subprocess.check_output(['git', '-C', checkout, *args], env=env, text=True).strip()
    git('init', '-q', '-b', 'master')
    git('-c', 'user.name=ParkerrDev', '-c', 'user.email=114211845+ParkerrDev@users.noreply.github.com',
        'commit', '-q', '--allow-empty', '-m', 'fixture')
    rev = git('rev-parse', 'HEAD')
    git('update-ref', 'refs/remotes/origin/master', rev)
    (home / 'projects.json').write_text(json.dumps([dict(repo='demo', rev=rev, source='demo')]))
    report = home / 'report'
    report.write_bytes((here / 'repos').read_bytes())
    cli = home / '.local/bin/cozycode'
    cli.parent.mkdir(parents=True)
    def project(roots):
        data = json.dumps(dict(projects=[dict(id=7, roots=roots)]))
        cli.write_text(f"#!/bin/sh\necho '{data}'\n")
        cli.chmod(0o755)
    def check():
        out = subprocess.check_output(['python3', '-B', report, root, '--json'], env=env)
        return json.loads(out)[0]
    assert check()['status'] == 'keep'
    project([])
    assert check()['status'] == 'review'
    project([str(checkout)])
    assert 'Project 7' in check()['reasons']
    project([])
    (cli.parent / 'tool').symlink_to(checkout / 'installed')
    assert '1 active links' in check()['reasons']
    (checkout / 'new').touch()
    assert 'Local edits' in check()['reasons']
    git('update-ref', '-d', 'refs/remotes/origin/master')
    assert 'Local commits' in check()['reasons']
print('PASS inventory, project roots, links, local changes, unknown state and unpublished commits')
