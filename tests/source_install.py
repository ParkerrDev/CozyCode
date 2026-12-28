"""Exercise the source installer in an isolated, changing checkout."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def script(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text('#!/bin/sh\nset -eu\n' + body + '\n')
    path.chmod(0o700)


def check_fingerprint(base):
    tree = base / 'fingerprint'
    (tree / 'bin').mkdir(parents=True)
    probe = tree / 'bin/source-id'
    shutil.copy2(ROOT / 'bin/source-id', probe)
    subprocess.run(['git', 'init', '-q', '--initial-branch=master'], cwd=tree, check=True)
    names = ['bin/source-id', 'bin/Z', 'bin/a', 'bin/A copy']
    for name in names[1:]:
        (tree / name).write_text(name)
    entries = ''.join(f'{hashlib.sha256((tree / name).read_bytes()).hexdigest()}  {name}\n'
                      for name in sorted(names))
    expected = hashlib.sha256(entries.encode()).hexdigest()[:32]
    locales = subprocess.check_output(['locale', '-a'], text=True).splitlines()
    english = next((name for name in locales if name.lower().startswith('en_us')), None)
    for locale in filter(None, ['C', english]):
        result = subprocess.check_output([probe], env=dict(os.environ, LC_ALL=locale), text=True)
        assert result.split()[0] == expected, (locale, result, expected)
    print('PASS the desktop and terminal fingerprint the same checkout identically')


def check(base):
    home = base/'home'
    tree = base/'test "checkout"'
    tools = tree/'bin'
    tools.mkdir(parents=True)
    binary = home/'.local/bin'
    data = home/'.local/share/omarchycode'
    binary.mkdir(parents=True)
    bundle = data/'integrations'
    bundle.mkdir(parents=True)
    (bundle/'.omarchycode-integrations').touch()
    (bundle/'first').touch()
    (binary/'omarchycode').write_text('original')
    (data/'install.json').write_text('original')
    for item in ['kern', 'skills', 'openair', 'assets', 'omarchy']:
        (tree/item).symlink_to(ROOT/item)
    for name in ['install', 'build-metal', 'update-common', 'refresh-watchers', 'desktop-channel']:
        shutil.copy2(ROOT/'bin'/name, tools)
    # The simulated compiler can edit a source after the initial fingerprint.
    script(base/'commands'/'cargo', 'if test "$FAULT" = edit; then touch changed; fi')
    script(tools/'source-id', 'if test -f changed; then echo new 1; else echo old 1; fi')
    script(base/'commands'/'systemctl', 'exit 3')
    script(tools/'build-pbrain', 'cp bin/source-id "$1"')
    script(tree/'integrations/build', '''mkdir -p "$1"
touch "$1/.omarchycode-integrations"
cp bin/enable "$1/enable"''')
    script(tools/'enable', '''case "$FAULT" in
    error) exit 44 ;;
    signal) kill -TERM "$PPID" ;;
esac''')
    for suffix in ['', '-remote', '-terminal', '-desktop']:
        script(tree/'target/release'/('omarchycode'+suffix), '''
if test "/proc/$$/fd/9" -ef "$HOME/.local/bin"; then exit 90; fi
exit 0''')
    for failure, expected in [('edit', 1), ('error', 44), ('signal', 143), ('', 0)]:
        env = dict(COZYCODE_ENGINE='rust', HOME=str(home), PATH=f'{base}/commands:/usr/bin:/bin', FAULT=failure)
        result = subprocess.run([tools/'install'], env=env, timeout=15, capture_output=True)
        assert result.returncode == expected, (failure, result)
        (tree/'changed').unlink(missing_ok=True)
        assert not list(binary.glob('.cozycode.*'))
        if failure:
            assert (binary/'omarchycode').read_text() == 'original'
            assert (data/'install.json').read_text() == 'original'
            assert not os.path.lexists(binary/'cozycode')
            assert not os.path.lexists(binary/'boocode')
            assert not (binary/'omarchycode-desktop').exists()
            assert (bundle/'first').exists()
    assert (binary/'cozycode-desktop').samefile(binary/'boocode-desktop')
    assert (binary/'cozycode').samefile(binary/'boocode')
    assert json.loads((data/'install.json').read_text()) == dict(path=str(tree), build='old')
    print('PASS source edit, activation failure, interruption, rollback and successful retry')


def check_package(base):
    package = base/'release'
    home = base/'fresh'
    commands = base/'fresh commands'
    binary = home/'.local/bin'
    data = home/'.local/share/omarchycode'
    for path in ('tools/bin', 'tools/browser', 'extension', 'openair'):
        (package/path).mkdir(parents=True, exist_ok=True)
    (package/'omarchy').symlink_to(ROOT/'omarchy')
    shutil.copy2(ROOT/'bin/update-linux', package/'install')
    shutil.copy2(ROOT/'bin/update-common', package)
    for name in ('SKILL.md', 'organize-threads.md', 'task-list.md', 'icon.svg',
                 'openair/SKILL.md', 'openair/openair-plugin.json', 'omarchycode.desktop'):
        (package/name).touch()
    for name in ('omarchycode', 'omarchycode-desktop', 'omarchycode-remote', 'omarchycode-terminal',
                 'pbraincode-engine', 'omarchy-notification-send', 'openair/activity', 'mcp-lazy',
                 'omarchycode-browser', 'run', 'refresh-watchers'):
        script(package/name, 'exit 0')
    script(commands/'omarchy', 'exit 0')
    script(package/'tools/enable', 'exit "$FAULT"')
    for error in (44, 0):
        env = dict(HOME=str(home), PATH=f'{commands}:/usr/bin:/bin', FAULT=str(error))
        result = subprocess.run([package/'install'], env=env, capture_output=True, timeout=15)
        assert result.returncode == error, result
        assert not list(binary.glob('.cozycode.*'))
        assert (data/'integrations').exists() == (error == 0)
        assert os.path.lexists(binary/'cozycode') == (error == 0)
    assert (binary/'tasto').samefile(binary/'cozycode')
    assert (data/'integrations/.omarchycode-integrations').is_file()
    assert (home/'.config/omarchy/plugins/parkerrdev.omarchycode/manifest.json').is_file()
    print('PASS Linux package rollback, first install and Omarchy integration')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as folder:
        check_fingerprint(Path(folder))
        check(Path(folder))
        check_package(Path(folder))
