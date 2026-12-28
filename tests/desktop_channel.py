"""Check the paired release format without touching the builder's key or applications."""
import hashlib
import json
import os
import plistlib
from pathlib import Path
import subprocess
import sys
import tempfile

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

tool = Path(__file__).resolve().parents[1] / 'bin/desktop-channel'


def check(root):
    env = dict(os.environ, HOME=str(root), COZYCODE_BUILD='701')

    def call(*args, ok=True):
        proc = subprocess.run([sys.executable, tool, *args], cwd=root, env=env, capture_output=True, text=True)
        assert (proc.returncode == 0) == ok, (args, proc.stderr)
        return proc.stdout.strip()

    signer = call('enable')
    assert signer == call('enable') == call('public')
    env['COZYCODE_SIGNER'] = signer
    key = root/'.config/cozycode/desktop-ed25519'
    assert key.stat().st_mode & 0o077 == 0
    key.chmod(0o644)
    call('public', ok=False)
    key.chmod(0o600)

    (root/'desktop').mkdir()
    (root/'desktop/Cargo.toml').write_text('[package]\nversion="1.2.3"\n')
    binary = root/'target/release/omarchycode-desktop'
    binary.parent.mkdir(parents=True)
    binary.write_text('#!/bin/sh\necho "CozyCode 1.2.3 build 701"\n')
    binary.chmod(0o700)
    plist = root/'target/mac-build/aarch64-apple-darwin/release/Tasto.app/Contents/Info.plist'
    plist.parent.mkdir(parents=True)
    plist.write_bytes(plistlib.dumps({'CFBundleIdentifier': 'sample'}))
    call('stamp', plist)
    assert plistlib.loads(plist.read_bytes()) == dict(
        CFBundleIdentifier='sample', CFBundleShortVersionString='1.2.3', CFBundleVersion='701')
    targets = ('linux-x86_64', 'macos-aarch64')
    for target in targets:
        (root/f'target/p3code-{target}.tar.gz').write_bytes(target.encode())
    envelope = json.loads(call('sign'))
    Ed25519PublicKey.from_public_bytes(bytes.fromhex(signer)).verify(
        bytes.fromhex(envelope['signature']), envelope['payload'].encode())
    payload = json.loads(envelope['payload'])
    assert payload['channel'] == 'cozycode-desktop-v1' and payload['build'] == 701
    assert payload['packages'] == {
        t: dict(size=len(t), sha256=hashlib.sha256(t.encode()).hexdigest()) for t in targets}
    env['COZYCODE_SIGNER'] = '00' * 32
    call('sign', ok=False)
    env.update(COZYCODE_SIGNER=signer, COZYCODE_BUILD='702')
    call('sign', ok=False)
    call('stamp', plist)
    call('sign', ok=False)


with tempfile.TemporaryDirectory() as folder:
    check(Path(folder))
print('PASS private signing key, native manifests, package digests and mismatched builds')
