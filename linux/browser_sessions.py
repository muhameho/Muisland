"""Portable website cookies from MuIsland's own Chromium profiles only."""
import base64
import hashlib
import json
import math
import re
import secrets
import socket
import struct
import threading
import time
from pathlib import Path
import browser_profiles

LIMIT = 80000
CONFLICT = "Browser sessions changed on both devices. Choose which copy to keep."
ERROR = "Browser session sync is unavailable. Existing browser profiles were kept."
LOCK = threading.RLock()
WATCHERS = set()


def normalize(provider, cookies):
    roots = ("claude.ai",) if provider == "claude" else ("chatgpt.com", "openai.com") if provider == "codex" else ()
    if not roots or not isinstance(cookies, list) or len(cookies) > 1000:
        raise ValueError(ERROR)
    result = []
    for item in cookies:
        if not isinstance(item, dict):
            raise ValueError(ERROR)
        domain = str(item.get("domain", "")).lower().lstrip(".")
        if not any(domain == root or domain.endswith("." + root) for root in roots):
            continue
        name, value = item.get("name"), item.get("value")
        if not isinstance(name, str) or not isinstance(value, str) or len(name) > 256 or len(value) > 16384 or any(ord(c) < 32 for c in name + value):
            raise ValueError(ERROR)
        if name.startswith(("__cf", "cf_")):
            continue
        row = {key: item[key] for key in ("name", "value", "domain", "path", "secure", "httpOnly", "sameSite", "expires", "priority", "sourceScheme", "sourcePort", "partitionKey") if key in item}
        if not isinstance(row.get("path"), str) or not row["path"].startswith("/") or len(row["path"]) > 2048:
            raise ValueError(ERROR)
        if not isinstance(row.get("secure"), bool) or not isinstance(row.get("httpOnly"), bool):
            raise ValueError(ERROR)
        expires = row.get("expires", -1)
        if not isinstance(expires, (float, int)) or not math.isfinite(expires):
            raise ValueError(ERROR)
        if expires <= 0:
            row.pop("expires", None)
        elif expires <= time.time():
            continue
        partition = row.get("partitionKey")
        if partition is not None and (not isinstance(partition, dict) or partition.get("topLevelSite") not in ("https://claude.ai", "https://chatgpt.com", "https://openai.com")):
            continue
        result.append(row)
    result.sort(key=lambda row: json.dumps(row, sort_keys=True, separators=(",", ":")))
    if len(json.dumps(result).encode()) > LIMIT:
        raise ValueError("Browser session is too large to sync safely.")
    return result


def authenticated(provider, cookies):
    return any(c.get("secure") is True and (c["name"] in ("sessionKey", "__Secure-sessionKey") if provider == "claude" else "session-token" in c["name"] and c["name"].startswith("__Secure-")) for c in cookies)


def name(provider, identity):
    browser_profiles.account_dir(Path("vault"), provider, identity)
    return f"browser/{provider}/{identity}.bin"


def read(vault, provider, identity):
    with LOCK:
        key = name(provider, identity)
        return vault.read_json(key) if vault.exists(key) else None


def capture(vault, provider, identity, cookies):
    cookies = normalize(provider, cookies)
    if not authenticated(provider, cookies):
        return
    with LOCK:
        old = read(vault, provider, identity)
        if old and (old.get("pending") or old["cookies"] == cookies):
            return
        vault.write_json(name(provider, identity), dict(version=1, snapshot=secrets.token_hex(16), base=old.get("base", "") if old else "", pending=False, cookies=cookies))


def stage(vault, provider, identity, remote, force=False):
    cookies = normalize(provider, remote["cookies"])
    if not re.fullmatch(r"[a-f0-9]{32}", remote.get("snapshot", "")) or not authenticated(provider, cookies):
        raise ValueError("Saved browser session expired or is unsupported. Sign in to the website again.")
    with LOCK:
        old = read(vault, provider, identity)
        if old and old["snapshot"] != old.get("base") and not force:
            raise ValueError(CONFLICT)
        vault.write_json(name(provider, identity), dict(version=1, snapshot=remote["snapshot"], base=remote["snapshot"], pending=True, cookies=cookies))


def acknowledge(vault, provider, identity, snapshot):
    with LOCK:
        row = read(vault, provider, identity)
        if row:
            row["base"] = snapshot
            vault.write_json(name(provider, identity), row)


