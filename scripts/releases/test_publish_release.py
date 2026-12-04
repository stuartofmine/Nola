# SPDX-License-Identifier: Apache-2.0
import base64
import hashlib
import json
import io
import tarfile
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from publish_release import ASSETS, BASE, publish


class PublishTests(unittest.TestCase):
    def test_resume_partial_draft_then_verify_without_writing(self):
        identity = {'version': '0.0.1', 'build': 5}
        commit = 'c' * 40
        draft = {'id': 42, 'tag_name': 'v0.0.1', 'draft': True, 'target_commitish': commit}
        assets = []

        def api(method, path, value=None):
            if path.startswith(BASE + '/contents/'):
                return {'content': base64.b64encode(json.dumps(identity).encode()).decode()}
            if path.startswith(BASE + '/releases?'):
                return [draft]
            if path.startswith(BASE + '/git/matching-refs'):
                return []
            if path.endswith('/assets?per_page=100'):
                return assets
            if method == 'PATCH' and path.endswith('/42'):
                self.assertEqual(len(assets), len(ASSETS))
                draft.update(value)
                return draft
            if path.endswith('/releases/tags/v0.0.1'):
                return dict(draft, assets=assets, html_url='fixture release')
            if path.endswith('/git/ref/tags/v0.0.1'):
                return {'object': {'sha': commit}}
            self.fail((method, path))

        def upload(release_id, path):
            data = path.read_bytes()
            asset = dict(name=path.name, state='uploaded', size=len(data),
                         digest='sha256:' + hashlib.sha256(data).hexdigest())
            assets.append(asset)
            return asset

        client = Mock()
        client.api.side_effect = api
        client.upload.side_effect = upload
        with tempfile.TemporaryDirectory() as tmp, patch('publish_release.subprocess.run'):
            directory = Path(tmp)
            for index, template in enumerate(ASSETS):
                path = directory / ('Nola-' + template.format(identity['version']))
                path.write_bytes(path.name.encode())
                if template.startswith('cli-macos'):
                    with tarfile.open(path, 'w:gz') as archive:
                        member = tarfile.TarInfo('nola-0.0.1-macos-aarch64/nola')
                        member.size, member.mode = 1, 0o755
                        archive.addfile(member, io.BytesIO(b'x'))
                if index == 0:
                    upload(42, path)
            publish(client, directory, identity, commit, True)
            self.assertEqual(client.upload.call_count, len(ASSETS) - 1)
            client.reset_mock()
            publish(client, directory, identity, commit, False)
            self.assertTrue(all(call.args[0] == 'GET' for call in client.api.call_args_list))
            assets[0]['digest'] = 'incorrect'
            with self.assertRaisesRegex(ValueError, 'differs'):
                publish(client, directory, identity, commit, True)
            client.upload.assert_not_called()
