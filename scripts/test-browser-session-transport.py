"""Move invented cookies between two disposable browser profiles. No website visits."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "linux"))
from browser_sessions import connect, normalize


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("browser", type=Path)
    args = parser.parse_args()
    if not args.browser.is_file():
        raise RuntimeError("An installed Chromium browser is required")
    root = Path(tempfile.mkdtemp(prefix="muisland-browser-transport-"))
    processes, clients = [], []
    environment = dict(os.environ)
    environment.pop("ELECTRON_RUN_AS_NODE", None)
    try:
        for name in ("first", "second"):
            profile = root / name
            options = [str(args.browser), "--user-data-dir=" + str(profile), "--headless=new", "--disable-gpu", "--disable-background-networking", "--disable-component-update", "--disable-sync", "--no-first-run", "--no-default-browser-check", "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0", "about:blank"]
            process = subprocess.Popen(options, env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=0x08000000 if os.name == "nt" else 0)
            processes.append(process)
            clients.append(connect(profile, wait=True))
        invented = dict(name="sessionKey", value="invented-transfer-test-only", domain="claude.ai", path="/", secure=True, httpOnly=True)
        clients[0].call("Storage.setCookies", {"cookies": [invented]})
        transferred = normalize("claude", clients[0].call("Storage.getCookies")["cookies"])
        assert any(cookie["value"] == invented["value"] for cookie in transferred)
        assert not any(cookie.get("value") == invented["value"] for cookie in clients[1].call("Storage.getCookies")["cookies"])
        clients[1].call("Storage.setCookies", {"cookies": transferred})
        assert any(cookie["value"] == invented["value"] for cookie in clients[1].call("Storage.getCookies")["cookies"])
        print("PASS: real browser export and restoration between two isolated profiles using invented cookies.")
    finally:
        for client in clients:
            try:
                client.call("Browser.close")
            except (OSError, ValueError):
                pass
            client.close()
        for process in processes:
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()  # Only the disposable child created above.
                process.wait()
        time.sleep(.3)
        assert root.resolve().parent == Path(tempfile.gettempdir()).resolve()
        assert root.name.startswith("muisland-browser-transport-")
        shutil.rmtree(root)


if __name__ == "__main__":
    main()
