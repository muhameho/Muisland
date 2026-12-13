#!/usr/bin/env bash
# Runs only inside a fresh test DBus session; uses no real accounts.
set -euo pipefail
mkdir -p "${XDG_CACHE_HOME:-$HOME/.cache}"
export XDG_DATA_HOME="$(mktemp -d)" XDG_CONFIG_HOME="$(mktemp -d)"
trap 'rm -rf -- "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"' EXIT
printf 'muisland-disposable-test-keyring' | gnome-keyring-daemon --unlock --components=secrets
PYTHONPATH=linux python3 - <<'PY'
import backend, pathlib
first = backend.Service(network=False)
first.handle('settings', {'theme': 2})
second = backend.Service(network=False)
assert second.settings['theme'] == 2
assert len(first.vault.key) == 32
assert first.vault.key == second.vault.key
assert b'"theme"' not in (first.vault.root/'settings.bin').read_bytes()
print('Real Secret Service encryption and restart: OK')
from test_cloud_sync import Server
server = Server()
first.network = True
first.settings['codex'] = [{'slot':1, 'name':'Keyring fixture', 'sync_id':'a'*32, 'identity':'invented-codex', 'draft':False}]
first.vault.write_json('codex/account-1.bin', {'tokens':{'account_id':'invented-codex','access_token':'invented-token'}})
first.persist()
first.cloud.transport = server
first.handle('member_login', {'email':'fixture@example.com','password':'fixture-password'})
restored = backend.Service(network=False)
assert restored.cloud.session['uid'] == server.uid
assert restored.settings['codex'][0]['identity'] == 'invented-codex'
assert restored.vault.key == first.vault.key
assert b'invented-token' not in (restored.vault.root/'codex/account-1.bin').read_bytes()
assert b'invented-refresh' not in (restored.cloud.local.root/'member.bin').read_bytes()
restored.handle('member_signout')
assert restored.settings['theme'] == 2
assert restored.settings['codex'][0]['name'] == 'Keyring fixture'
print('Real Secret Service cloud profile and sign-out restore: OK')
PY
