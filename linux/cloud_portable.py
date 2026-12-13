"""Claude snapshots in the Windows-compatible encrypted cloud wire format.

Only the cloud vault sees the temporary Chromium key. Cookies and Safe Storage
values are re-encrypted for the receiver, never installed with a foreign key.
"""
import base64
import hashlib
import json
import secrets
import sqlite3
import subprocess
import tempfile
from contextlib import closing
from pathlib import Path
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives import padding

LIMIT = 3 * 1024 * 1024
FILES = {"auth.json", "cli.bin", "Local State", "Cookies", "Cookies-wal", "Cookies-shm", "Cookies-journal"}
DIRS = {"Network", "Local Storage", "Session Storage"}
ERROR = "Could not convert this Claude sign-in safely. The original profile was kept."


def b64(data):
    return base64.b64encode(data).decode("ascii")


def unb64(data):
    if not isinstance(data, str) or len(data) > 8 * 1024 * 1024:
        raise ValueError(ERROR)
    return base64.b64decode(data, validate=True)


def valid_path(name):
    if not isinstance(name, str) or len(name) > 512 or not name:
        return False
    parts = name.split("/")
    if any(not p or p in (".", "..") or any(c in p for c in '\\:\x00<>"|?*') or p.endswith((".", " ")) for p in parts):
        return False
    if any(p.split(".")[0].upper() in {"CON", "PRN", "AUX", "NUL", *(f"COM{i}" for i in range(1, 10)), *(f"LPT{i}" for i in range(1, 10))} for p in parts):
        return False
    return name in FILES or (len(parts) > 1 and parts[0] in DIRS)


def passwords():
    found = []
    for application in ("claude", "Claude", "claude-desktop"):
        for schema in ("chrome_libsecret_os_crypt_password_v2", "chrome_libsecret_os_crypt_password_v1", None):
            args = ["secret-tool", "lookup", "application", application]
            if schema:
                args += ["xdg:schema", schema]
            try:
                result = subprocess.run(args, capture_output=True, timeout=5)
            except (OSError, subprocess.TimeoutExpired):
                continue
            value = result.stdout.strip()
            if result.returncode == 0 and value and value not in found:
                found.append(value)
    return found


def linux_decrypt(blob, available):
    if blob[:3] not in (b"v10", b"v11"):
        raise ValueError(ERROR)
    for password in ([b"peanuts"] if blob[:3] == b"v10" else available):
        try:
            key = hashlib.pbkdf2_hmac("sha1", password, b"saltysalt", 1, 16)
            decoder = Cipher(algorithms.AES(key), modes.CBC(b" " * 16)).decryptor()
            plain = decoder.update(blob[3:]) + decoder.finalize()
            unpad = padding.PKCS7(128).unpadder()
            return unpad.update(plain) + unpad.finalize()
        except ValueError:
            continue
    raise ValueError("Unlock Claude's desktop keyring and retry. Saved sign-ins were kept.")


def linux_encrypt(plain, password):
    key = hashlib.pbkdf2_hmac("sha1", password, b"saltysalt", 1, 16)
    pad = padding.PKCS7(128).padder()
    padded = pad.update(plain) + pad.finalize()
    encoder = Cipher(algorithms.AES(key), modes.CBC(b" " * 16)).encryptor()
    return b"v11" + encoder.update(padded) + encoder.finalize()


def windows_encrypt(plain, key):
    nonce = secrets.token_bytes(12)
    return b"v10" + nonce + AESGCM(key).encrypt(nonce, plain, None)


def windows_decrypt(blob, key):
    if len(key) != 32 or len(blob) < 31 or blob[:3] != b"v10":
        raise ValueError(ERROR)
    return AESGCM(key).decrypt(blob[3:15], blob[15:], None)


