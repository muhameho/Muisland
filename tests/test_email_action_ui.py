"""Exercise the verification page with invented codes and mocked responses."""
import functools
import http.server
import json
import os
from pathlib import Path
import threading
import time
import unittest
import gi
gi.require_version('Gtk', '3.0')
gi.require_version('WebKit2', '4.1')
from gi.repository import Gtk, GLib, WebKit2

ROOT = Path(__file__).resolve().parent.parent


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass  # Never log action-code URLs, including test ones.


@unittest.skipUnless(os.environ.get('DISPLAY'), 'needs a disposable virtual display')
class EmailPageTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Handler, directory=str(ROOT / 'demo')))
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.window = Gtk.Window()
        self.window.set_default_size(1280, 800)
        self.web = WebKit2.WebView()
        self.window.add(self.web)
        self.window.show_all()

    def tearDown(self):
        self.window.destroy()
        self.pump()

    def pump(self):
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)

    def wait(self, predicate, limit=10):
        end = time.monotonic() + limit
        while time.monotonic() < end:
            self.pump()
            if predicate():
                return
            time.sleep(.02)
        self.fail('Page did not reach the expected state')

    def js(self, script):
        result = []
        def done(view, task):
            try:
                result.append((True, view.run_javascript_finish(task).get_js_value().to_json(0)))
            except Exception as error:
                result.append((False, str(error)))
        self.web.run_javascript(script, None, done)
        self.wait(lambda: bool(result))
        self.assertTrue(result[0][0], result[0][1])
        return json.loads(result[0][1] or 'null')

    def load(self, query):
        loaded = []
        handler = self.web.connect('load-changed', lambda view, event: loaded.append(True) if event == WebKit2.LoadEvent.FINISHED else None)
        self.web.load_uri(f'http://127.0.0.1:{self.server.server_port}/auth/?{query}')
        self.wait(lambda: bool(loaded))
        self.wait(lambda: self.js("document.getElementById('confirm') !== null && document.querySelector('.card').dataset.state !== undefined"))
        self.web.disconnect(handler)

    def screenshot(self, name):
        folder = os.environ.get('MUISLAND_EMAIL_SCREENSHOTS')
        if not folder:
            return
        path = Path(folder) / (name + '.png')
        path.parent.mkdir(parents=True, exist_ok=True)
        done = []
        def captured(view, task):
            view.get_snapshot_finish(task).write_to_png(str(path))
            done.append(True)
        self.web.get_snapshot(WebKit2.SnapshotRegion.VISIBLE, WebKit2.SnapshotOptions.NONE, None, captured)
        self.wait(lambda: bool(done))

    def test_explicit_confirmation_and_private_history_in_both_languages(self):
        for language in ('en', 'ar'):
            self.load('mode=verifyEmail&oobCode=invented-disposable-code&lang=' + language)
            self.assertNotIn('oobCode', self.js('location.href'))
            self.assertEqual(self.js('document.documentElement.lang'), language)
            self.assertFalse(self.js("document.getElementById('confirm').disabled"))
            self.assertFalse(self.js("Array.from(document.scripts).some(s=>s.src.includes('google'))"))
            self.screenshot('verify-ready-' + language)
            self.js("window.calls=0; window.fetch=(url,opts)=>{window.calls++; window.request={url,opts}; return new Promise(resolve=>window.finishConfirm=resolve)}; document.getElementById('confirm').click(); document.getElementById('confirm').click(); true")
            self.assertEqual(self.js('window.calls'), 1)
            self.assertTrue(self.js("document.getElementById('confirm').disabled"))
            self.assertEqual(self.js('JSON.parse(window.request.opts.body).oobCode'), 'invented-disposable-code')
            self.js('window.finishConfirm({ok:true,json:async()=>({emailVerified:true})}); true')
            self.wait(lambda: self.js("document.querySelector('.card').dataset.state === 'success'"))
            self.assertTrue(self.js("document.getElementById('confirm').hidden"))
            self.assertFalse(self.js("document.getElementById('next-step').hidden"))
            self.screenshot('verify-success-' + language)

    def test_bad_links_network_retry_and_expired_link(self):
        self.load('mode=unrecognized&oobCode=invented-disposable-code')
        self.assertTrue(self.js("document.getElementById('confirm').hidden"))
        self.load('mode=resetPassword&oobCode=invented-disposable-code')
        self.assertEqual(self.js("document.getElementById('button-label').textContent"), 'Continue securely')
        self.load('mode=verifyEmail&oobCode=invented-disposable-code')
        self.js("window.calls=0; window.fetch=async()=>{window.calls++;throw new Error('offline')}; document.getElementById('confirm').click(); true")
        self.wait(lambda: self.js("document.getElementById('button-label').textContent === 'Try again'"))
        self.assertFalse(self.js("document.getElementById('confirm').disabled"))
        self.js("window.fetch=async()=>({ok:false,status:400,json:async()=>({error:{message:'EXPIRED_OOB_CODE'}})}); document.getElementById('confirm').click(); true")
        self.wait(lambda: self.js("document.getElementById('title').textContent === 'A fresh link is needed.'"))
        self.assertTrue(self.js("document.getElementById('confirm').hidden"))
        self.screenshot('verify-expired')
        self.window.resize(390, 844)
        self.load('mode=verifyEmail&oobCode=invented-disposable-code&lang=ar')
        self.assertTrue(self.js('document.documentElement.scrollWidth <= window.innerWidth'))
        self.screenshot('verify-mobile-ar')

    def test_design_preview_never_claims_real_verification(self):
        self.load('preview=success')
        self.assertIn('preview', self.js("document.getElementById('description').textContent"))
        self.assertTrue(self.js("document.getElementById('confirm').hidden"))


if __name__ == '__main__':
    unittest.main()
