"""Windows/Linux feature parity, using disposable profiles and provider processes."""
import json, os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest.mock import patch
import backend
import codex_desktop


class ParityTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.environment = patch.dict(os.environ, {
            "CODEX_HOME": str(self.root / "terminal"),
            "XDG_DATA_HOME": str(self.root / "data"),
            "XDG_CONFIG_HOME": str(self.root / "config"),
            "CLAUDE_CONFIG_DIR": str(self.root / "claude-cli"),
            "MUISLAND_EXECUTABLE": str(self.root / "app with spaces/muisland"),
        })
        self.environment.start()
        self.vault = backend.Vault(self.root / "vault", b"p" * 32)

    def tearDown(self):
        self.environment.stop()
        self.temp.cleanup()

    def auth(self, account):
        return backend.encoded({"tokens": {"account_id": account, "access_token": "test-" + account}})

    def test_independent_targets_persist_and_legacy_preferences_migrate(self):
        self.vault.write_json("settings.bin", {"cli_switch": False})
        service = backend.Service(vault=self.vault, network=False)
        self.assertEqual(service.switch_target("claude"), "desktop")
        self.assertEqual(service.switch_target("codex"), "terminal")
        service.handle("settings", {"claude_switch_target": "terminal", "codex_switch_target": "both"})
        loaded = backend.Service(vault=self.vault, network=False)
        self.assertEqual(loaded.switch_target("claude"), "terminal")
        self.assertEqual(loaded.switch_target("codex"), "both")
        with self.assertRaises(ValueError):
            loaded.handle("settings", {"codex_switch_target": "invalid"})

    def test_handoff_discovery_skips_old_hidden_and_linked_files(self):
        for name in ("old", "fresh", ".private"):
            folder = self.root / name
            folder.mkdir()
            (folder / "HANDOFF.md").write_text("task")
        os.utime(self.root / "old/HANDOFF.md",(1,1))
        (self.root / "alias").symlink_to(self.root / "fresh",target_is_directory=True)
        self.assertEqual(backend.discover_handoffs(10,[self.root]),[str(self.root / "fresh")])
        self.assertIn("folder=",backend.cowork_link(self.root / "fresh"))

    def test_codex_switch_rolls_back_both_homes_when_backup_commit_fails(self):
        service = backend.Service(vault=self.vault,network=False)
        homes = [("terminal",self.root / "one"),("desktop",self.root / "two")]
        for name,folder in homes:
            folder.mkdir()
            (folder / "auth.json").write_bytes(self.auth(name))
        with patch.object(self.vault,"write_json",side_effect=OSError("fixture backup failure")), self.assertRaises(OSError):
            service.replace_codex_auth(homes,[self.auth("new"),self.auth("new")])
        for name,folder in homes:
            self.assertEqual((folder / "auth.json").read_bytes(),self.auth(name))

    def test_codex_targets_and_undo_touch_only_the_selected_homes(self):
        for target in ("terminal", "desktop", "both"):
            with self.subTest(target=target), patch.object(codex_desktop, "processes", return_value=[]), patch.object(codex_desktop, "executable", return_value="/bin/true"), patch.object(codex_desktop, "close") as close, patch.object(codex_desktop, "launch") as launch:
                terminal, desktop = codex_desktop.terminal_home(), codex_desktop.home()
                terminal.mkdir(parents=True, exist_ok=True)
                desktop.mkdir(parents=True, exist_ok=True)
                (terminal / "auth.json").write_bytes(self.auth("terminal-a"))
                (desktop / "auth.json").write_bytes(self.auth("desktop-b"))
                (desktop / ".muisland-ready").write_text("1")
                service = backend.Service(vault=self.vault, network=False)
                service.settings.update(provider="codex", codex_switch_target=target)
                service.settings["codex"] = [{"slot":1,"name":"C","identity":"account-c"}]
                self.vault.write(service.snapshot_name("codex",1), self.auth("account-c"))
                service.handle("switch", {"slot":1,"confirmed":True})
                self.assertEqual(json.loads((terminal / "auth.json").read_bytes())["tokens"]["account_id"], "account-c" if target != "desktop" else "terminal-a")
                self.assertEqual(json.loads((desktop / "auth.json").read_bytes())["tokens"]["account_id"], "account-c" if target != "terminal" else "desktop-b")
                self.assertEqual(close.call_count, int(target != "terminal"))
                self.assertEqual(launch.call_count, int(target != "terminal"))
                service.handle("rollback", {"confirmed":True})
                self.assertEqual((terminal / "auth.json").read_bytes(), self.auth("terminal-a"))
                self.assertEqual((desktop / "auth.json").read_bytes(), self.auth("desktop-b"))

    def test_codex_terminal_switch_refuses_an_unisolated_desktop(self):
        terminal = codex_desktop.terminal_home()
        terminal.mkdir()
        (terminal / "auth.json").write_bytes(self.auth("old"))
        service = backend.Service(vault=self.vault, network=False)
        service.settings.update(provider="codex", codex_switch_target="terminal")
        service.settings["codex"] = [{"slot":1,"name":"New","identity":"new"}]
        self.vault.write(service.snapshot_name("codex",1),self.auth("new"))
        with patch.object(codex_desktop,"isolated_or_closed",return_value=False), self.assertRaisesRegex(ValueError,"separate its sign-in"):
            service.handle("switch",{"slot":1,"confirmed":True})
        self.assertEqual((terminal / "auth.json").read_bytes(),self.auth("old"))

    def test_explicit_cli_path_is_never_detected_as_desktop(self):
        binary = self.root / "bin/codex"
        binary.parent.mkdir()
        shutil.copy("/bin/sleep",binary)
        with patch.dict(os.environ,{"MUISLAND_CODEX_DESKTOP_BIN":str(binary)}):
            self.assertFalse(codex_desktop.is_desktop(binary))

    def test_terminal_only_claude_switch_and_undo_never_open_or_close_desktop(self):
        service = backend.Service(vault=self.vault, network=False)
        service.settings["claude_switch_target"] = "terminal"
        service.settings["claude"] = [{"slot":1,"name":"A","identity":"a"},{"slot":2,"name":"B","identity":"b"}]
        old = {"claudeAiOauth":{"accessToken":"a"},"oauthAccount":{"accountUuid":"a"}}
        new = {"claudeAiOauth":{"accessToken":"b"},"oauthAccount":{"accountUuid":"b"}}
        backend.cli_apply(old)
        self.vault.write_json(service.cli_name(2),new)
        with patch.object(backend,"cli_sessions",return_value=[]), patch.object(backend,"close_claude") as close, patch.object(backend,"claude_executable") as discover, patch.object(backend,"launch_claude") as launch:
            service.handle("switch",{"slot":2,"confirmed":True})
            self.assertEqual(backend.cli_current()[0],"b")
            service.handle("rollback",{"confirmed":True})
            self.assertEqual(backend.cli_current()[0],"a")
            close.assert_not_called(); discover.assert_not_called(); launch.assert_not_called()

    def test_desktop_home_shares_sessions_and_keeps_auth_independent(self):
        source = codex_desktop.terminal_home()
        (source / "sessions").mkdir(parents=True)
        (source / "auth.json").write_bytes(self.auth("terminal"))
        (source / "state_5.sqlite").write_text("database")
        codex_desktop.prepare()
        (codex_desktop.home() / "auth.json").write_bytes(self.auth("desktop"))
        (codex_desktop.home() / "sessions/test.jsonl").write_text("shared")
        codex_desktop.prepare()
        self.assertEqual((source / "auth.json").read_bytes(),self.auth("terminal"))
        self.assertEqual((source / "sessions/test.jsonl").read_text(),"shared")
        self.assertFalse((codex_desktop.home() / "state_5.sqlite").exists())
        self.assertEqual(oct((codex_desktop.home() / "auth.json").stat().st_mode & 0o777),"0o600")
        shortcut = self.root / "data/applications/io.github.muhameho.CodexDesktop.desktop"
        self.assertIn('--open-codex-desktop',shortcut.read_text())

    def test_claude_code_session_sharing_keeps_newest_and_encrypts_replaced_files(self):
        sessions = self.root / "claude/claude-code-sessions"
        a = sessions / "11111111-1111-1111-1111-111111111111/22222222-2222-2222-2222-222222222222"
        b = sessions / "33333333-3333-3333-3333-333333333333/44444444-4444-4444-4444-444444444444"
        for directory in (a,b): directory.mkdir(parents=True)
        (a / "local_one.json").write_text("new")
        (b / "local_one.json").write_text("old")
        os.utime(a / "local_one.json",ns=(2000000000,2000000000))
        os.utime(b / "local_one.json",ns=(1000000000,1000000000))
        self.assertEqual(backend.share_code_sessions(self.root / "claude",self.vault),1)
        self.assertEqual((b / "local_one.json").read_text(),"new")
        self.assertEqual(backend.share_code_sessions(self.root / "claude",self.vault),0)
        saved = next((self.vault.root / "shared-sessions-replaced").glob("*.bin"))
        self.assertNotIn(b"old",saved.read_bytes())

    def test_headless_desktop_process_is_closed_without_affecting_cli(self):
        folder = self.root / "codex-desktop"
        (folder / "resources").mkdir(parents=True)
        (folder / "resources/app.asar").write_text("fixture")
        binary = folder / "codex-desktop"
        # Use a standalone interpreter: Alpine's /bin/sleep is a BusyBox applet
        # and exits immediately if copied under an unrelated executable name.
        shutil.copy(sys.executable,binary)
        process = subprocess.Popen([str(binary),"-c","import time; print('ready',flush=True); time.sleep(60)"],stdout=subprocess.PIPE,text=True)
        cli = subprocess.Popen([sys.executable,"-c","import time; time.sleep(60)"])
        try:
            self.assertEqual(process.stdout.readline(),"ready\n")
            self.assertIn(process.pid,[p[0] for p in codex_desktop.processes()])
            self.assertNotIn(cli.pid,[p[0] for p in codex_desktop.processes()])
            codex_desktop.close(timeout=3)
            process.wait(timeout=3)
            self.assertIsNone(cli.poll())
        finally:
            for child in (process,cli):
                if child.poll() is None: child.terminate()
                child.wait(timeout=3)
            process.stdout.close()


if __name__ == "__main__":
    unittest.main()
