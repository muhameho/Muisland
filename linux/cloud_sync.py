"""MuIsland account protocol, shared with the Windows client's cloud format."""
import base64
import copy
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import time
import urllib.error
import urllib.parse
import urllib.request
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
import cloud_portable as portable
import browser_sessions

PROJECT = "muisland-3ddb8"
API_KEY = "AIzaSyBsNgRnq_E9QUgLdrMzxOsl_5hVf34Mx00"
CONFLICT = "Both devices changed. Choose which list and appearance to keep."
LOCAL = "Could not open the local profile. Original accounts were kept."
INVALID = "Could not verify the encrypted profile."
CHUNK = 120000
BACKUP_MAGIC = b"MUISLAND-LINUX-BACKUP-1\n"
BACKUP_LIMIT = 16 * 1024 * 1024


def encode(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def derive(password, salt):
    return hashlib.pbkdf2_hmac("sha256", password.encode(), salt.encode(), 600000, 32)


def seal(key, plain):
    nonce = secrets.token_bytes(12)
    body = AESGCM(key).encrypt(nonce, plain, None)
    return nonce + body[-16:] + body[:-16]


def unseal(key, body):
    if not 28 < len(body) <= 16 * 1024 * 1024:
        raise ValueError(INVALID)
    try:
        return AESGCM(key).decrypt(body[:12], body[28:] + body[12:28], None)
    except Exception:
        raise ValueError(INVALID) from None


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def request(host, path, body=None, token="", form=False):
    if host not in ("identitytoolkit.googleapis.com", "securetoken.googleapis.com", "firestore.googleapis.com"):
        raise ValueError(INVALID)
    data = urllib.parse.urlencode(body).encode() if form else encode(body) if body is not None else None
    headers = {"Content-Type": "application/x-www-form-urlencoded" if form else "application/json", "Accept": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    method = "PATCH" if host == "firestore.googleapis.com" and body is not None else "POST" if data is not None else "GET"
    req = urllib.request.Request("https://" + host + path, data=data, headers=headers, method=method)
    try:
        with urllib.request.build_opener(NoRedirect()).open(req, timeout=15) as response:
            content = response.read(256 * 1024 + 1)
            if len(content) > 256 * 1024:
                raise ValueError(INVALID)
            return json.loads(content) if content else None
    except urllib.error.HTTPError as error:
        if error.code == 404 and method == "GET":
            return None
        if error.code == 429:
            raise ValueError("Too many attempts. Try again later.") from None
        if error.code == 412 and "/chunks/browser_" in path:
            raise ValueError(browser_sessions.CONFLICT) from None
        if host == "identitytoolkit.googleapis.com":
            raise ValueError("Check your email, password and email confirmation.") from None
        if error.code in (403, 409):
            raise ValueError("Sync was rejected. Check account access, Firestore rules, or sync again.") from None
        raise ValueError("Sync unavailable. Your local changes are safe.") from None
    except (OSError, urllib.error.URLError, ValueError) as error:
        if isinstance(error, ValueError) and str(error) == INVALID:
            raise
        raise ValueError("Sync unavailable. Your local changes are safe.") from None


def valid_id(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-fA-F]{32}", value) is not None


def prepare(settings):
    for provider in ("claude", "codex"):
        for row in settings[provider]:
            if not valid_id(row.get("sync_id")):
                row["sync_id"] = secrets.token_hex(16)


def snapshot(settings):
    language = settings["language"]
    if language == "auto":
        language = next((os.environ[k] for k in ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG") if os.environ.get(k)), "en")
    return dict(version=1, **{p: [{"id": a["sync_id"], "name": a["name"]} for a in settings[p] if not a.get("draft")] for p in ("claude", "codex")},
                theme=settings["theme"], language=1 if language.lower().startswith("ar") else 0,
                circle=settings["circle"], numbers=settings["circle_numbers"],
                metric={"session": 0, "weekly": 1, "max": 2}[settings["circle_metric"]], reduced_motion=settings["reduced_motion"])


class Cloud:
    def backup(self, action, data):
        """Offline password-protected backup; never exports the MuIsland session."""
        if self.s.preview:
            raise ValueError("Account backup is available outside preview mode")
        with self.s.lock:
            if self.s.busy:
                raise ValueError("Wait for the current action")
            self.s.busy = True
        try:
            password = data.get("password", "")
            if not isinstance(password, str) or not 8 <= len(password) <= 1024:
                raise ValueError("Use at least 8 characters.")
            path = Path(data["path"])
            if action == "backup_export":
                rows, available = [], None
                for p in ("claude", "codex"):
                    for account in self.s.settings[p]:
                        if account.get("draft") or not self._saved(p, account["slot"]):
                            continue
                        row = dict(provider=p, name=account["name"])
                        slot = account["slot"]
                        if p == "codex":
                            row["auth"] = self.s.vault.read_json(self.s.snapshot_name(p, slot))
                        else:
                            if available is None:
                                available = portable.passwords()
                            cli = self.s.vault.read_json(self.s.cli_name(slot)) if self.s.vault.exists(self.s.cli_name(slot)) else None
                            profile = self.s.vault.read_json(self.s.snapshot_name(p, slot)) if self.s.vault.exists(self.s.snapshot_name(p, slot)) else {"config": {"lastKnownAccountUuid": (cli or {}).get("oauthAccount", {}).get("accountUuid")}, "files": {}}
                            row.update(portable.export_claude(profile, cli, available=available))
                        rows.append(row)
                if not rows:
                    raise ValueError("No saved accounts were found on this computer.")
                plain = encode(dict(version=1, accounts=rows))
                if len(plain) > BACKUP_LIMIT - 1024:
                    raise ValueError("Saved sign-ins are too large to back up.")
                salt, nonce = secrets.token_bytes(32), secrets.token_bytes(12)
                header = BACKUP_MAGIC + salt + nonce
                key = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, 600000, 32)
                encrypted = header + AESGCM(key).encrypt(nonce, plain, header)
                # Exclusive create: existing backups are never overwritten.
                fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                try:
                    with os.fdopen(fd, "wb") as file:
                        file.write(encrypted)
                        file.flush()
                        os.fsync(file.fileno())
                except Exception:
                    path.unlink(missing_ok=True)
                    raise
            else:
                with path.open("rb") as file:
                    encrypted = file.read(BACKUP_LIMIT + 1)
                size = len(BACKUP_MAGIC)
                if not encrypted.startswith(BACKUP_MAGIC) or not size + 60 <= len(encrypted) <= BACKUP_LIMIT:
                    raise ValueError("Unsupported or damaged MuIsland Linux backup.")
                salt, nonce = encrypted[size:size + 32], encrypted[size + 32:size + 44]
                header = encrypted[:size + 44]
                key = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, 600000, 32)
                try:
                    body = json.loads(AESGCM(key).decrypt(nonce, encrypted[size + 44:], header))
                except Exception:
                    raise ValueError("Wrong password or damaged backup file.") from None
                self._restore_backup(body)
        finally:
            self.s.busy = False
        return self.s.state()

    def _restore_backup(self, body):
        from backend import codex_identity
        if not isinstance(body, dict) or body.get("version") != 1 or not isinstance(body.get("accounts"), list) or not 1 <= len(body["accounts"]) <= 128:
            raise ValueError(INVALID)
        settings = copy.deepcopy(self.s.settings)
        pending, seen, available = {}, set(), None
        for row in body["accounts"]:
            if not isinstance(row, dict) or row.get("provider") not in ("claude", "codex") or not isinstance(row.get("name"), str) or not 1 <= len(row["name"].strip()) <= 32 or any(ord(c) < 32 for c in row["name"]):
                raise ValueError(INVALID)
            p = row["provider"]
            if p == "codex":
                profile, cli = row.get("auth"), None
                identity = codex_identity(profile)
            else:
                if available is None:
                    available = portable.passwords()
                profile, cli = portable.import_claude(row, available=available)
                identity = profile["config"]["lastKnownAccountUuid"]
            if (p, identity) in seen:
                raise ValueError(INVALID)
            seen.add((p, identity))
            if any(a.get("identity") == identity for a in settings[p]):
                continue
            used = {a["slot"] for a in settings[p]}
            slot = next((i for i in range(1, 65) if i not in used and not self.s.vault.exists(self.s.snapshot_name(p, i)) and (p != "claude" or not self.s.vault.exists(self.s.cli_name(i)))), None)
            if slot is None:
                raise ValueError("No free account slots. Import was cancelled.")
            settings[p].append(dict(slot=slot, name=row["name"].strip(), identity=identity, sync_id=secrets.token_hex(16), usage=None, draft=False))
            pending[self.s.snapshot_name(p, slot)] = profile
            if cli is not None:
                pending[self.s.cli_name(slot)] = cli
        # Validate and convert everything before adding files; settings commit last.
        written = []
        try:
            for name, value in pending.items():
                written.append(name)
                self.s.vault.write_json(name, value)
            self.s.vault.write_json("settings.bin", settings)
        except Exception:
            for name in written:
                (self.s.vault.root / name).unlink(missing_ok=True)
            raise
        self.s.settings = settings
        self.s.errors.clear()
        self.s.next_poll.clear()
        self.next = 0

    def __init__(self, service, defaults, transport=request):
        self.s = service
        self.defaults = copy.deepcopy(defaults)
        self.local = service.vault
        self.transport = transport
        self.session = None
        self.message = ""
        self.next = time.monotonic() + 5
        self.remote_at = 0
        if not service.preview and self.local.exists("member.bin"):
            session = self.local.read_json("member.bin")
            self._validate_session(session)
            vault = self._vault(session)
            settings = copy.deepcopy(self.defaults)
            if vault.exists("settings.bin"):
                settings.update(vault.read_json("settings.bin"))
            self.session = session
            service.vault, service.settings = vault, settings

    def public(self):
        return {"email": self.session["email"] if self.session else None, "message": self.message, "sync_signins": self.s.settings.get("cloud_sessions", True), "sync_browsers": self.s.settings.get("cloud_browser_sessions", True), "conflict": self.message in (CONFLICT, browser_sessions.CONFLICT)}

    def _validate_session(self, session):
        if session.get("project") != PROJECT or not re.fullmatch(r"[A-Za-z0-9_-]{16,128}", session.get("uid", "")) or len(portable.unb64(session.get("key"))) != 32:
            raise ValueError(LOCAL)

    def _vault(self, session):
        self._validate_session(session)
        return type(self.local)(self.local.root / "users" / PROJECT / session["uid"].encode().hex(), self.local.key)

    def _auth(self, method, body):
        return self.transport("identitytoolkit.googleapis.com", f"/v1/accounts:{method}?key={API_KEY}", body)

    def _remember(self):
        self.local.write_json("member.bin", self.session)

    def _renew(self):
        if self.session.get("expires", 0) <= time.time() + 90:
            result = self.transport("securetoken.googleapis.com", "/v1/token?key=" + API_KEY,
                                    {"grant_type": "refresh_token", "refresh_token": self.session["refresh"]}, form=True)
            if result.get("user_id") != self.session["uid"]:
                raise ValueError(INVALID)
            self.session.update(access=result["id_token"], refresh=result["refresh_token"], expires=time.time() + min(int(result["expires_in"]), 86400))
            self._remember()

    def _document(self, collection, body=None, tail=""):
        return self.transport("firestore.googleapis.com", f"/v1/projects/{PROJECT}/databases/(default)/documents/{collection}/{self.session['uid']}{tail}", body, token=self.session["access"])

    def _read_record(self, row):
        if row is None:
            return 0, None
        try:
            fields = row["fields"]
            revision = int(fields["revision"]["integerValue"])
            plain = json.loads(unseal(portable.unb64(self.session["key"]), bytes.fromhex(fields["payload"]["stringValue"])))
            if plain["uid"] != self.session["uid"] or plain["revision"] != revision or revision <= 0:
                raise ValueError(INVALID)
            return revision, plain["catalog"]
        except (KeyError, TypeError, ValueError):
            raise ValueError(INVALID) from None

    def _record(self, revision, catalog):
        payload = dict(uid=self.session["uid"], revision=revision, catalog=catalog)
        return {"fields": {"revision": {"integerValue": str(revision)}, "payload": {"stringValue": seal(portable.unb64(self.session["key"]), encode(payload)).hex()}}}

    def _apply(self, catalog):
        if not isinstance(catalog, dict) or catalog.get("version") != 1:
            raise ValueError(INVALID)
        settings = copy.deepcopy(self.s.settings)
        for provider in ("claude", "codex"):
            rows, old, new = catalog.get(provider), settings[provider], []
            if not isinstance(rows, list) or len(rows) > 64:
                raise ValueError(INVALID)
            for row in rows:
                if not isinstance(row, dict) or not valid_id(row.get("id")) or any(a["sync_id"] == row["id"] for a in new):
                    raise ValueError(INVALID)
                name = row.get("name")
                if not isinstance(name, str) or not 1 <= len(name) <= 32 or name != name.strip() or any(ord(c) < 32 for c in name):
                    raise ValueError(INVALID)
                existing = next((a for a in old if a.get("sync_id") == row["id"]), None)
                if existing:
                    account = copy.deepcopy(existing)
                else:
                    reserved = {a["slot"] for a in old if any(r.get("id") == a.get("sync_id") for r in rows)} | {a["slot"] for a in new}
                    slot = next((i for i in range(1, 65) if i not in reserved and not self._saved(provider, i)), None)
                    if slot is None:
                        raise ValueError(CONFLICT)
                    account = dict(slot=slot, sync_id=row["id"], draft=False, usage=None)
                account["name"] = name
                new.append(account)
            if any(self._saved(provider, a["slot"]) and not any(b["sync_id"] == a.get("sync_id") for b in new) for a in old):
                raise ValueError("Remove missing linked accounts locally first, or keep this device.")
            settings[provider] = new
        if type(catalog.get("theme")) is not int or not 0 <= catalog["theme"] <= 10 or catalog.get("language") not in (0, 1) or catalog.get("metric") not in (0, 1, 2):
            raise ValueError(INVALID)
        for field in ("circle", "numbers", "reduced_motion"):
            if type(catalog.get(field)) is not bool:
                raise ValueError(INVALID)
        settings.update(theme=catalog["theme"], language=("en", "ar")[catalog["language"]], circle=catalog["circle"], circle_numbers=catalog["numbers"], circle_metric=("session", "weekly", "max")[catalog["metric"]], reduced_motion=catalog["reduced_motion"])
        self.s.settings = settings

    def _exchange(self, mode="auto"):
        prepare(self.s.settings)
        revision, remote = self._read_record(self._document("profiles"))
        local = snapshot(self.s.settings)
        baseline = self.s.settings.get("cloud_base")
        if local == remote:
            pass
        elif mode == "cloud" and remote is not None:
            self._apply(remote)
            local = remote
        elif mode == "device" or baseline == remote:
            row = self._document("profiles", self._record(revision + 1, local))
            if self._read_record(row) != (revision + 1, local):
                raise ValueError(INVALID)
        elif remote is not None and (baseline is None or baseline == local):
            self._apply(remote)
            local = remote
        else:
            raise ValueError(CONFLICT)
        self.s.settings["cloud_base"] = local

    def _saved(self, provider, slot, vault=None):
        vault = vault or self.s.vault
        return vault.exists(self.s.snapshot_name(provider, slot)) or (provider == "claude" and vault.exists(self.s.cli_name(slot)))

    def _seed(self, source, vault):
        for provider in ("claude", "codex"):
            for row in source[provider]:
                if row.get("draft") or not self._saved(provider, row["slot"], vault):
                    continue
                target = next((a for a in self.s.settings[provider] if a.get("sync_id") == row["sync_id"]), None)
                if target is None:
                    if len(self.s.settings[provider]) >= 64:
                        raise ValueError(CONFLICT)
                    slot = next((i for i in range(1, 65) if not any(a["slot"] == i for a in self.s.settings[provider]) and not self._saved(provider, i)), None)
                    if slot is None:
                        raise ValueError(CONFLICT)
                    target = dict(copy.deepcopy(row), slot=slot)
                    self.s.settings[provider].append(target)
                for old, new in [(self.s.snapshot_name(provider, row["slot"]), self.s.snapshot_name(provider, target["slot"]))] + ([(self.s.cli_name(row["slot"]), self.s.cli_name(target["slot"]))] if provider == "claude" else []):
                    if vault.exists(old) and not self.s.vault.exists(new):
                        self.s.vault.write(new, vault.read(old))

        # Browser-only cards can have a valid website session without any
        # saved Desktop/Terminal credentials. Keep those during MuIsland login.
        for provider in ("claude", "codex"):
            for row in source[provider]:
                if row.get("draft") or not valid_id(row.get("sync_id")):
                    continue
                target = next((a for a in self.s.settings[provider] if a.get("sync_id") == row["sync_id"]), None)
                if not target:
                    continue
                browser_sessions.capture_open(vault, provider, row["sync_id"])
                saved_browser = browser_sessions.read(vault, provider, row["sync_id"])
                if saved_browser and not browser_sessions.read(self.s.vault, provider, target["sync_id"]):
                    saved_browser.update(base="", pending=True)
                    self.s.vault.write_json(browser_sessions.name(provider, target["sync_id"]), saved_browser)

    def _session_payload(self, header):
        if header is None:
            return 0, []
        try:
            revision = int(header["fields"]["revision"]["integerValue"])
            parts = int(header["fields"]["parts"]["integerValue"])
            if not 1 <= parts <= 63 or not 1 <= revision < 1000000:
                raise ValueError(INVALID)
            pieces = []
            for index in range(parts):
                part = self._document("sessions", tail=f"/chunks/{index}")
                data = part["fields"]["data"]["stringValue"]
                if not isinstance(data, str) or not 1 <= len(data) <= CHUNK or not re.fullmatch(r"[A-Za-z0-9+/=]+", data):
                    raise ValueError(INVALID)
                pieces.append(data)
            plain = json.loads(unseal(portable.unb64(self.session["key"]), portable.unb64("".join(pieces))))
            if plain["uid"] != self.session["uid"] or plain["revision"] != revision or plain["version"] != 1 or not isinstance(plain["accounts"], list) or len(plain["accounts"]) > 128:
                raise ValueError(INVALID)
            seen = set()
            for row in plain["accounts"]:
                key = (row.get("provider"), row.get("id"))
                if key[0] not in ("claude", "codex") or not valid_id(key[1]) or key in seen:
                    raise ValueError(INVALID)
                seen.add(key)
            return revision, plain["accounts"]
        except (KeyError, TypeError, ValueError):
            raise ValueError(INVALID) from None

    def _stamp(self):
        digest = hashlib.sha256()
        for p in ("claude", "codex"):
            for a in self.s.settings[p]:
                if a.get("draft"):
                    continue
                for name in [self.s.snapshot_name(p, a["slot"])] + ([self.s.cli_name(a["slot"])] if p == "claude" else []):
                    if self.s.vault.exists(name):
                        digest.update((p + a["sync_id"] + name).encode())
                        digest.update((self.s.vault.root / name).read_bytes())
        return digest.hexdigest()

    def _sessions(self, full):
        if not self.s.settings.get("cloud_sessions", True):
            return
        stamp = self._stamp()
        if not full and stamp == self.s.settings.get("cloud_sessions_stamp"):
            return
        revision, remote = self._session_payload(self._document("sessions"))
        rows = {(r["provider"], r["id"]): r for r in remote}
        available = None
        notices = []
        for p in ("claude", "codex"):
            for account in self.s.settings[p]:
                if account.get("draft"):
                    continue
                key = (p, account["sync_id"])
                slot = account["slot"]
                if not self._saved(p, slot) and key in rows:
                    row = rows[key]
                    try:
                        if p == "codex":
                            auth = json.loads(portable.unb64(row["auth"]))
                            from backend import codex_identity
                            identity = codex_identity(auth)
                            self.s.vault.write_json(self.s.snapshot_name(p, slot), auth)
                            account["identity"] = identity
                        else:
                            if available is None:
                                available = portable.passwords()
                            profile, cli = portable.import_claude(row, available=available)
                            self.s.vault.write_json(self.s.snapshot_name(p, slot), profile)
                            if cli:
                                self.s.vault.write_json(self.s.cli_name(slot), cli)
                            account["identity"] = profile["config"]["lastKnownAccountUuid"]
                    except Exception as error:
                        notices.append(str(error) if isinstance(error, ValueError) else portable.ERROR)
        local_rows = {}
        for p in ("claude", "codex"):
            for account in self.s.settings[p]:
                if account.get("draft") or not self._saved(p, account["slot"]):
                    continue
                slot = account["slot"]
                row = dict(id=account["sync_id"], provider=p)
                if p == "codex":
                    row["auth"] = portable.b64(self.s.vault.read(self.s.snapshot_name(p, slot)))
                else:
                    cli = self.s.vault.read_json(self.s.cli_name(slot)) if self.s.vault.exists(self.s.cli_name(slot)) else None
                    profile = self.s.vault.read_json(self.s.snapshot_name(p, slot)) if self.s.vault.exists(self.s.snapshot_name(p, slot)) else {"config": {"lastKnownAccountUuid": (cli or {}).get("oauthAccount", {}).get("accountUuid")}, "files": {}}
                    if available is None:
                        available = portable.passwords()
                    try:
                        row.update(portable.export_claude(profile, cli, available=available))
                    except Exception as error:
                        notices.append(str(error) if isinstance(error, ValueError) else portable.ERROR)
                        continue
                local_rows[(p, account["sync_id"])] = row
        if local_rows and (not remote or self._stamp() != self.s.settings.get("cloud_sessions_stamp")):
            # Preserve remote sign-ins this device cannot currently restore.
            rows.update(local_rows)
            body = dict(version=1, revision=revision + 1, uid=self.session["uid"], accounts=list(rows.values()))
            encoded = portable.b64(seal(portable.unb64(self.session["key"]), encode(body)))
            if len(encoded) > CHUNK * 63:
                raise ValueError("Saved sign-ins are too large to sync.")
            chunks = [encoded[i:i + CHUNK] for i in range(0, len(encoded), CHUNK)]
            for i, part in enumerate(chunks):
                self._document("sessions", {"fields": {"index": {"integerValue": str(i)}, "data": {"stringValue": part}}}, f"/chunks/{i}")
            self._document("sessions", {"fields": {"revision": {"integerValue": str(revision + 1)}, "parts": {"integerValue": str(len(chunks))}}})
            revision += 1
        self.s.settings["cloud_sessions_rev"] = revision
        if notices:
            raise ValueError(notices[0])
        self.s.settings["cloud_sessions_stamp"] = self._stamp()

    def _browser_rows(self):
        for provider in ("claude", "codex"):
            for account in self.s.settings[provider]:
                if not account.get("draft") and valid_id(account.get("sync_id")):
                    yield provider, account["sync_id"]

    def _browsers_dirty(self):
        if not self.s.settings.get("cloud_browser_sessions", True):
            return False
        return any(row["snapshot"] != row.get("base") for p, identity in self._browser_rows() if (row := browser_sessions.read(self.s.vault, p, identity)))

    def _browser_sync(self, mode):
        if not self.s.settings.get("cloud_browser_sessions", True):
            return
        for provider, identity in self._browser_rows():
            browser_sessions.capture_open(self.s.vault, provider, identity)
            local = browser_sessions.read(self.s.vault, provider, identity)
            tail = f"/chunks/browser_{provider}_{identity}"
            document = self._document("sessions", tail=tail)
            remote = None
            if document:
                try:
                    data = document["fields"]["data"]["stringValue"]
                    if not isinstance(data, str) or len(data) > 120000:
                        raise ValueError(INVALID)
                    remote = json.loads(unseal(portable.unb64(self.session["key"]), portable.unb64(data)))
                    if remote.get("version") != 1 or (remote.get("uid"), remote.get("provider"), remote.get("id")) != (self.session["uid"], provider, identity):
                        raise ValueError(INVALID)
                    browser_sessions.normalize(provider, remote["cookies"])
                    if not valid_id(remote.get("snapshot")):
                        raise ValueError(INVALID)
                except (KeyError, TypeError, ValueError):
                    raise ValueError(INVALID) from None
            dirty = local and local["snapshot"] != local.get("base")
            if local and remote and local["snapshot"] == remote["snapshot"]:
                browser_sessions.acknowledge(self.s.vault, provider, identity, remote["snapshot"])
                continue
            if remote and (not local or mode == "cloud" or not dirty and remote["snapshot"] != local.get("base")):
                browser_sessions.stage(self.s.vault, provider, identity, remote, force=mode == "cloud")
                continue
            if not dirty:
                continue
            if remote and local.get("base") != remote["snapshot"] and mode != "device":
                raise ValueError(browser_sessions.CONFLICT)
            body = dict(version=1, uid=self.session["uid"], provider=provider, id=identity, snapshot=local["snapshot"], cookies=local["cookies"])
            data = portable.b64(seal(portable.unb64(self.session["key"]), encode(body)))
            if len(data) > 120000:
                raise ValueError("Browser session is too large to sync safely.")
            condition = "?currentDocument.updateTime=" + urllib.parse.quote(document["updateTime"], safe="") if document else "?currentDocument.exists=false"
            self._document("sessions", {"fields": {"index": {"integerValue": "0"}, "data": {"stringValue": data}}}, tail + condition)
            browser_sessions.acknowledge(self.s.vault, provider, identity, local["snapshot"])

    def sync(self, mode="auto", full=True):
        self._renew()
        self._exchange(mode)
        self.message = "Up to date"
        try:
            self._sessions(full)
        except Exception as error:
            self.message = str(error) if isinstance(error, ValueError) else "Saved sign-in sync unavailable. Local files were kept."
            self.next = time.monotonic() + 60
        try:
            self._browser_sync(mode)
        except Exception as error:
            self.message = str(error) if isinstance(error, ValueError) else browser_sessions.ERROR
            self.next = time.monotonic() + 60
        self.s.persist()
        self._remember()
        self.remote_at = time.monotonic()

    def login(self, data, create=False):
        email = str(data.get("email", "")).strip().lower()
        password = data.get("password", "")
        if not re.fullmatch(r"[^\s@]+@[^\s@]+\.[^\s@]+", email) or not email.isascii() or len(email) > 254:
            raise ValueError("Enter a valid email address.")
        if not isinstance(password, str) or not 8 <= len(password) or len(password.encode()) > 512:
            raise ValueError("Use at least 8 characters.")
        if self.session:
            raise ValueError("Sign out before signing in to another MuIsland account.")
        result = self._auth("signUp" if create else "signInWithPassword", dict(email=email, password=derive(password, f"MuIsland auth v1/{PROJECT}/{email}").hex(), returnSecureToken=True))
        user = self._auth("lookup", {"idToken": result["idToken"]})["users"][0]
        if user["localId"] != result["localId"]:
            raise ValueError(INVALID)
        if user.get("emailVerified") is not True:
            self._auth("sendOobCode", {"requestType": "VERIFY_EMAIL", "idToken": result["idToken"]})
            raise ValueError("Confirm your email, then sign in.")
        session = dict(project=PROJECT, email=email, uid=result["localId"], key=portable.b64(derive(password, f"MuIsland vault v1/{PROJECT}/{result['localId']}")), access=result["idToken"], refresh=result["refreshToken"], expires=time.time() + min(int(result["expiresIn"]), 86400))
        old_vault, old_settings = self.s.vault, self.s.settings
        prepare(old_settings)
        self.s.persist()
        try:
            vault = self._vault(session)
            settings = copy.deepcopy(self.defaults)
            if vault.exists("settings.bin"):
                settings.update(vault.read_json("settings.bin"))
            elif data.get("use_local", True):
                settings = copy.deepcopy(old_settings)
                settings.pop("cloud_base", None)
                settings.pop("cloud_sessions_stamp", None)
            self.s.vault, self.s.settings, self.session = vault, settings, session
            self._exchange()
            if data.get("use_local", True):
                self._seed(old_settings, old_vault)
            self.sync()
        except Exception:
            self.s.vault, self.s.settings, self.session = old_vault, old_settings, None
            raise

    def action(self, action, data):
        if self.s.preview:
            self.message = "Preview complete · no account changes"
            return self.s.state()
        if not self.s.network and action != "member_signout":
            raise ValueError("Sign-in requires network access.")
        with self.s.lock:
            if self.s.busy:
                raise ValueError("Wait for the current action")
            self.s.busy = True
        try:
            if action in ("member_login", "member_register"):
                self.login(data, action == "member_register")
            elif action == "member_signout":
                if self.session:
                    settings = copy.deepcopy(self.defaults)
                    if self.local.exists("settings.bin"):
                        settings.update(self.local.read_json("settings.bin"))
                    self.local.archive("member.bin")
                    self.s.vault, self.s.settings, self.session = self.local, settings, None
                    self.message = ""
            elif action == "member_sync_signins":
                self.s.settings["cloud_sessions"] = bool(data.get("enabled"))
                self.s.persist()
                if self.session and self.s.settings["cloud_sessions"]:
                    self.sync()
            elif action == "member_sync_browsers":
                self.s.settings["cloud_browser_sessions"] = bool(data.get("enabled"))
                self.s.persist()
                if self.session and self.s.settings["cloud_browser_sessions"]:
                    self.sync()
            elif action == "member_sync" and self.session:
                mode = data.get("mode", "auto")
                if mode not in ("auto", "cloud", "device"):
                    raise ValueError(INVALID)
                self.sync(mode)
            else:
                raise ValueError("Sign in to MuIsland first.")
            self.s.errors.clear()
            self.s.next_poll.clear()
            self.s.usage_alert = None
        except ValueError as error:
            self.message = str(error)
            raise
        finally:
            self.s.busy = False
        return self.s.state()

    def tick(self):
        if not self.session or self.s.busy or not self.s.network or time.monotonic() < self.next:
            return
        self.next = time.monotonic() + 5
        prepare(self.s.settings)
        full = time.monotonic() - self.remote_at >= 300
        changed = snapshot(self.s.settings) != self.s.settings.get("cloud_base") or (self.s.settings.get("cloud_sessions", True) and self._stamp() != self.s.settings.get("cloud_sessions_stamp")) or self._browsers_dirty()
        if not (full or changed) or self.message in (CONFLICT, browser_sessions.CONFLICT):
            return
        with self.s.lock:
            if self.s.busy:
                return
            self.s.busy = True
        try:
            self.sync(full=full)
        except Exception as error:
            self.message = str(error) if isinstance(error, ValueError) else "Sync unavailable. Your local changes are safe."
            self.next = time.monotonic() + 60
        finally:
            self.s.busy = False
