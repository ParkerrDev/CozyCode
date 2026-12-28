"""Check the installed command against a disposable Codex app server."""
from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile

app = Path(sys.argv[1]).resolve()
fake = r'''
from pathlib import Path
import json, os, sys
assert sys.argv[1:] == ['app-server']
root = Path(os.environ['FIXTURE'])
config = json.loads((root/'data').read_text())
assert os.environ['CODEX_HOME'] == config['home']
for line in sys.stdin:
    req = json.loads(line)
    method = req['method']
    if method == 'initialized':
        continue
    if method == 'initialize':
        data = {}
    elif method == 'account/read':
        data = {'account':{'email':config['email'],'type':'chatgpt','planType':'pro'}}
    elif method == 'account/rateLimits/read':
        data = {'rateLimitResetCredits':config['summary']}
    elif method == 'account/rateLimitResetCredit/consume':
        with (root/'consumed').open('a') as out:
            print(json.dumps(req['params']),file=out)
        if config['result'] == 'disconnect':
            break
        data = {'outcome':config['result']}
    else:
        raise ValueError(method)
    print(json.dumps({'id':req['id'],'result':data}),flush=True)
'''
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    direct = root/'direct'
    direct.mkdir()
    # A missing or broken fixture must never fall through to the installed CLI.
    if os.pathsep in directory or not root.is_absolute():
        raise ValueError('Use a single absolute fixture directory')
    env = dict(HOME=directory, PBRAINCODE_HOME=directory, OMARCHYCODE_HOME=directory,
               FIXTURE=directory, CODEX_HOME=str(direct), PATH=directory)
    (root/'providers.json').write_text(json.dumps([
        dict(name='Work',command='codex',home=directory),
        dict(name='Direct',command='codex'),
        dict(name='Shell',command='sh'),dict(name='Mapped',command='codex',usage_account='office')]))
    (root/'codex').write_text('#!'+str(Path(sys.executable).resolve())+' -I\n'+fake)
    (root/'codex').chmod(0o700)
    log = root/'consumed'
    credit = dict(id='first',status='available',resetType='codexRateLimits',expiresAt=4102444800)
    other = dict(credit,id='second',expiresAt=None)
    credits = [other, dict(credit,id='expired',expiresAt=1), credit]
    def run(*args,ok=True,email='one@example.org',count=2,items=credits,result='reset'):
        summary = dict(availableCount=count,credits=items)
        home = str(direct) if args[1]=='Direct' else directory
        (root/'data').write_text(json.dumps(dict(home=home,email=email,summary=summary,result=result)))
        p = subprocess.run([app,*args],cwd=root,env=env,capture_output=True,timeout=10,check=False)
        assert (p.returncode==0)==ok,(args,p.stderr)
        if ok:
            return json.loads(p.stdout)

    base = ['reset-credit','Work']
    for name in ('Shell','Mapped'):
        run('reset-credit',name,ok=False)
    assert run(*base,count=0)['outcome']=='noCredit'
    preview = run(*base)
    assert preview['outcome']=='review' and preview['account']=='one@example.org'
    assert 'first' not in json.dumps(preview)
    confirm = [*base,'--confirm',preview['review']]
    run(*confirm,ok=False,email='two@example.org')
    run(*confirm,ok=False,items=[other])
    run(*confirm,ok=False,count=1)
    run(*base,'--confirm','invalid',ok=False)
    assert not log.exists()
    # Hiding an account from the model picker keeps its resets usable.
    run('disable','Work')
    assert run(*base)['outcome']=='review'
    for outcome in ('reset','alreadyRedeemed','nothingToReset','noCredit'):
        assert run(*confirm,result=outcome)['outcome']==outcome
    run(*confirm,result='disconnect',ok=False)
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    assert len(calls)==5 and all(r['creditId']=='first' for r in calls)
    assert len({r['idempotencyKey'] for r in calls})==1

    # A direct profile inherits CODEX_HOME. With only a count, Codex selects
    # the credit and the same confirmation must retry the same attempt.
    cli = ['reset-credit','Direct']
    offer = run(*cli,items=None)
    assert offer['outcome']=='review' and offer['provider']=='Codex'
    assert offer['available']==2 and offer['expires'] is None
    retry = [*cli,'--confirm',offer['review']]
    run(*base,'--confirm',offer['review'],items=None,ok=False)
    run(*retry,items=[],ok=False)
    run(*retry,items=credits,ok=False)
    run(*retry,items=None,count=1,ok=False)
    assert len(log.read_text().splitlines())==len(calls)
    run(*retry,items=None,result='disconnect',ok=False)
    assert run(*retry,items=None)['outcome']=='reset'
    attempts = [json.loads(line) for line in log.read_text().splitlines()[len(calls):]]
    assert len(attempts)==2 and attempts[0]==attempts[1]
    assert 'creditId' not in attempts[0] and attempts[0]['idempotencyKey']
    assert attempts[0]['idempotencyKey']!=calls[0]['idempotencyKey']
    print('PASS Codex account binding, direct and linked profiles, exact and count-only resets, retries')
