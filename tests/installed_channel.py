"""Read a published index through a private gateway using the installed desktop."""
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile


def exercise(binary, index, home):
    host = home / 'host'
    builds = host / 'desktop-builds'
    builds.mkdir(parents=True)
    key = host / 'key'
    key.write_text(secrets.token_hex(32))
    key.chmod(0o600)
    data = home / '.local/share/omarchycode'
    data.mkdir(parents=True)
    env = dict(HOME=str(home), PATH='/usr/bin:/bin', OMARCHYCODE_KEEP='off', TMPDIR=str(home))
    command = [binary / 'omarchycode', 'remote', key, '--sync', '--port', '0']
    with subprocess.Popen(command, env=dict(env, TASTO_HOME=str(host)), cwd=host,
                          stderr=subprocess.PIPE, text=True) as gateway:
        try:
            line = gateway.stderr.readline()
            assert line.startswith('Listening on 127.0.0.1:'), line
            local = 'http://' + line.split()[-1]
            workspace = secrets.token_hex(16)
            profile = data / 'peer.json'
            profile.write_text(json.dumps(dict(local=local, scope='sync', workspace=workspace,
                                               secret=key.read_text())))
            profile.chmod(0o600)
            (data / 'computers.json').write_text(json.dumps([dict(
                id=workspace, name='Fixture', path=str(profile), local=local, auto=False)]))

            def check(ok, expected):
                proc = subprocess.run([binary / 'omarchycode-desktop', '--check-shared-update'],
                                      env=env, cwd=home, capture_output=True, text=True, timeout=12)
                assert (proc.returncode == 0) == ok, proc
                assert expected in proc.stdout + proc.stderr, proc

            check(False, 'No paired computer offered')
            published = builds / 'index.json'
            shutil.copyfile(index, published)
            check(True, 'Verified signed desktop feed. No newer build.')
            envelope = json.loads(published.read_bytes())
            envelope['payload'] += ' '
            published.write_text(json.dumps(envelope))
            check(False, 'Unrecognized desktop build signature')
        finally:
            gateway.terminate()
            gateway.wait(timeout=5)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as folder:
        exercise(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(folder).resolve())
    print('PASS installed client handles absent, current and tampered signed indexes')