class CDP:
    def __init__(self, profile):
        text = (Path(profile) / "DevToolsActivePort").read_text().splitlines()
        if len(text) != 2 or not text[0].isdigit() or not 1 <= int(text[0]) <= 65535 or not re.fullmatch(r"/devtools/browser/[a-zA-Z0-9-]{1,100}", text[1]):
            raise ValueError(ERROR)
        self.sock = socket.create_connection(("127.0.0.1", int(text[0])), timeout=2)
        self.sock.settimeout(10)
        self.counter = 0
        key = base64.b64encode(secrets.token_bytes(16)).decode()
        request = f"GET {text[1]} HTTP/1.1\r\nHost: 127.0.0.1:{text[0]}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        try:
            self.sock.sendall(request.encode())
            header = bytearray()
            while not header.endswith(b"\r\n\r\n") and len(header) < 16384:
                header.extend(self._exact(1))
            accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest())
            headers = {line.split(b":", 1)[0].lower(): line.split(b":", 1)[1].strip() for line in bytes(header).split(b"\r\n")[1:] if b":" in line}
            if not header.startswith(b"HTTP/1.1 101 ") or headers.get(b"sec-websocket-accept") != accept:
                raise ValueError(ERROR)
        except Exception:
            self.close()
            raise

    def _exact(self, count):
        out = bytearray()
        while len(out) < count:
            chunk = self.sock.recv(count - len(out))
            if not chunk:
                raise ValueError(ERROR)
            out.extend(chunk)
        return bytes(out)

    def _send(self, data, opcode=1):
        mask = secrets.token_bytes(4)
        size = len(data)
        header = bytes([0x80 | opcode]) + (bytes([0x80 | size]) if size < 126 else b"\xfe" + struct.pack("!H", size) if size <= 65535 else b"\xff" + struct.pack("!Q", size))
        self.sock.sendall(header + mask + bytes(value ^ mask[i % 4] for i, value in enumerate(data)))

    def call(self, method, params=None):
        self.counter += 1
        self._send(json.dumps(dict(id=self.counter, method=method, params=params or {})).encode())
        deadline = time.monotonic() + 15
        message = bytearray()
        while time.monotonic() < deadline:
            first, second = self._exact(2)
            size = second & 127
            if second & 128:
                raise ValueError(ERROR)
            if size == 126:
                size = struct.unpack("!H", self._exact(2))[0]
            elif size == 127:
                size = struct.unpack("!Q", self._exact(8))[0]
            if size > 2 * 1024 * 1024 or len(message) + size > 2 * 1024 * 1024:
                raise ValueError(ERROR)
            data = self._exact(size)
            if first & 15 == 9:
                self._send(data, 10)
                continue
            if first & 15 == 8:
                raise ValueError(ERROR)
            if first & 15 not in (0, 1):
                raise ValueError(ERROR)
            message.extend(data)
            if not first & 128:
                continue
            value = json.loads(message)
            message.clear()
            if value.get("id") == self.counter:
                if "error" in value:
                    raise ValueError(ERROR)
                return value.get("result", {})
        raise ValueError(ERROR)

    def close(self):
        self.sock.close()


def connect(profile, wait=False):
    deadline = time.monotonic() + (8 if wait else 0)
    while True:
        try:
            return CDP(profile)
        except (OSError, ValueError):
            if time.monotonic() >= deadline:
                raise ValueError("Close this account's browser windows once, then Open in browser to enable encrypted session sync.") from None
            time.sleep(.1)


def capture_open(vault, provider, identity):
    profile = browser_profiles.account_dir(vault.root, provider, identity) / "UserData"
    if not (profile / "DevToolsActivePort").exists():
        return
    try:
        client = connect(profile)
        try:
            capture(vault, provider, identity, client.call("Storage.getCookies")["cookies"])
        finally:
            client.close()
    except (OSError, ValueError):
        return


def restore_and_watch(vault, provider, identity, profile):
    client = connect(profile, wait=True)
    try:
        with LOCK:
            row = read(vault, provider, identity)
            if row and row.get("pending"):
                cookies = normalize(provider, row["cookies"])
                client.call("Storage.setCookies", {"cookies": cookies})
                row["pending"] = False
                vault.write_json(name(provider, identity), row)
        client.call("Target.createTarget", {"url": browser_profiles.URLS[provider]})
        capture(vault, provider, identity, client.call("Storage.getCookies")["cookies"])
    finally:
        client.close()
    key = str(profile)
    with LOCK:
        if key in WATCHERS:
            return
        WATCHERS.add(key)
    def watch():
        try:
            while True:
                time.sleep(5)
                try:
                    active = connect(profile)
                    try:
                        capture(vault, provider, identity, active.call("Storage.getCookies")["cookies"])
                    finally:
                        active.close()
                except (OSError, ValueError):
                    return
        finally:
            with LOCK:
                WATCHERS.discard(key)
    threading.Thread(target=watch, daemon=True).start()
