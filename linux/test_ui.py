"""Exercise the actual GTK/WebKit UI and native bridge on an isolated display."""
import json, os, time, unittest
from pathlib import Path
from app import Shell, Gtk, GLib, WebKit2
from backend import Service


@unittest.skipUnless(os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"), "needs a desktop display")
class InterfaceTests(unittest.TestCase):
    def setUp(self):
        service = Service(preview=True)
        service.settings["reduced_motion"] = True
        self.shell = Shell(service, Path(__file__).with_name("island.html").read_text())
        self.wait(lambda: len(self.shell.loaded) == 3)
        self.shell.show_menu()
        self.wait(lambda: self.js("Boolean(document.querySelector('[data-prefs]'))"))
        self.shell.service.settings["reduced_motion"] = True
        self.shell.push()

    def tearDown(self):
        # Shell owns its timeout callbacks; disconnect them before destroying windows.
        for source in self.shell.timers:
            GLib.source_remove(source)
        for window in self.shell.windows.values():
            window.destroy()

    def pump(self):
        for _ in range(30):
            if not GLib.MainContext.default().pending():
                break
            GLib.MainContext.default().iteration(False)

    def wait(self, predicate, limit=10):
        deadline = time.monotonic() + limit
        while time.monotonic() < deadline:
            self.pump()
            if predicate():
                return
            time.sleep(.02)
        self.fail("GTK/WebKit UI did not reach the expected state")

    def js(self, script):
        result = []
        def done(view, task):
            try:
                result.append((True, view.run_javascript_finish(task).get_js_value().to_json(0)))
            except Exception as error:
                result.append((False, str(error)))
        self.shell.views["menu"].run_javascript(script, None, done)
        self.wait(lambda: bool(result))
        self.assertTrue(result[0][0], result[0][1])
        return json.loads(result[0][1] or "null")

    def click(self, selector):
        self.assertTrue(self.js(f"Boolean(document.querySelector({json.dumps(selector)}))"))
        self.js(f"document.querySelector({json.dumps(selector)}).click(); true")

    def test_member_form_edits_in_place_and_reveals_password_in_both_languages(self):
        for language in ("en", "ar"):
            self.shell.service.settings["language"] = language
            self.shell.push()
            self.click("[data-prefs]")
            self.click('[data-section="5"]')
            self.wait(lambda: self.js("Boolean(document.querySelector('#memberPassword'))"))
            self.js("(()=>{const p=document.querySelector('#memberPassword'); p.focus(); p.value='invented-password'; p.dispatchEvent(new Event('input',{bubbles:true})); p.setSelectionRange(3,3); return true;})()")
            self.click("[data-member-eye]")
            self.assertEqual(self.js("document.querySelector('#memberPassword').type"), "text")
            self.assertEqual(self.js("document.querySelector('#memberPassword').value"), "invented-password")
            self.assertEqual(self.js("document.querySelector('#memberPassword').selectionStart"), 3)
            self.assertIsNone(self.js("document.querySelector('#memberPassword').getAttribute('value')"))
            self.assertNotIn("invented-password", json.dumps(self.shell.service.state()))
            self.click("[data-prefs]")
            self.click("[data-prefs]")
            self.click('[data-section="5"]')
            self.assertEqual(self.js("document.querySelector('#memberPassword').value"), "")
            self.assertEqual(self.js("document.querySelector('#memberPassword').type"), "password")
            self.screenshot("member-" + language)
            self.click("[data-prefs]")

    def test_backup_buttons_stay_in_settings_for_local_and_signed_in_users(self):
        for language in ("en", "ar"):
            self.shell.service.settings["language"] = language
            self.shell.push()
            self.click("[data-prefs]")
            self.click('[data-section="4"]')
            self.assertEqual(self.js("document.querySelectorAll('[data-backup]').length"), 2)
            # Exercise the rendered state without contacting any account service.
            self.js("window.nativePush({..." + json.dumps(self.shell.service.state()) + ",member:{email:'invented@example.com',sync_signins:true}}); true")
            self.assertEqual(self.js("document.querySelectorAll('[data-backup]').length"), 2)
            self.click("[data-prefs]")

    def test_browser_buttons_route_to_browser_without_triggering_desktop_switch(self):
        actions = []
        original = self.shell.service.handle
        def record(action, data=None):
            actions.append(action)
            return original(action, data)
        self.shell.service.handle = record
        for language in ("en", "ar"):
            for provider in ("claude", "codex"):
                self.shell.service.settings.update(language=language, provider=provider)
                self.shell.push()
                self.wait(lambda: self.js("document.querySelectorAll('[data-browser]').length === 2"))
                self.click('[data-browser="2"]')
                self.wait(lambda: "open_browser" in actions)
                self.wait(lambda: self.js("Boolean(document.querySelector('[data-back]'))"))
                self.assertNotIn("switch", actions)
                self.click('[data-back]')
                self.click('[data-edit="2"]')
                self.assertTrue(self.js("Boolean(document.querySelector('[data-browser=\"2\"]'))"))
                self.click('[data-back]')
                actions.clear()

    def test_browser_sync_toggle_and_conflict_choices_are_visible_in_both_languages(self):
        from unittest.mock import patch
        for language in ("en", "ar"):
            self.shell.service.settings["language"] = language
            member = dict(email="invented@example.com", sync_signins=True, sync_browsers=True, conflict=True, message="Browser sessions changed on both devices. Choose which copy to keep.")
            with patch.object(self.shell.service.cloud, "public", return_value=member):
                self.shell.push()
                self.click("[data-prefs]")
                self.click('[data-section="5"]')
                self.assertEqual(self.js("document.querySelector('[data-member=member_sync_browsers]').getAttribute('aria-checked')"), "true")
                self.assertTrue(self.js("Boolean(document.querySelector('[data-mode=cloud]'))"))
                self.assertTrue(self.js("Boolean(document.querySelector('[data-mode=device]'))"))
                self.click("[data-prefs]")

    def screenshot(self, name):
        destination = os.environ.get("MUISLAND_PARITY_SCREENSHOTS")
        if not destination:
            return
        self.js("document.querySelector('.scroll').scrollTop=10000; true")
        self.js("document.getAnimations().forEach(a=>a.finish()); true")
        until = time.monotonic() + 1
        while time.monotonic() < until:
            self.pump(); time.sleep(.01)
        Path(destination).mkdir(parents=True,exist_ok=True)
        finished = []
        def captured(view, task):
            view.get_snapshot_finish(task).write_to_png(str(Path(destination) / (name + ".png")))
            finished.append(True)
        self.shell.views["menu"].get_snapshot(WebKit2.SnapshotRegion.VISIBLE, WebKit2.SnapshotOptions.NONE, None, captured)
        self.wait(lambda: bool(finished))

    def test_general_targets_match_windows_and_persist_through_native_bridge(self):
        for language in ("en","ar"):
            self.shell.service.settings["language"] = language
            self.shell.push()
            self.click("[data-prefs]")
            self.click('[data-section="3"]')
            self.assertEqual(self.js("document.querySelectorAll('.switch-target button').length"),8)
            self.assertTrue(self.js("Boolean(document.querySelector('[data-open-codex]'))"))
            self.assertTrue(self.js("Boolean(document.querySelector('[data-tog=tray]'))"))
            self.assertTrue(self.js("Boolean(document.querySelector('[data-tog=hotkey]'))"))
            self.click('[data-set="claude_switch_target"][data-val=\'"terminal"\']')
            self.wait(lambda: self.shell.service.switch_target("claude") == "terminal")
            self.click('[data-set="codex_switch_target"][data-val=\'"desktop"\']')
            self.wait(lambda: self.shell.service.switch_target("codex") == "desktop")
            self.assertEqual(self.shell.service.switch_target("claude"),"terminal")
            self.screenshot("general-" + language)
            self.click("[data-prefs]")
        self.click('[data-provider="codex"]')
        self.wait(lambda: self.shell.service.settings["provider"] == "codex")
        self.click('[data-switch="2"]')
        self.assertTrue(self.js("Boolean(document.querySelector('[data-tog=reopen_codex]'))"))
        self.click('[data-cancel]')
        self.click('[data-provider="claude"]')
        self.wait(lambda: self.shell.service.settings["provider"] == "claude")
        self.shell.service.settings["claude_switch_target"] = "desktop"
        self.shell.push()
        self.click('[data-switch="2"]')
        self.assertTrue(self.js("Boolean(document.querySelector('[data-handoff=handoff_copy]'))"))
        self.click('[data-handoff="handoff_copy"]')
        self.wait(lambda: self.shell.handoff_since is not None)
        self.assertTrue(self.js("document.querySelector('.handoff-box').textContent.includes('HANDOFF.md')"))
        self.click('[data-cancel]')
        self.click('[data-op="quit"]')
        self.assertTrue(self.js("document.querySelector('.dialog h2').textContent.includes('Muisland')"))
        self.click('[data-cancel]')
        self.click('[data-prefs]')
        self.click('[data-minimize]')
        self.wait(lambda: self.shell.in_tray and not self.shell.open)
        self.assertFalse(self.shell.windows["float"].get_visible())
        self.shell.show_menu()
        self.assertFalse(self.shell.in_tray)

class ShortcutTests(unittest.TestCase):
    def test_x11_shortcut_registers_and_releases_without_host_keyboard_input(self):
        if not os.environ.get("DISPLAY") or os.environ.get("GDK_BACKEND") == "wayland":
            self.skipTest("X11 shortcut helper")
        import selectors, subprocess, sys
        from app import X11_SHORTCUT
        child = subprocess.Popen([sys.executable,"-u","-c",X11_SHORTCUT],stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            selector = selectors.DefaultSelector()
            selector.register(child.stdout,selectors.EVENT_READ)
            self.assertTrue(selector.select(3),"shortcut helper did not respond")
            self.assertEqual(child.stdout.readline().strip(),b"ready")
            selector.close()
        finally:
            child.terminate()
            child.wait(timeout=3)
            child.stdout.close(); child.stderr.close()


if __name__ == "__main__":
    unittest.main()
