"""Cloud accounts and platform conversion, using invented credentials only."""
import base64
import copy
import hashlib
import json
import os
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch
import backend
import cloud_sync as cloud
import cloud_portable as portable


class Server:
    def __init__(self):
        self.documents = {}
        self.uid = "invented-user-000001"
        self.verified = True
        self.auth_requests = []

    def __call__(self, host, path, body=None, **kwargs):
        if host == "identitytoolkit.googleapis.com":
            self.auth_requests.append((path, copy.deepcopy(body)))
            if "lookup" in path:
                return {"users": [{"localId": self.uid, "emailVerified": self.verified}]}
            if "sendOobCode" in path:
                return {}
            return dict(localId=self.uid, idToken="invented-access", refreshToken="invented-refresh", expiresIn="3600")
        if host == "securetoken.googleapis.com":
            return dict(user_id=self.uid, id_token="new-invented-access", refresh_token="new-invented-refresh", expires_in="3600")
        key = path.split("/documents/", 1)[1]
        if body is None:
            return copy.deepcopy(self.documents.get(key))
        if "/chunks/" not in key:
            previous = self.documents.get(key, {}).get("fields", {}).get("revision", {}).get("integerValue", "0")
            if int(body["fields"]["revision"]["integerValue"]) != int(previous) + 1:
                raise ValueError("concurrent write rejected")
        self.documents[key] = copy.deepcopy(body)
        return copy.deepcopy(body)


class CloudTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.server = Server()
        self.patches = [patch.object(backend, "claude_processes", return_value=[]),
                        patch.object(backend, "cli_sessions", return_value=[]),
                        patch.object(backend.Service, "current", return_value=None)]
        for p in self.patches:
            p.start()

    def tearDown(self):
        for p in reversed(self.patches):
            p.stop()
        self.temp.cleanup()

    def service(self, name):
        vault = backend.Vault(self.root / name, b"x" * 32)
        s = backend.Service(vault=vault)
        s.cloud.transport = self.server
        return s

    def sign_in(self, service, **extra):
        return service.handle("member_login", dict(email="someone@example.com", password="fixture-password", **extra))

    def saved_codex(self, s, label="Work"):
        s.settings["codex"] = [dict(slot=1, name=label, sync_id="a" * 32, identity="codex-example", draft=False)]
        s.vault.write_json(s.snapshot_name("codex", 1), {"tokens": {"account_id": "codex-example", "access_token": "invented-provider-token"}})
        s.persist()

    def test_two_devices_restore_signins_keep_originals_and_hide_secrets(self):
        first = self.service("first")
        self.saved_codex(first)
        original = (first.vault.root / "codex/account-1.bin").read_bytes()
        self.sign_in(first)
        second = self.service("second")
        self.sign_in(second)
        self.assertEqual(second.vault.read_json("codex/account-1.bin")["tokens"]["account_id"], "codex-example")
        self.assertEqual(second.settings["codex"][0]["name"], "Work")
        public = json.dumps(second.state())
        for secret in ("invented-provider-token", "invented-refresh", "invented-access", "fixture-password"):
            self.assertNotIn(secret, public)
            self.assertNotIn(secret, json.dumps(self.server.documents))
        second.handle("member_signout")
        self.assertEqual(second.settings["codex"], [])
        self.assertEqual((first.cloud.local.root / "codex/account-1.bin").read_bytes(), original)
        first.handle("member_signout")
        self.assertEqual(first.settings["codex"][0]["name"], "Work")

    def test_signup_verification_and_auth_derivation_match_windows(self):
        s = self.service("first")
        self.server.verified = False
        with self.assertRaisesRegex(ValueError, "Confirm your email"):
            s.handle("member_register", dict(email="someone@example.com", password="12345678"))
        self.assertIsNone(s.cloud.session)
        request = self.server.auth_requests[0][1]
        self.assertEqual(request["password"], cloud.derive("12345678", f"MuIsland auth v1/{cloud.PROJECT}/someone@example.com").hex())
        self.assertNotEqual(request["password"], "12345678")
        self.assertIn("sendOobCode", self.server.auth_requests[-1][0])
        with self.assertRaises(ValueError):
            s.handle("member_login", dict(email="someone@example.com", password="1234567"))

    def test_same_labels_do_not_merge_different_provider_identities(self):
        first = self.service("first")
        self.saved_codex(first)
        self.sign_in(first)
        second = self.service("second")
        self.saved_codex(second)
        second.settings["codex"][0].update(sync_id="b" * 32, identity="other-codex")
        second.vault.write_json("codex/account-1.bin", {"tokens": {"account_id": "other-codex"}})
        second.persist()
        self.sign_in(second)
        self.assertEqual(len(second.settings["codex"]), 2)
        self.assertEqual({second.vault.read_json(second.snapshot_name("codex", a["slot"]))["tokens"]["account_id"] for a in second.settings["codex"]}, {"codex-example", "other-codex"})

    def test_conflict_is_explicit_and_remote_deletion_keeps_saved_signins(self):
        first, second = self.service("first"), self.service("second")
        self.saved_codex(first)
        self.sign_in(first)
        self.sign_in(second)
        first.settings["codex"][0]["name"] = "First edit"
        first.handle("member_sync")
        second.settings["codex"][0]["name"] = "Second edit"
        with self.assertRaisesRegex(ValueError, "Both devices changed"):
            second.handle("member_sync")
        self.assertEqual(second.settings["codex"][0]["name"], "Second edit")
        second.handle("member_sync", {"mode": "cloud"})
        self.assertEqual(second.settings["codex"][0]["name"], "First edit")
        remote = cloud.snapshot(second.settings)
        remote["codex"] = []
        with self.assertRaisesRegex(ValueError, "linked accounts"):
            second.cloud._apply(remote)
        self.assertTrue(second.vault.exists("codex/account-1.bin"))

    def test_disabling_sync_never_uploads_provider_credentials(self):
        s = self.service("first")
        self.saved_codex(s)
        s.settings["cloud_sessions"] = False
        self.sign_in(s)
        self.assertFalse(any(k.startswith("sessions/") for k in self.server.documents))
        self.assertTrue(s.vault.exists("codex/account-1.bin"))

    def test_remembered_session_reopens_same_profile(self):
        first = self.service("first")
        self.saved_codex(first)
        self.sign_in(first)
        restored = backend.Service(vault=backend.Vault(self.root / "first", b"x" * 32))
        self.assertEqual(restored.cloud.public()["email"], "someone@example.com")
        self.assertEqual(restored.settings["codex"][0]["identity"], "codex-example")
        self.assertEqual(restored.vault.root, first.vault.root)

    def test_shared_linux_and_windows_wire_fixtures(self):
        for platform in ("linux", "windows"):
            fixture = json.loads((Path(__file__).resolve().parent.parent / f"tests/fixtures/cloud-{platform}-v1.json").read_text(encoding="utf-8"))
            self.assertEqual(cloud.derive(fixture["password"], f"MuIsland auth v1/{cloud.PROJECT}/{fixture['email']}").hex(), fixture["auth"])
            server = Server()
            server.uid = fixture["uid"]
            server.documents["profiles/" + server.uid] = fixture["profile"]
            server.documents["sessions/" + server.uid] = fixture["session_header"]
            for index, part in enumerate(fixture["session_chunks"]):
                server.documents[f"sessions/{server.uid}/chunks/{index}"] = part
            s = self.service(platform)
            s.cloud.transport = server
            with patch.object(portable, "passwords", return_value=[b"destination-keyring"]):
                s.handle("member_login", dict(email=fixture["email"], password=fixture["password"]))
            self.assertEqual(s.settings["claude"][0]["name"], "شخصي")
            self.assertEqual(s.settings["codex"][0]["identity"], "invented-codex")
            profile = s.vault.read_json(s.snapshot_name("claude", s.settings["claude"][0]["slot"]))
            cache = portable.linux_decrypt(portable.unb64(profile["config"]["oauth:tokenCacheV2"]), [b"destination-keyring"])
            self.assertEqual(json.loads(cache)["access_token"], "invented-claude-token")

    def test_locked_claude_keyring_still_restores_codex_and_retains_cloud_copy(self):
        fixture = json.loads((Path(__file__).resolve().parent.parent / "tests/fixtures/cloud-windows-v1.json").read_text(encoding="utf-8"))
        self.server.uid = fixture["uid"]
        self.server.documents["profiles/" + self.server.uid] = fixture["profile"]
        self.server.documents["sessions/" + self.server.uid] = fixture["session_header"]
        for index, part in enumerate(fixture["session_chunks"]):
            self.server.documents[f"sessions/{self.server.uid}/chunks/{index}"] = part
        s = self.service("locked-keyring")
        with patch.object(portable, "passwords", return_value=[]):
            state = s.handle("member_login", dict(email=fixture["email"], password=fixture["password"]))
        self.assertIn("keyring", state["member"]["message"])
        self.assertIsNotNone(s.cloud.session)
        self.assertTrue(s.vault.exists(s.snapshot_name("codex", s.settings["codex"][0]["slot"])))
        self.assertFalse(s.vault.exists(s.snapshot_name("claude", s.settings["claude"][0]["slot"])))
        _, rows = s.cloud._session_payload(s.cloud._document("sessions"))
        self.assertEqual({r["provider"] for r in rows}, {"claude", "codex"})


