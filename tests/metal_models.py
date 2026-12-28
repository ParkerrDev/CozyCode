"""Check the installed CLI and its Metal model worker without using a service."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def provider():
    calls = [json.loads(line) for line in sys.stdin]
    assert [call['method'] for call in calls] == [
        'initialize', 'notifications/initialized', 'tools/call']
    request = calls[-1]['params']
    assert request['name'] == 'query_models'
    query = request['arguments']['text']
    print(json.dumps(dict(jsonrpc='2.0', id=1, result={})))
    if Path('offline').exists():
        result = dict(isError=True, content=[dict(type='text', text='Retry after 60 seconds')])
    else:
        metric = 'evaluations.artificial_analysis_intelligence_index'
        count = {'none': 0, 'many': 50}.get(query, 2)
        models = [dict(name=f'Model {i} }} "name"', slug=f'model-{i}',
                       values={metric: 50-i, 'pricing.price_1m_input_tokens': i})
                  for i in range(count)]
        data = dict(retrieved_at='2026-12-28', source='local fixture',
                    intelligence_index_version='test', models=models)
        result = dict(structuredContent=data, content=[dict(type='text', text=json.dumps(data))])
    print(json.dumps(dict(jsonrpc='2.0', id=2, result=result)))


def exercise(command, root):
    home = root / 'workspace'
    home.mkdir()
    helper = root / 'provider'
    helper.write_text(f'#!{sys.executable}\n' + Path(__file__).read_text())
    helper.chmod(0o700)
    (root / 'artificial-analysis-mcp').symlink_to(helper)
    env = dict(PATH=str(root), HOME=str(root), TASTO_HOME=str(home), AA_API_KEY='fixture')

    def lookup(query):
        run = subprocess.run([command, 'models', query], cwd=root, env=env,
                             text=True, capture_output=True, timeout=8)
        assert run.returncode == 0, (run.returncode, run.stderr)
        return run.stdout

    two = lookup('two names')
    assert 'local fixture' in two and '2026-12-28' in two
    assert two.index('Model 0 } "name"') < two.index('Model 1 } "name"')
    assert 'Index 50 ' in two and 'Index 49 ' in two
    assert 'https://artificialanalysis.ai/models/model-1' in two
    assert 'No measured models matched' in lookup('none')
    assert lookup('many').count('Model ') == 50
    (root / 'offline').touch()
    retry = lookup('two names')
    assert 'Retry after' in retry and retry.endswith(two)
    assert (home / 'analysis-backoff').is_file()
    assert not list(root.glob('analysis-*'))
    assert lookup('many').count('Model ') == 50


if Path(sys.argv[0]).name in ('provider', 'artificial-analysis-mcp'):
    provider()
else:
    with tempfile.TemporaryDirectory() as folder:
        exercise(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print('PASS native model selection, multiple rows, empty results, cache and backoff')
