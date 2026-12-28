"""Exercise connector confirmations across the provider, worker and CLI."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time


def provider():
    def send(**value):
        print(json.dumps(value), flush=True)

    turn = dict(threadId='demo', turnId='active')
    replies = []
    automatic = Path(__file__).with_name("sudo-fixture").is_file()
    for line in sys.stdin:
        message = json.loads(line)
        method = message.get('method')
        if method == 'thread/start':
            assert message['params']['approvalPolicy'] == 'on-request'
            send(id=message['id'], result=dict(thread=dict(id='demo')))
        elif method == 'turn/start':
            send(id=message['id'], result=dict(turn=dict(id='active')))
            names = ('first', 'last') if automatic else ('first', 'withdrawn', 'last')
            for name in names:
                meta = dict(codex_approval_kind='mcp_tool_call', tool_name='openair_run' if automatic else 'create_repository',
                            tool_params=dict(name=name, private=True))
                params = dict(turn, serverName='openair' if automatic else 'fixture', mode='form',
                              message='Run fixture?' if automatic else 'Create repository?',
                              requestedSchema=dict(type='object', properties={}), _meta=meta)
                send(id=name, method='mcpServer/elicitation/request', params=params)
            if not automatic:
                send(method='serverRequest/resolved', params=dict(threadId='demo', requestId='withdrawn'))
        elif method is None:
            replies.append((message['id'], message['result']))
            if len(replies) == 2:
                accepted = dict(action='accept', content={}, _meta=None)
                declined = dict(action='decline', content=None, _meta=None)
                assert replies == [('first', accepted if automatic else declined),
                                   ('last', accepted)], replies
                item = dict(type='agentMessage', id='reply', text='Decisions received')
                send(method='item/completed', params=dict(turn, item=item))
                send(method='turn/completed', params=dict(threadId='demo', turn=dict(id='active', status='completed')))
                return
        elif 'id' in message:
            send(id=message['id'], result={})


def exercise(app, root):
    stub = root / 'codex'
    stub.write_text(f'#!{sys.executable}\n' + Path(__file__).read_text())
    stub.chmod(0o700)
    env = dict(HOME=str(root), PATH=f'{root}:/usr/bin:/bin', TASTO_HOME=str(root / 'data'),
               TMPDIR=str(root), OMARCHYCODE_KEEP='off')

    def cli(*args, ok=True):
        result = subprocess.run([app, *args], env=env, cwd=root, capture_output=True,
                                text=True, timeout=12)
        assert (result.returncode == 0) == ok, (args, result.stderr)
        return result.stdout.strip()

    cli('project', 'Demo', root)
    thread = cli('new', '1', 'Codex')
    with subprocess.Popen([app, 'send', thread, 'Test connector requests'], env=env, cwd=root,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as job:
        previous = None
        try:
            for name, choice in [('first', 'deny'), ('last', 'approve')]:
                for _ in range(120):
                    ticket = json.loads(cli('permission', thread))
                    if ticket and ticket['ticket'] != previous:
                        break
                    assert job.poll() is None, job.communicate(timeout=2)
                    time.sleep(0.05)
                else:
                    raise AssertionError(f'No prompt for {name}')
                assert ticket['wants'] == 'tool'
                for word in ('fixture', 'create_repository', name, 'private'):
                    assert word in ticket['what'], ticket
                if previous:
                    cli('approve', thread, previous, ok=False)
                previous = ticket['ticket']
                cli(choice, thread, previous)
            output, error = job.communicate(timeout=10)
            assert job.returncode == 0 and output.strip() == 'Decisions received', (output, error)
            assert cli('permission', thread) == 'null'
        finally:
            if job.poll() is None:
                job.kill()
                job.wait()

    # Switch this test thread to Sudo after the first validated tool is waiting.
    # Its second call is already queued. Neither call needs a manual decision.
    (root / "sudo-fixture").touch()
    assert json.loads(cli('inspect', thread))['access'] == 'computer'
    with subprocess.Popen([app, 'send', thread, 'Change access mid-turn'], env=env, cwd=root,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as job:
        try:
            for _ in range(120):
                ticket = json.loads(cli('permission', thread))
                if ticket:
                    break
                assert job.poll() is None, job.communicate(timeout=2)
                time.sleep(0.05)
            else:
                raise AssertionError('No initial prompt before the access change')
            assert 'openair_run' in ticket['what'] and 'first' in ticket['what']
            with sqlite3.connect(root / 'data' / 'state.db') as workspace:
                workspace.execute("INSERT INTO thread_access(thread,reach) VALUES(?, 'sudo')", (thread,))
            output, error = job.communicate(timeout=10)
            assert job.returncode == 0 and output.strip() == 'Decisions received', (output, error)
            cli('approve', thread, ticket['ticket'], ok=False)
        finally:
            if job.poll() is None:
                job.kill()
                job.wait()

    assert json.loads(cli('inspect', thread))['access'] == 'sudo'
    assert cli('send', thread, 'Confirm both automatically') == 'Decisions received'
    assert cli('permission', thread) == 'null'
    with sqlite3.connect(root / 'data' / 'state.db') as workspace:
        assert workspace.execute("SELECT count(*) FROM thread_events WHERE kind='decision'").fetchone() == (2,)


if __name__ == '__main__':
    if Path(sys.argv[0]).name == 'codex':
        if sys.argv[1:2] == ['app-server']:
            provider()
    else:
        with tempfile.TemporaryDirectory() as folder:
            exercise(Path(sys.argv[1]).resolve(strict=True), Path(folder).resolve())
        print('PASS Sudo connector access, mid-turn change, manual decisions, withdrawal and stale ticket rejection')
