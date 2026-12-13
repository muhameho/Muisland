"""No provider logins: validate persistent isolated paths and launch arguments."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import browser_profiles as browser
import backend


class BrowserProfileTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)

    def tearDown(self):
        self.temp.cleanup()

    def test_profiles_are_persistent_isolated_and_not_inside_the_backup_vault(self):
        vault = self.root / "member-one"
        identity = "a" * 32
        profile = browser.account_dir(vault, "claude", identity)
        self.assertEqual(profile, browser.account_dir(vault, "claude", identity))
        self.assertNotEqual(profile, browser.account_dir(vault, "codex", identity))
        self.assertNotEqual(profile, browser.account_dir(vault, "claude", "b" * 32))
        self.assertNotEqual(profile, browser.account_dir(self.root / "member-two", "claude", identity))
        self.assertNotIn(vault, profile.parents)
        with self.assertRaises(ValueError):
            browser.account_dir(vault, "claude", "../escape")

    def test_launch_pins_browser_and_preserves_existing_data_without_shell_commands(self):
        executable = self.root / "brave-browser"
        executable.touch()
        vault = self.root / "vault with spaces"
        identity = "a" * 32
        with patch.object(browser, "candidates", return_value=[executable]), patch.object(browser.subprocess, "Popen") as launch, patch.dict(os.environ, {"ELECTRON_RUN_AS_NODE": "1"}):
            browser.open_account(vault, "codex", identity)
            args, kwargs = launch.call_args
            self.assertEqual(args[0][-1], "https://chatgpt.com/")
            self.assertIn("--user-data-dir=" + str(browser.account_dir(vault, "codex", identity) / "UserData"), args[0])
            self.assertNotIn("shell", kwargs)
            self.assertNotIn("ELECTRON_RUN_AS_NODE", kwargs["env"])
            data = browser.account_dir(vault, "codex", identity) / "UserData"
            (data / "kept.txt").write_text("fixture browser session")
            self.assertEqual(data.stat().st_mode & 0o777, 0o700)
            with patch.object(browser, "candidates", side_effect=AssertionError("Must keep the saved browser")):
                browser.open_account(vault, "codex", identity)
            self.assertEqual((data / "kept.txt").read_text(), "fixture browser session")

    def test_missing_browser_and_linked_profiles_fail_without_falling_back_to_default(self):
        vault = self.root / "vault"
        identity = "a" * 32
        with patch.object(browser, "candidates", return_value=[]), patch.object(browser.subprocess, "Popen") as launch:
            with self.assertRaisesRegex(ValueError, "Install"):
                browser.open_account(vault, "claude", identity)
            launch.assert_not_called()
        folder = browser.account_dir(vault, "claude", identity)
        (folder / "UserData").rmdir()
        (folder / "UserData").symlink_to(self.root, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "links"):
            browser.open_account(vault, "claude", identity)

    def test_opening_browser_does_not_switch_desktop_or_terminal_and_rename_keeps_profile(self):
        vault = backend.Vault(self.root / "vault", b"x" * 32)
        with patch.object(backend.Service, "current", return_value=None), patch.object(backend, "claude_processes", return_value=[]), patch.object(browser, "open_account") as launch:
            service = backend.Service(vault=vault)
            service.settings["claude"] = [dict(slot=1, name="Personal", draft=False)]
            service.handle("open_browser", dict(slot=1, provider="claude"))
            identity = service.settings["claude"][0]["sync_id"]
            launch.assert_called_once_with(vault.root, "claude", identity, session_vault=vault)
            service.handle("rename", dict(slot=1, name="Renamed"))
            service.handle("open_browser", dict(slot=1, provider="claude"))
            self.assertEqual(launch.call_args.args, (vault.root, "claude", identity))
            self.assertFalse(vault.exists("claude/account-1.bin"))
            self.assertIsNone(service.current("claude"))
            with self.assertRaisesRegex(ValueError, "provider changed"):
                service.handle("open_browser", dict(slot=1, provider="codex"))

    def test_browser_only_switch_never_closes_or_changes_desktop_or_terminal(self):
        vault = backend.Vault(self.root / "browser-only", b"x" * 32)
        with patch.object(backend.Service, "current", return_value=None), patch.object(browser, "open_account") as launch, patch.object(backend, "close_claude") as close_claude, patch.object(backend.codex_desktop, "close") as close_codex:
            service = backend.Service(vault=vault)
            service.settings["claude"] = [dict(slot=1, name="Web", sync_id="a" * 32, draft=False)]
            service.handle("settings", {"claude_switch_target": "browser"})
            service.handle("switch", dict(slot=1, provider="claude", confirmed=True))
            launch.assert_called_once_with(vault.root, "claude", "a" * 32, session_vault=vault)
            close_claude.assert_not_called()
            close_codex.assert_not_called()
            self.assertFalse(vault.exists("claude/account-1.bin"))

    def test_combined_terminal_browser_switch_opens_browser_only_when_selected(self):
        vault = backend.Vault(self.root / "combined", b"x" * 32)
        with patch.object(backend.Service, "current", return_value=None), patch.object(browser, "open_account") as launch, patch.object(backend.Service, "operate_codex", return_value="") as switch:
            service = backend.Service(vault=vault)
            service.settings.update(provider="codex", codex_switch_target="terminal", codex_switch_browser=False)
            service.settings["codex"] = [dict(slot=1, name="Combined", sync_id="a" * 32, draft=False)]
            service.handle("switch", dict(slot=1, provider="codex", confirmed=True))
            switch.assert_called_once()
            launch.assert_not_called()
            service.handle("settings", {"codex_switch_browser": True})
            service.handle("switch", dict(slot=1, provider="codex", confirmed=True))
            launch.assert_called_once_with(vault.root, "codex", "a" * 32, session_vault=vault)
