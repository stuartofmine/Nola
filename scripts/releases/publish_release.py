#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Verify or publish the five desktop, Android and CLI release assets."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import subprocess
import shutil
import tarfile
import tempfile

from github_release import GitHub, REPOSITORY
from prepare_version import validate_identity

BASE = f'/repos/{REPOSITORY}'
ASSETS = ('macos-aarch64-{}.pkg', 'android-{}.apk', 'cli-macos-aarch64-{}.tar.gz',
          'cli-linux-x86_64-{}.tar.gz', 'cli-linux-aarch64-{}.tar.gz')


def verify_asset(asset, size, digest):
    if (asset['state'], asset['size'], asset.get('digest')) != ('uploaded', size, digest):
        raise ValueError(f"Release asset differs from local package: {asset['name']}")


def verify_macos_cli(archive, version):
    member_name = f'nola-{version}-macos-aarch64/nola'
    with tempfile.TemporaryDirectory() as tmp, tarfile.open(archive, 'r:gz') as bundle:
        members = [m for m in bundle if m.name == member_name]
        if len(members) != 1 or not members[0].isfile() or not members[0].mode & 0o111:
            raise ValueError('Missing or invalid macOS CLI executable')
        binary = Path(tmp) / 'nola'
        with bundle.extractfile(members[0]) as source, binary.open('wb') as target:
            shutil.copyfileobj(source, target)
        binary.chmod(0o755)
        subprocess.run(['codesign', '--verify', '--strict', '--check-notarization',
                        '-R=anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists',
                        str(binary)], check=True)


def publish(client, packages, identity, commit, write):
    version = identity['version']
    tag = 'v' + version
    source = client.api('GET', BASE + '/contents/release/update-source.json?ref=' + commit)
    remote = json.loads(base64.b64decode(source['content']))
    if any(remote[k] != identity[k] for k in ('version', 'build')):
        raise ValueError('Public commit and local release identity differ')
    files = [packages / ('Nola-' + template.format(version)) for template in ASSETS]
    local = {}
    for p in files:
        if p.is_symlink() or not p.is_file() or not p.stat().st_size:
            raise ValueError(f'Missing or invalid package: {p.name}')
        with p.open('rb') as stream:
            digest = hashlib.sha256()
            for chunk in iter(lambda: stream.read(1024 * 1024), b''):
                digest.update(chunk)
        local[p.name] = (p.stat().st_size, 'sha256:' + digest.hexdigest())
    subprocess.run(['xcrun', 'stapler', 'validate', str(files[0])], check=True)
    subprocess.run(['spctl', '--assess', '--type', 'install', str(files[0])], check=True)
    verify_macos_cli(files[2], version)
    page = 1
    release = None
    while release is None:
        entries = client.api('GET', f'{BASE}/releases?per_page=100&page={page}')
        release = next((entry for entry in entries if entry['tag_name'] == tag), None)
        if len(entries) < 100:
            break
        page += 1
    refs = client.api('GET', BASE + '/git/matching-refs/tags/' + tag)
    ref = next((r for r in refs if r['ref'] == 'refs/tags/' + tag), None)
    if ref and ref['object']['sha'] != commit:
        raise ValueError('Existing tag points to another object')
    if release is None:
        if not write:
            raise ValueError('Release does not exist')
        release = client.api('POST', BASE + '/releases', {
            'tag_name': tag, 'name': 'Nola ' + version, 'target_commitish': commit,
            'draft': True, 'body': 'macOS Apple Silicon (notarized PKG), Android arm64 (APK), '
            'and CLI archives for macOS arm64, Linux x86_64 and Linux arm64.'})
    if release['draft'] and release['target_commitish'] != commit:
        raise ValueError('Draft targets a different public commit')
    url = BASE + '/releases/' + str(release['id'])
    assets = {a['name']: a for a in client.api('GET', url + '/assets?per_page=100')}
    if assets.keys() - local.keys():
        raise ValueError('Unexpected files attached to release')
    for p in files:
        asset = assets.get(p.name)
        if asset is None:
            if not (write and release['draft']):
                raise ValueError(f'Missing remote asset: {p.name}')
            asset = client.upload(release['id'], p)
        verify_asset(asset, *local[p.name])
    if release['draft']:
        if not write:
            raise ValueError('Release is still a draft')
        client.api('PATCH', url, {'draft': False, 'make_latest': 'true'})
    public = client.api('GET', BASE + '/releases/tags/' + tag)
    ref = client.api('GET', BASE + '/git/ref/tags/' + tag)
    if public['draft'] or public['id'] != release['id'] or ref['object']['sha'] != commit:
        raise ValueError('Published release or tag verification failed')
    if {a['name'] for a in public['assets']} != local.keys():
        raise ValueError('Published asset list differs from local packages')
    for asset in public['assets']:
        verify_asset(asset, *local[asset['name']])
    print(public['html_url'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['verify', 'publish'])
    parser.add_argument('--packages', type=Path, required=True)
    parser.add_argument('--public-commit', required=True)
    args = parser.parse_args()
    if not re.fullmatch('[0-9a-f]{40}', args.public_commit):
        parser.error('Provide the full reviewed public commit SHA')
    try:
        publish(GitHub(), args.packages, validate_identity(Path(__file__).resolve().parents[2]),
                args.public_commit, args.action == 'publish')
    except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f'Release failed: {error}\n')