def convert_databases(files, convert):
    """Checkpoint copied WALs, convert every encrypted cookie, keep schema."""
    result = dict(files)
    for name in ("Cookies", "Network/Cookies"):
        if name not in files:
            continue
        with tempfile.TemporaryDirectory(prefix="muisland-cookies-") as temp:
            path = Path(temp) / "Cookies"
            path.write_bytes(files[name])
            if files.get(name + "-wal"):
                Path(str(path) + "-wal").write_bytes(files[name + "-wal"])
            with closing(sqlite3.connect(path)) as db:
                rows = db.execute("SELECT rowid, encrypted_value FROM cookies").fetchall()
                for rowid, value in rows:
                    if value:
                        db.execute("UPDATE cookies SET encrypted_value=? WHERE rowid=?", (convert(bytes(value)), rowid))
                db.commit()
                db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
                db.execute("PRAGMA journal_mode=DELETE")
            result[name] = path.read_bytes()
        for suffix in ("-wal", "-shm", "-journal"):
            result.pop(name + suffix, None)
    return result


def export_claude(snapshot, cli=None, available=None):
    available = passwords() if available is None else available
    key = secrets.token_bytes(32)
    config = dict(snapshot.get("config", {}))
    for field in ("oauth:tokenCacheV2", "oauth:tokenCache"):
        if config.get(field):
            plain = linux_decrypt(unb64(config[field]), available)
            # Safe Storage cache must contain JSON before being converted.
            try:
                json.loads(plain)
            except (ValueError, UnicodeDecodeError):
                plain = plain[32:]
                json.loads(plain)
            config[field] = b64(windows_encrypt(plain, key))
    files = {name: unb64(data) for name, data in snapshot.get("files", {}).items()}
    files = convert_databases(files, lambda blob: windows_encrypt(linux_decrypt(blob, available), key))
    state = json.loads(files.get("Local State", b"{}"))
    state["os_crypt"] = {}
    files["Local State"] = json.dumps(state, separators=(",", ":")).encode()
    files["auth.json"] = json.dumps(config, separators=(",", ":")).encode()
    if cli is not None:
        files["cli.bin"] = json.dumps(cli, separators=(",", ":")).encode()
    if sum(map(len, files.values())) > LIMIT or len(files) > 512 or not all(valid_path(n) for n in files):
        raise ValueError("Saved sign-ins are too large or use unsupported paths.")
    return {"key": b64(key), "files": [{"path": n, "data": b64(v)} for n, v in sorted(files.items())]}


def import_claude(row, available=None):
    entries = row.get("files")
    if not isinstance(entries, list) or len(entries) > 512:
        raise ValueError(ERROR)
    files = {}
    for entry in entries:
        name = entry.get("path")
        if not valid_path(name) or name in files:
            raise ValueError(ERROR)
        files[name] = unb64(entry.get("data"))
    if sum(map(len, files.values())) > LIMIT:
        raise ValueError(ERROR)
    config = json.loads(files.pop("auth.json"))
    cli = json.loads(files.pop("cli.bin")) if "cli.bin" in files else None
    if not isinstance(config.get("lastKnownAccountUuid"), str) or not config["lastKnownAccountUuid"]:
        raise ValueError(ERROR)
    key = unb64(row["key"]) if row.get("key") else None
    has_protected = any(config.get(f) for f in ("oauth:tokenCacheV2", "oauth:tokenCache")) or any(n in files for n in ("Cookies", "Network/Cookies"))
    if has_protected:
        available = passwords() if available is None else available
        if not available:
            raise ValueError("Open Claude Desktop once and unlock its desktop keyring, then Sync now. No new Claude login is required while the saved session remains valid.")
        if not key or len(key) != 32:
            raise ValueError(ERROR)
        password = available[0]
        for field in ("oauth:tokenCacheV2", "oauth:tokenCache"):
            if config.get(field):
                plain = windows_decrypt(unb64(config[field]), key)
                config[field] = b64(linux_encrypt(plain, password))
        files = convert_databases(files, lambda blob: linux_encrypt(windows_decrypt(blob, key), password))
    # A Windows DPAPI key is never useful on Linux. Claude uses the keyring.
    if "Local State" in files:
        state = json.loads(files["Local State"])
        state.pop("os_crypt", None)
        files["Local State"] = json.dumps(state, separators=(",", ":")).encode()
    return {"config": config, "files": {n: b64(v) for n, v in files.items()}}, cli
