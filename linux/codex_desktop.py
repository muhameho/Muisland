"""Linux Codex Desktop discovery, graceful exit, and independent file authentication."""

import json, os, secrets, shutil, signal, subprocess, time
from pathlib import Path


def data_root():
    return Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / "muisland"


def home():
    return data_root() / "codex-desktop-home"


def terminal_home():
    result = Path(os.environ.get("CODEX_HOME", Path.home() / ".codex")).expanduser().resolve()
    if result == home().resolve():
        result = Path(json.loads((data_root() / "codex-terminal-home.json").read_text()))
    return result


def is_desktop(path):
    path = Path(path)
    return (
        "codex" in str(path).lower()
        and path.parent.name != "resources"
        and (path.parent / "resources/app.asar").is_file()
    )


def processes():
    """Only this user's Electron Desktop main processes, never the Codex CLI."""
    result = []
    for item in Path("/proc").iterdir():
        if not item.name.isdigit():
            continue
        try:
            if item.stat().st_uid != os.getuid():
                continue
            name = (item / "comm").read_text().strip().lower()
            explicit = Path(os.environ.get("MUISLAND_CODEX_DESKTOP_BIN", "codex-desktop")).name.lower()[:15]
            if not name.startswith(("codex", "chatgpt")) and name not in ("apprun", explicit):
                continue
            executable = (item / "exe").resolve()
            if not is_desktop(executable) or b"--type=" in (item / "cmdline").read_bytes():
                continue
            # Read only the home value; environment contents never leave this helper.
            codex_env = next((v.split(b"=", 1)[1] for v in (item / "environ").read_bytes().split(b"\0") if v.startswith(b"CODEX_HOME=")), b"")
            isolated = bool(codex_env) and Path(os.fsdecode(codex_env)).resolve() == home().resolve()
            result.append((int(item.name), executable, isolated))
        except (FileNotFoundError, ProcessLookupError):
            continue
        except PermissionError as error:
            raise RuntimeError("Cannot inspect Codex Desktop safely. Close it and retry.") from error
    return result


def isolated_or_closed():
    return all(isolated for _, _, isolated in processes())


def executable():
    explicit = os.environ.get("MUISLAND_CODEX_DESKTOP_BIN")
    if explicit:
        candidate = Path(explicit).expanduser().resolve()
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
        raise FileNotFoundError("MUISLAND_CODEX_DESKTOP_BIN must point to a runnable Codex Desktop executable.")
    running = processes()
    if running:
        environment = Path(f"/proc/{running[0][0]}/environ").read_bytes().split(b"\0")
        appimage = next((os.fsdecode(v.split(b"=",1)[1]) for v in environment if v.startswith(b"APPIMAGE=")), "")
        if appimage and Path(appimage).is_file():
            return appimage
        return str(running[0][1])
    for name in ("codex-desktop", "codex-app", "Codex", "/opt/Codex/codex", "/opt/codex/codex", "/usr/lib/codex/codex"):
        candidate = shutil.which(name)
        if candidate and is_desktop(candidate):
            return candidate
    raise FileNotFoundError("Codex Desktop was not found. Install it or set MUISLAND_CODEX_DESKTOP_BIN. Terminal switching remains available.")


def close(timeout=15):
    for pid, _, _ in processes():
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    deadline = time.monotonic() + timeout
    while processes():
        if time.monotonic() >= deadline:
            raise RuntimeError("Codex Desktop did not exit normally. Quit it from its tray and retry. No sign-in files were changed.")
        time.sleep(0.15)


def write_private(path, contents):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    temporary = path.with_name(path.name + ".muisland-" + secrets.token_hex(5))
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(descriptor, "wb") as file:
            file.write(contents)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def desktop_exec(value):
    """Desktop Entry Exec quoting, without passing values through a shell."""
    return '"' + str(value).replace("\\", "\\\\").replace('"', '\\"').replace("`", "\\`").replace("$", "\\$").replace("%", "%%") + '"'


def prepare():
    source, destination = terminal_home(), home()
    if source == destination or source in destination.parents:
        raise ValueError("Codex Desktop and Terminal must have separate authentication homes.")
    destination.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(destination, 0o700)
    recorded = data_root() / "codex-terminal-home.json"
    if recorded.exists() and Path(json.loads(recorded.read_text())) != source:
        raise ValueError("The Terminal CODEX_HOME changed after Desktop isolation. Restore the original CODEX_HOME before continuing.")
    write_private(recorded, json.dumps(str(source)).encode())
    if not (destination / ".muisland-ready").exists():
        for name in ("sessions", "archived_sessions", "sqlite"):
            (source / name).mkdir(parents=True, exist_ok=True, mode=0o700)
        for item in source.iterdir():
            name = item.name
            if name.startswith("auth.json") or name in ("tmp", "app-server-control", ".muisland-ready") or item.is_socket() or name.endswith((".lock", ".sock", ".sqlite", ".db")) or ".sqlite-" in name or ".db-" in name:
                continue
            target = destination / name
            if target.exists() or target.is_symlink():
                continue
            if item.is_dir():
                target.symlink_to(item.resolve(), target_is_directory=True)
            elif item.is_file():
                write_private(target, item.read_bytes())
        if not (destination / "auth.json").exists() and (source / "auth.json").is_file():
            write_private(destination / "auth.json", (source / "auth.json").read_bytes())
        write_private(destination / ".muisland-ready", b"1")
    launcher = os.environ.get("MUISLAND_EXECUTABLE") or shutil.which("muisland")
    if launcher:
        shortcut = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / "applications/io.github.muhameho.CodexDesktop.desktop"
        write_private(shortcut, ("[Desktop Entry]\nType=Application\nName=Codex Desktop (Muisland)\nExec=" + desktop_exec(launcher) + " --open-codex-desktop\nIcon=io.github.muhameho.Muisland\nTerminal=false\nCategories=Development;\n").encode())


def launch(binary=None):
    binary = binary or executable()
    prepare()
    environment = dict(os.environ, CODEX_HOME=str(home()), CODEX_SQLITE_HOME=str(terminal_home() / "sqlite"),
                       CODEX_ELECTRON_USER_DATA_PATH=str(Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "Codex"))
    subprocess.Popen([binary], env=environment, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        running = processes()
        if running and all(isolated for _, _, isolated in running):
            return
        time.sleep(0.15)
    raise RuntimeError("Codex Desktop could not reopen. Try Open Codex Desktop again.")


def open_desktop():
    binary = executable()
    if processes() and isolated_or_closed():
        # Let Electron's single-instance handling show its existing window.
        subprocess.Popen([binary], env=dict(os.environ, CODEX_HOME=str(home()), CODEX_ELECTRON_USER_DATA_PATH=str(Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "Codex")), start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return
    close()
    launch(binary)
