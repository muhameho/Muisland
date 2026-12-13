"""Launch a saved account in its own persistent Chromium user-data directory."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

COMMANDS = ("brave-browser", "brave", "google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "microsoft-edge-stable", "microsoft-edge")
URLS = {"claude": "https://claude.ai/", "codex": "https://chatgpt.com/"}


def account_dir(vault, provider, identity):
    if provider not in URLS or not isinstance(identity, str) or not re.fullmatch(r"[a-fA-F0-9]{32}", identity):
        raise ValueError("Invalid browser account ID.")
    vault = Path(vault)
    return vault.with_name(vault.name + ".browser-profiles") / ("claude" if provider == "claude" else "chatgpt") / identity


def candidates():
    preferred = ""
    if shutil.which("xdg-settings"):
        try:
            result = subprocess.run(["xdg-settings", "get", "default-web-browser"], capture_output=True, text=True, timeout=2)
            if result.returncode == 0:
                preferred = result.stdout.strip().lower()
        except (OSError, subprocess.TimeoutExpired):
            pass
    commands = sorted(COMMANDS, key=lambda name: not any(brand in preferred and brand in name for brand in ("brave", "chrome", "chromium", "edge")))
    return [Path(found).absolute() for name in commands if (found := shutil.which(name))]


def command(executable, profile, provider, managed=False):
    args = [str(executable), "--user-data-dir=" + str(profile), "--no-first-run", "--no-default-browser-check"]
    if managed:
        args += ["--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0"]
    return args + ["--new-window", "about:blank" if managed else URLS[provider]]


def open_account(vault, provider, identity, session_vault=None):
    folder = account_dir(vault, provider, identity)
    root = folder.parent.parent
    root.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    for path in (root, folder.parent, folder, folder / "UserData"):
        if path.is_symlink() or (path.exists() and not path.is_dir()):
            raise ValueError("Browser profile cannot use links or junctions.")
        path.mkdir(exist_ok=True, mode=0o700)
    metadata = folder / "launcher.json"
    if metadata.exists():
        if metadata.stat().st_size > 65536:
            raise ValueError("Invalid saved browser.")
        executable = Path(json.loads(metadata.read_text())["executable"])
    else:
        installed = candidates()
        if not installed:
            raise ValueError("Install Brave, Chrome, Edge or Chromium to open isolated browser accounts.")
        executable = installed[0]
        from backend import atomic, encoded
        atomic(metadata, encoded(dict(executable=str(executable))))
    if not executable.is_absolute() or not executable.is_file() or executable.name not in COMMANDS:
        raise ValueError("This account's browser is unavailable. Reinstall that browser to keep its saved session.")
    environment = dict(os.environ)
    environment.pop("ELECTRON_RUN_AS_NODE", None)
    subprocess.Popen(command(executable, folder / "UserData", provider, managed=session_vault is not None), env=environment, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    if session_vault is not None:
        import browser_sessions
        browser_sessions.restore_and_watch(session_vault, provider, identity, folder / "UserData")
