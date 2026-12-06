#!/usr/bin/env python3
# SPDX-License-Identifier: CPAL-1.0
# Copyright (c) 2026 Lindsay Harvey VK2AMV
#
# The contents of this file are subject to the Common Public Attribution
# License Version 1.0 (the "License"); you may not use this file except in
# compliance with the License. You may obtain a copy of the License at
# https://opensource.org/license/cpal-1-0 or in the LICENSE file distributed
# with RedDV. The License is based on the Mozilla Public License Version 1.1
# but Sections 14 and 15 have been added to cover use of software over a
# computer network and provide for limited attribution for the Original
# Developer. In addition, Exhibit A has been modified to be consistent with
# Exhibit B.
#
# Software distributed under the License is distributed on an "AS IS" basis,
# WITHOUT WARRANTY OF ANY KIND, either express or implied. See the License
# for the specific language governing rights and limitations under the
# License.
#
# The Original Code is RedDV. The Original Developer is the Initial
# Developer. The Initial Developer of the Original Code is Lindsay Harvey
# VK2AMV. All portions of the code written by Lindsay Harvey VK2AMV are
# Copyright (c) 2026. All Rights Reserved.
# Contributor(s): none.
#
# Attribution (Exhibit B): Based on RedDV by Lindsay Harvey VK2AMV,
# https://reddv.harveylabs.net. It must be shown as the License requires.

"""The Forgejo release for a tag, through the Forgejo API (no Node needed).

    ci/forgejo-release.py create TAG TITLE NOTES_FILE PRERELEASE   prints the release id
    ci/forgejo-release.py attach ID FILE...
    ci/forgejo-release.py publish ID

create makes a draft release for TAG, or finds the existing one (a re-run).
attach uploads files, replacing any of the same name, so re-runs are safe; a
"~" in a name becomes "." (as GitHub does). publish downloads every attached
file, attaches SHA256SUMS of them, and publishes the draft.

Environment: FORGEJO_API (e.g. https://forgejo.example.net/api/v1),
FORGEJO_REPO (owner/name), FORGEJO_TOKEN (in a workflow: forgejo.token).
"""

import hashlib
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
import uuid

API = os.environ.get('FORGEJO_API', '').rstrip('/')
REPO = os.environ.get('FORGEJO_REPO', '')
TOKEN = os.environ.get('FORGEJO_TOKEN', '')


def request(method, url, data=None, content_type=None):
    headers = {'Authorization': 'token ' + TOKEN, 'Accept': 'application/json'}
    if content_type:
        headers['Content-Type'] = content_type
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=600) as r:
            return r.read()
    except urllib.error.HTTPError as e:
        sys.exit(f'forgejo-release.py: {method} {url}: HTTP {e.code}: {e.read()[:500]!r}')


def api(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    out = request(method, f'{API}/repos/{REPO}{path}', data, 'application/json' if data else None)
    return json.loads(out) if out.strip() else None


def asset_name(path):
    return os.path.basename(path).replace('~', '.')


def create(tag, title, notes_file, prerelease):
    page = 1
    while True:
        releases = api('GET', f'/releases?limit=50&page={page}')
        for r in releases:
            if r['tag_name'] == tag:
                print(f'forgejo-release.py: release for {tag} exists (id {r["id"]})', file=sys.stderr)
                print(r['id'])
                return
        if len(releases) < 50:
            break
        page += 1
    with open(notes_file, encoding='utf-8') as f:
        notes = f.read()
    r = api('POST', '/releases', {'tag_name': tag, 'name': title, 'body': notes,
                                  'draft': True, 'prerelease': prerelease == 'true'})
    print(f'forgejo-release.py: created draft release {r["id"]} for {tag}', file=sys.stderr)
    print(r['id'])


def upload(rid, name, content):
    for a in api('GET', f'/releases/{rid}/assets') or []:
        if a['name'] == name:
            api('DELETE', f'/releases/{rid}/assets/{a["id"]}')
    boundary = uuid.uuid4().hex
    body = (f'--{boundary}\r\nContent-Disposition: form-data; name="attachment"; filename="{name}"\r\n'
            'Content-Type: application/octet-stream\r\n\r\n').encode() + content + f'\r\n--{boundary}--\r\n'.encode()
    request('POST', f'{API}/repos/{REPO}/releases/{rid}/assets?name={urllib.parse.quote(name, safe="")}',
            body, f'multipart/form-data; boundary={boundary}')
    print(f'forgejo-release.py: attached {name}', file=sys.stderr)


def attach(rid, files):
    for path in files:
        with open(path, 'rb') as f:
            upload(rid, asset_name(path), f.read())


def publish(rid):
    sums = []
    for a in sorted(api('GET', f'/releases/{rid}/assets') or [], key=lambda a: a['name']):
        if a['name'] == 'SHA256SUMS':
            continue
        content = request('GET', a['browser_download_url'])
        if len(content) != a['size']:
            sys.exit(f'forgejo-release.py: {a["name"]}: downloaded {len(content)} bytes, expected {a["size"]}')
        sums.append(f'{hashlib.sha256(content).hexdigest()}  {a["name"]}\n')
    if not sums:
        sys.exit('forgejo-release.py: the release has no files')
    text = ''.join(sums)
    sys.stdout.write(text)
    upload(rid, 'SHA256SUMS', text.encode())
    r = api('PATCH', f'/releases/{rid}', {'draft': False})
    print(f'forgejo-release.py: published {r["html_url"]}', file=sys.stderr)


def main(argv):
    if not (API and REPO and TOKEN):
        sys.exit('forgejo-release.py: FORGEJO_API, FORGEJO_REPO and FORGEJO_TOKEN must be set')
    cmd, args = (argv[0], argv[1:]) if argv else ('', [])
    if cmd == 'create' and len(args) == 4:
        create(*args)
    elif cmd == 'attach' and len(args) >= 2:
        attach(args[0], args[1:])
    elif cmd == 'publish' and len(args) == 1:
        publish(args[0])
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