class PortableTests(unittest.TestCase):
    def cookie_value(self, data):
        # sqlite3.Connection.deserialize is unavailable on Python 3.10,
        # which remains the supported Ubuntu 22.04 runtime.
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "Cookies"
            path.write_bytes(data)
            with closing(sqlite3.connect(path)) as db:
                return db.execute("SELECT encrypted_value FROM cookies").fetchone()[0]

    def profile(self, root, password):
        cache = json.dumps({"access_token": "invented-claude-token"}).encode()
        host = ".claude.ai"
        cookie = hashlib.sha256(host.encode()).digest() + b"invented-session"
        path = Path(root) / "cookies.sqlite"
        with closing(sqlite3.connect(path)) as db:
            db.execute("CREATE TABLE cookies(host_key TEXT, name TEXT, encrypted_value BLOB)")
            db.execute("INSERT INTO cookies VALUES(?,?,?)", (host, "sessionKey", portable.linux_encrypt(cookie, password)))
            db.commit()
        profile = {"config": {"lastKnownAccountUuid": "invented-account", "oauth:tokenCacheV2": portable.b64(portable.linux_encrypt(cache, password))},
                   "files": {"Network/Cookies": portable.b64(path.read_bytes()), "Local State": portable.b64(b'{"os_crypt":{}}')}}
        return profile, cache, cookie

    def test_linux_windows_linux_reencrypts_cache_and_cookies(self):
        with tempfile.TemporaryDirectory() as root:
            profile, cache, cookie = self.profile(root, b"source-keyring")
            cli = {"oauthAccount": {"accountUuid": "invented-account"}, "claudeAiOauth": {"accessToken": "invented-cli-token"}}
            row = portable.export_claude(profile, cli, available=[b"source-keyring"])
            files = {entry["path"]: portable.unb64(entry["data"]) for entry in row["files"]}
            windows_config = json.loads(files["auth.json"])
            self.assertEqual(portable.windows_decrypt(portable.unb64(windows_config["oauth:tokenCacheV2"]), portable.unb64(row["key"])), cache)
            encrypted = self.cookie_value(files["Network/Cookies"])
            self.assertEqual(portable.windows_decrypt(encrypted, portable.unb64(row["key"])), cookie)
            restored, restored_cli = portable.import_claude(row, available=[b"destination-keyring"])
            self.assertEqual(restored_cli, cli)
            self.assertEqual(portable.linux_decrypt(portable.unb64(restored["config"]["oauth:tokenCacheV2"]), [b"destination-keyring"]), cache)
            encrypted = self.cookie_value(portable.unb64(restored["files"]["Network/Cookies"]))
            self.assertEqual(portable.linux_decrypt(encrypted, [b"destination-keyring"]), cookie)
            self.assertNotEqual(restored["config"]["oauth:tokenCacheV2"], profile["config"]["oauth:tokenCacheV2"])

    def test_paths_keys_and_corruption_fail_without_replacing_profiles(self):
        for path in ("../auth.json", "Network/../../auth.json", "/Cookies", "Network\\Cookies", "Network/NUL", "Network/a:stream", "auth.json/child", "config.json"):
            self.assertFalse(portable.valid_path(path), path)
        self.assertTrue(portable.valid_path("Local Storage/leveldb/000001.log"))
        with tempfile.TemporaryDirectory() as root:
            profile, _, _ = self.profile(root, b"source-keyring")
            original = copy.deepcopy(profile)
            row = portable.export_claude(profile, available=[b"source-keyring"])
            with self.assertRaises(ValueError):
                portable.import_claude(row, available=[])
            row["key"] = portable.b64(b"wrong-key" * 4)
            with self.assertRaises(Exception):
                portable.import_claude(row, available=[b"destination-keyring"])
            self.assertEqual(profile, original)


if __name__ == "__main__":
    unittest.main()
