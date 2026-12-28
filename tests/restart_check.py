"""Check a built desktop's restart handshake without letting it open a window."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile


def check(program, folder, valid):
    channel, inherited = socket.socketpair()
    env = dict(os.environ, TASTO_HOME=str(folder), OMARCHYCODE_KEEP='off')
    with channel, inherited, subprocess.Popen(
        [program, '--check-ui', '--resume-window', '7'], env=env, stdin=inherited,
        cwd=folder, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as candidate:
        inherited.close()
        channel.settimeout(10)
        try:
            reply = channel.recv(1024)
            if valid:
                assert reply == b'ready\n' and candidate.poll() is None, reply
            else:
                assert reply and not reply.startswith(b'ready'), reply
            # Never authorize the GUI. Closing the channel cancels the handoff.
            channel.close()
            _, error = candidate.communicate(timeout=10)
            assert candidate.returncode
            if valid:
                assert b'Restart cancelled' in error, error
        finally:
            if candidate.poll() is None:
                candidate.kill()
                candidate.wait()


def main(program):
    with tempfile.TemporaryDirectory() as base:
        folder = Path(base)
        saved = folder / 'desktop-7.json'
        saved.write_text('{"open":[]}')
        check(program, folder, False)
        session = dict(open=[dict(number=1, target=dict(project=1, thread=None, parent=None),
                                  provider='Echo', draft='unsent')], parked=[], focus=1,
                       zoom=False, sidebar=True, splits=dict(columns=0.5, rows=0.5), reading={})
        saved.write_text(json.dumps(session))
        check(program, folder, True)
        assert json.loads(saved.read_text()) == session
        assert not (folder / 'state.db').exists()
    print('PASS replacement validates the selected session, waits for permission and honors cancellation')


if __name__ == '__main__':
    main(Path(sys.argv[1]).resolve())
