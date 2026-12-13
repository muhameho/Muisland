"""Regenerate invented Linux-to-Windows interoperability fixtures."""
import json, sys, tempfile
from pathlib import Path
root = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(root / "linux"))
import cloud_sync as cloud
import cloud_portable as portable
from test_cloud_sync import PortableTests

email, password, uid = "fixture@example.com", "fixture-password", "example-user-0001"
key = cloud.derive(password, f"MuIsland vault v1/{cloud.PROJECT}/{uid}")
catalog = dict(version=1, claude=[dict(id="a" * 32, name="شخصي")], codex=[dict(id="b" * 32, name="Work")], theme=4, language=1, circle=True, numbers=True, metric=0, reduced_motion=False)
with tempfile.TemporaryDirectory() as temp:
    profile, _, _ = PortableTests().profile(temp, b"fixture-keyring")
    row = dict(id="a" * 32, provider="claude", **portable.export_claude(profile, {"oauthAccount": {"accountUuid": "invented-account"}, "claudeAiOauth": {"accessToken": "invented-cli-token"}}, available=[b"fixture-keyring"]))
    sessions = dict(version=1, revision=1, uid=uid, accounts=[row, dict(id="b" * 32, provider="codex", auth=portable.b64(cloud.encode({"tokens": {"account_id": "invented-codex", "access_token": "invented-token"}})))])
    encoded = portable.b64(cloud.seal(key, cloud.encode(sessions)))
    fixture = dict(email=email, password=password, uid=uid, auth=cloud.derive(password, f"MuIsland auth v1/{cloud.PROJECT}/{email}").hex(), key=portable.b64(key), catalog=catalog,
                   profile={"fields": {"revision": {"integerValue": "1"}, "payload": {"stringValue": cloud.seal(key, cloud.encode(dict(revision=1, uid=uid, catalog=catalog))).hex()}}},
                   session_header={"fields": {"revision": {"integerValue": "1"}, "parts": {"integerValue": "1"}}},
                   session_chunks=[{"fields": {"index": {"integerValue": "0"}, "data": {"stringValue": encoded}}}])
    destination = root / "tests/fixtures/cloud-linux-v1.json"
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(json.dumps(fixture, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(destination)
