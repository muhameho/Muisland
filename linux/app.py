"""GTK/WebKit shell. Windows keeps its existing native Rust renderer."""

import argparse, json, os, sys, threading, time, fcntl, math, socket, subprocess
from pathlib import Path
from backend import Service, clamped_position, autostart_path, set_autostart, HANDOFF_REQUEST, CONTINUE_REQUEST, discover_handoffs, cowork_link

if os.environ.get("DISPLAY") and "GDK_BACKEND" not in os.environ:
    os.environ["GDK_BACKEND"] = "x11"
import gi

gi.require_version("Gtk", "3.0")
try:
    gi.require_version("WebKit2", "4.1")
except ValueError:
    gi.require_version("WebKit2", "4.0")
from gi.repository import Gtk, Gdk, GLib, WebKit2, Gio

AppIndicator = None
for namespace in ("AyatanaAppIndicator3", "AppIndicator3"):
    try:
        gi.require_version(namespace, "0.1")
        import importlib
        AppIndicator = importlib.import_module("gi.repository." + namespace)
        break
    except (ValueError, ImportError):
        continue

try:
    gi.require_version("GtkLayerShell", "0.1")
    from gi.repository import GtkLayerShell
except (ValueError, ImportError):
    GtkLayerShell = None
import cairo

# An isolated X11 connection keeps hotkey errors separate from GTK's connection.
X11_SHORTCUT = r'''
import ctypes as c, ctypes.util, sys, time, os
c.CDLL(None).prctl(1,15)
if os.getppid() == 1: sys.exit(2)
x = c.CDLL(ctypes.util.find_library("X11"))
x.XOpenDisplay.argtypes = [c.c_char_p]; x.XOpenDisplay.restype = c.c_void_p
x.XDefaultRootWindow.argtypes = [c.c_void_p]; x.XDefaultRootWindow.restype = c.c_ulong
x.XStringToKeysym.argtypes = [c.c_char_p]; x.XStringToKeysym.restype = c.c_ulong
x.XKeysymToKeycode.argtypes = [c.c_void_p,c.c_ulong]; x.XKeysymToKeycode.restype = c.c_uint
x.XGrabKey.argtypes = [c.c_void_p,c.c_int,c.c_uint,c.c_ulong,c.c_int,c.c_int,c.c_int]
x.XSync.argtypes = [c.c_void_p,c.c_int]
x.XNextEvent.argtypes = [c.c_void_p,c.c_void_p]
d = x.XOpenDisplay(None)
if not d: sys.exit(2)
failed = []
handler_type = c.CFUNCTYPE(c.c_int,c.c_void_p,c.c_void_p)
handler = handler_type(lambda *_: (failed.append(True),0)[1])
x.XSetErrorHandler.argtypes = [handler_type]; x.XSetErrorHandler(handler)
root = x.XDefaultRootWindow(d); code = x.XKeysymToKeycode(d,x.XStringToKeysym(b"m"))
for locks in (0,2,16,18): x.XGrabKey(d,code,12|locks,root,False,1,1)
x.XSync(d,False)
if failed: sys.exit(3)
print("ready",flush=True)
event = (c.c_long * 24)(); previous = 0
while True:
    x.XNextEvent(d,c.byref(event))
    if c.cast(event,c.POINTER(c.c_int))[0] == 2 and time.monotonic()-previous > .4:
        previous=time.monotonic(); print("toggle",flush=True)
'''


def main():
    parser = argparse.ArgumentParser(description="Muisland for Linux")
    parser.add_argument(
        "--version",
        action="version",
        version="Muisland " + globals().get("MUISLAND_VERSION", "development"),
    )
    parser.add_argument("--preview", action="store_true")
    parser.add_argument(
        "--background",
        action="store_true",
        help="Start collapsed (for desktop autostart)",
    )
    parser.add_argument("--show", action="store_true", help="Open the running island")
    parser.add_argument(
        "--reset-position",
        action="store_true",
        help="Return the island to the primary monitor",
    )
    parser.add_argument("--quit", action="store_true", help="Quit the running island")
    parser.add_argument("--open-codex-desktop", action="store_true", help="Open Codex Desktop with a separate sign-in from Terminal")
    parser.add_argument(
        "--diagnose-usage",
        action="store_true",
        help="Print safe local Claude credential-format diagnostics; no network or credentials in output",
    )
    parser.add_argument("--no-network", action="store_true")
    parser.add_argument("--check-env", action="store_true")
    parser.add_argument("--smoke-test", action="store_true")
    args = parser.parse_args()
    if args.open_codex_desktop:
        import codex_desktop
        codex_desktop.open_desktop()
        return
    if args.diagnose_usage:
        from backend import claude_diagnostics

        print(json.dumps(claude_diagnostics(), indent=2))
        return
    if args.check_env:
        print("GTK 3, WebKitGTK, Cairo, and encrypted Linux backend are available.")
        return
    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "muisland"
    cache.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(cache, 0o700)
    socket_path = cache / ("preview.sock" if args.preview else "app.sock")
    command = "quit" if args.quit else "reset" if args.reset_position else "show"
    lock = open(cache / ("preview.lock" if args.preview else "app.lock"), "a")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as client:
            try:
                client.sendto(command.encode(), str(socket_path))
            except OSError:
                print("The existing instance is starting; retry in a moment.")
        return
    if args.quit:
        return
    if Gdk.Display.get_default() is None:
        print(
            "No desktop display is available. Start Muisland inside an X11/Wayland desktop session.",
            file=sys.stderr,
        )
        raise SystemExit(1)
    try:
        service = Service(
            preview=args.preview or args.smoke_test,
            network=not (args.no_network or args.smoke_test),
        )
    except Exception:
        service = Service(
            preview=True, network=not (args.no_network or args.smoke_test)
        )
        service.settings["claude"] = []
        service.settings["codex"] = []
        service.startup_error = "Muisland could not unlock local storage. Unlock your desktop keyring and restart. Existing encrypted files were kept."

    html = globals().get("MUISLAND_HTML") or Path(__file__).with_name(
        "island.html"
    ).read_text(encoding="utf-8")
    GLib.set_prgname("muisland")
    GLib.set_application_name("Muisland")
    app = Shell(service, html)
    if args.reset_position:
        app.reset_position()
    if args.show:
        app.show_menu()
    if socket_path.exists():
        socket_path.unlink()
    control = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
    control.bind(str(socket_path))
    os.chmod(socket_path, 0o600)
    control.setblocking(False)

    def remote_command(_source, _condition):
        try:
            value = control.recv(32).decode()
            if value == "show":
                app.show_menu()
            elif value == "reset":
                app.reset_position()
            elif value == "quit":
                app.request_quit()
        except (OSError, UnicodeError):
            pass
        return True

    GLib.io_add_watch(control, GLib.IO_IN, remote_command)
    if args.smoke_test:

        def verify():
            app.smoke_ok = len(app.loaded) == 3 and app.requests >= 3
            try:
                assert (
                    tuple(app.windows["menu"].get_size()) == app.placed["menu"]
                ), "GTK menu dimensions do not match the rendered UI"
                assert (
                    tuple(app.windows["float"].get_size()) == app.placed["float"]
                ), "GTK float dimensions do not match the rendered UI"
                screenshot = os.environ.get("MUISLAND_TEST_SCREENSHOT")
                if screenshot and app.service.preview and not app.wayland:
                    window = app.windows["menu"].get_window()
                    w, h = app.windows["menu"].get_size()
                    pixbuf = Gdk.pixbuf_get_from_window(window, 0, 0, w, h)
                    if pixbuf:
                        pixbuf.savev(screenshot, "png", [], [])
                app.show_menu()
                app.views["menu"].set_zoom_level(1.5)
                assert (
                    app.views["menu"].get_zoom_level() == 1.0
                ), "WebKit page zoom escaped the preferences"
                app.windows["menu"].emit(
                    "focus-out-event", Gdk.Event.new(Gdk.EventType.FOCUS_CHANGE)
                )
                assert app.open, "Pointer-driven focus loss closed the menu"
                original = app.floating
                app.close_menu()
                app.show_menu()
                app.close_menu()
                assert app.floating == original, "Opening a menu moved the float"
                app.floating = (-100000, -100000)
                app.move_float()
                area = app.area()
                assert app.floating[0] >= area.x and app.floating[1] >= area.y
                app.hover(True)
                assert app.windows["bubble"].get_visible()
                app.hover(False)
                app.reset_position()
                app.service.handle("settings", {"menu_scale": 1.6})
                app.resize_all()
                assert app.placed["menu"][1] <= app.area().height
                app.show_menu()
                if app.layer:
                    assert all(
                        GtkLayerShell.is_layer_window(w) for w in app.windows.values()
                    )
                assert not hasattr(app.service, "startup_error")
            except Exception as error:
                app.smoke_ok = False
                print(
                    "Desktop smoke failure:",
                    type(error).__name__,
                    str(error),
                    flush=True,
                )
            print(
                (
                    "Linux GTK/WebKit ["
                    + (
                        "Wayland layer shell"
                        if app.layer
                        else "Wayland managed" if app.wayland else "X11"
                    )
                    + "] startup and native bridge: "
                )
                + ("OK" if app.smoke_ok else "FAILED"),
                flush=True,
            )
            Gtk.main_quit()
            return False

        GLib.timeout_add(6000, verify)
    try:
        Gtk.main()
    finally:
        if app.shortcut is not None:
            app.shortcut.terminate()
        app.save_position()
        control.close()
        socket_path.unlink(missing_ok=True)
    if args.smoke_test and not app.smoke_ok:
        raise SystemExit(1)


class Shell:
    def __init__(self, service, html):
        self.service = service
        self.html = html
        self.windows = {}
        self.views = {}
        self.zoom_gestures = {}
        self.roles = {}
        self.floating = tuple(service.settings.get("position", (100, 80)))
        self.position_timer = 0
        self.placed = {}
        self.layer_monitors = {}
        self.open = False
        self.in_tray = False
        self.tray = None
        self.indicator = None
        self.tray_language = None
        self.tray_icon_path = None
        self.tray_key = None
        self.shortcut = None
        self.shortcut_failed = False
        self.handoff_since = None
        self.handoff_folders = []
        self.handoff_ready = False
        self.handoff_scanning = False
        self.dragging = False
        self.down = None
        self.drag_anchor = self.floating
        self.layer_motion = None
        self.layer_motion_source = 0
        self.drag_sequence = 0
        self.hide_source = 0
        self.polling = False
        self.quit_when_idle = False
        self.scales = {}
        self.loaded = set()
        self.clamping = False
        self.requests = 0
        self.smoke_ok = False
        self.timers = []
        self.fades = {}
        self.outside_buttons = 0
        self.backdrops = []
        self.wayland = "Wayland" in Gdk.Display.get_default().__gtype__.name
        self.layer = bool(
            self.wayland and GtkLayerShell and GtkLayerShell.is_supported()
        )
        display = Gdk.Display.get_default()
        display.connect(
            "monitor-added", lambda *_: GLib.idle_add(self.monitors_changed)
        )
        display.connect(
            "monitor-removed", lambda *_: GLib.idle_add(self.monitors_changed)
        )
        Gdk.Screen.get_default().connect(
            "monitors-changed", lambda *_: GLib.idle_add(self.monitors_changed)
        )
        for role in ("float", "menu", "bubble"):
            self.create(role)
        self.resize_all()
        self.windows["float"].show_all()
        self.move_float()
        self.windows["float"].present()
        self.sync_desktop_controls()
        self.timers.append(GLib.timeout_add(5000, self.refresh))
        self.timers.append(GLib.timeout_add(1000, self.push))
        if not self.wayland:
            self.timers.append(GLib.timeout_add(16, self.watch_outside_click))
        if self.service.preview:
            GLib.timeout_add(150, lambda: (self.show_menu(), False)[1])

    def create(self, role):
        win = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
        win.set_title("Muisland")
        win.set_wmclass("muisland", "Muisland")
        win.set_icon_name("io.github.muhameho.Muisland")
        if self.layer:
            GtkLayerShell.init_for_window(win)
            GtkLayerShell.set_namespace(win, "muisland-" + role)
            GtkLayerShell.set_layer(win, GtkLayerShell.Layer.OVERLAY)
            GtkLayerShell.set_exclusive_zone(win, 0)
            GtkLayerShell.set_anchor(win, GtkLayerShell.Edge.TOP, True)
            GtkLayerShell.set_anchor(win, GtkLayerShell.Edge.LEFT, True)
            GtkLayerShell.set_keyboard_mode(
                win,
                (
                    GtkLayerShell.KeyboardMode.ON_DEMAND
                    if role == "menu"
                    else GtkLayerShell.KeyboardMode.NONE
                ),
            )
        win.set_decorated(False)
        win.set_resizable(False)
        win.set_keep_above(True)
        win.set_skip_taskbar_hint(True)
        win.set_skip_pager_hint(True)
        win.set_app_paintable(True)
        screen = win.get_screen()
        visual = screen.get_rgba_visual()
        if visual:
            win.set_visual(visual)
        if role == "bubble":
            win.set_accept_focus(False)
            win.set_focus_on_map(False)
            win.set_type_hint(Gdk.WindowTypeHint.TOOLTIP)
        else:
            win.set_type_hint(Gdk.WindowTypeHint.UTILITY)
        manager = WebKit2.UserContentManager()
        manager.register_script_message_handler("muisland")
        manager.add_script(
            WebKit2.UserScript.new(
                "window.ISLAND_ROLE=" + json.dumps(role) + ";"
                # Without a compositor the transparent shadow margin would show as a frame.
                + "window.ISLAND_OPAQUE=" + json.dumps(not screen.is_composited()) + ";",
                WebKit2.UserContentInjectedFrames.TOP_FRAME,
                WebKit2.UserScriptInjectionTime.START,
                None,
                None,
            )
        )
        manager.connect(
            "script-message-received::muisland",
            lambda _m, result: self.message(role, result),
        )
        view = WebKit2.WebView.new_with_user_content_manager(manager)
        color = Gdk.RGBA()
        color.parse("rgba(0,0,0,0)")
        view.set_background_color(color)
        view.get_settings().set_enable_developer_extras(False)
        # UI sizing belongs to Muisland preferences, never browser page zoom.
        if hasattr(view.get_settings(), "set_enable_gestures"):
            view.get_settings().set_enable_gestures(False)
        gesture = Gtk.GestureZoom.new(view)
        gesture.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        gesture.connect(
            "begin", lambda g, _sequence: g.set_state(Gtk.EventSequenceState.CLAIMED)
        )
        self.zoom_gestures[role] = gesture
        view.set_zoom_level(1.0)
        view.connect(
            "notify::zoom-level",
            lambda v, _p: v.set_zoom_level(1.0) if v.get_zoom_level() != 1.0 else None,
        )
        view.connect(
            "scroll-event",
            lambda _v, event: bool(event.state & Gdk.ModifierType.CONTROL_MASK),
        )
        view.connect(
            "load-changed",
            lambda _v, event: (
                (self.loaded.add(role), self.resize_all())
                if event == WebKit2.LoadEvent.FINISHED
                else None
            ),
        )
        view.connect("decide-policy", self.policy)
        win.add(view)
        self.windows[role] = win
        self.views[role] = view
        win.connect("delete-event", lambda *_: (self.request_quit(), True)[1])
        win.connect("configure-event", lambda *_: self.configured(role))
        # Focus can follow the pointer on Linux. It is not an outside-click signal.
        # X11 observes button transitions; native layer-shell uses a click backdrop.
        if role in ("float", "menu"):
            view.add_events(
                Gdk.EventMask.BUTTON_PRESS_MASK
                | Gdk.EventMask.POINTER_MOTION_MASK
                | Gdk.EventMask.BUTTON_RELEASE_MASK
            )
            view.connect(
                "button-press-event", lambda _v, event: self.press(role, event)
            )
            view.connect(
                "motion-notify-event", lambda _v, event: self.motion(role, event)
            )
            view.connect("button-release-event", lambda _v, event: self.release(event))
        view.load_html(self.html, "file:///muisland/" + role)

    def policy(self, view, decision, kind):
        if kind == WebKit2.PolicyDecisionType.NAVIGATION_ACTION:
            uri = decision.get_navigation_action().get_request().get_uri()
            if not (uri == "about:blank" or uri.startswith("file:///muisland/")):
                decision.ignore()
                return True
        return False

    def eval(self, role, script):
        self.views[role].run_javascript(script, None, None, None)

    def push(self):
        try:
            self.sync_desktop_controls()
            self.scan_handoff()
            self.service.check_limits()
            state = self.service.state()
            alert = state.get("usage_alert")
            if alert and alert["id"] != getattr(self, "shown_usage_alert", None):
                self.shown_usage_alert = alert["id"]
                self.show_menu()
            state["version"] = globals().get("MUISLAND_VERSION", "development")
            state["desktop"] = {
                "autostart": autostart_path().exists(),
                "tray_supported": bool(self.indicator.props.connected if self.indicator else self.tray and self.tray.is_embedded()),
                "hotkey_supported": not self.wayland and not self.shortcut_failed,
                "backend": (
                    "Wayland layer shell"
                    if self.layer
                    else "Wayland managed window" if self.wayland else "X11 / XWayland"
                ),
            }
            state["handoff"] = {"copied":self.handoff_since is not None,"ready":self.handoff_ready,"folders":list(self.handoff_folders),"folder":self.service.settings.get("handoff_folder")}
            if hasattr(self.service, "startup_error"):
                state["error"] = self.service.startup_error
            for role in self.views:
                self.eval(role, "window.nativePush(" + json.dumps(state) + ")")
        except Exception:
            pass
        return True

    def scan_handoff(self):
        if self.handoff_since is None or self.handoff_ready or self.handoff_scanning or self.service.preview:
            return
        self.handoff_scanning = True
        since = self.handoff_since
        def scan():
            try:
                roots = [Path.home()]
                selected = self.service.settings.get("handoff_folder")
                if selected and not Path(selected).is_relative_to(Path.home()):
                    roots.insert(0,Path(selected))
                found = discover_handoffs(since,roots)
                def apply():
                    if self.handoff_since == since:
                        self.handoff_folders = sorted(set(self.handoff_folders + found))
                    self.handoff_scanning = False
                    return False
                GLib.idle_add(apply)
            except (ValueError,OSError):
                self.handoff_scanning = False
        threading.Thread(target=scan,daemon=True).start()

    def handoff_action(self, action, data):
        arabic = self.service.settings.get("language") == "ar"
        if action == "handoff_dismiss":
            self.handoff_since = None
            self.handoff_folders = []
            self.handoff_ready = False
        elif action in ("handoff_copy", "handoff_continue"):
            text = HANDOFF_REQUEST if action == "handoff_copy" else CONTINUE_REQUEST
            if arabic:
                text = ("سأبدّل حساب Claude وأكمل هذه المهمة في جلسة Cowork جديدة. احفظ ملف HANDOFF.md في المستوى الأعلى لمجلد العمل يتضمن الهدف، وما تم إنجازه والملفات التي تغيّرت، وما تبقّى كقائمة مهام، والقرارات والقيود وأوامر وروابط المتابعة. اجعله مكتفيًا بذاته وأكد بعد الحفظ فقط." if action == "handoff_copy" else "اقرأ HANDOFF.md في هذا المجلد وتابع المهمة من حيث توقفت. لخّص الوضع الحالي في سطرين ثم أكمل أول بند لم يُنجز وحدّث الملف مع إنجاز المهام.")
            Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).set_text(text,-1)
            if action == "handoff_copy" and self.handoff_since is None:
                self.handoff_since = time.time()
                self.handoff_folders = []
                self.handoff_ready = False
        elif action == "handoff_choose":
            chooser = Gtk.FileChooserDialog(title="اختر مجلد المهمة" if arabic else "Choose the task folder", transient_for=self.windows["menu"], action=Gtk.FileChooserAction.SELECT_FOLDER)
            chooser.add_buttons(Gtk.STOCK_CANCEL,Gtk.ResponseType.CANCEL,Gtk.STOCK_OPEN,Gtk.ResponseType.OK)
            try:
                if chooser.run() == Gtk.ResponseType.OK:
                    folder = str(Path(chooser.get_filename()).resolve(strict=True))
                    self.service.handle("settings",{"handoff_folder":folder})
            finally:
                chooser.destroy()
        elif action == "handoff_open":
            folders = self.handoff_folders or [self.service.settings.get("handoff_folder")]
            index = data.get("index",0)
            if not isinstance(index,int) or index < 0 or index >= len(folders) or not folders[index]:
                raise ValueError("Choose a project folder first")
            if not self.service.preview:
                Gio.AppInfo.launch_default_for_uri(cowork_link(folders[index]),None)
        self.push()

    def sync_desktop_controls(self):
        settings = self.service.settings
        if self.indicator is None and AppIndicator and settings.get("tray", True):
            self.indicator = AppIndicator.Indicator.new("muisland", "io.github.muhameho.Muisland", AppIndicator.IndicatorCategory.APPLICATION_STATUS)
            self.indicator.set_title("Muisland")
        if self.indicator:
            self.indicator.set_status(AppIndicator.IndicatorStatus.ACTIVE if settings.get("tray", True) else AppIndicator.IndicatorStatus.PASSIVE)
            if self.tray_language != settings.get("language"):
                menu = self.build_tray_menu()
                self.indicator.set_menu(menu)
                self.indicator.set_secondary_activate_target(menu.get_children()[0])
                self.tray_language = settings.get("language")
        if self.tray is None and not self.indicator and not self.wayland and settings.get("tray", True):
            self.tray = Gtk.StatusIcon()
            self.tray.set_title("Muisland")
            self.tray.connect("activate", lambda *_: self.show_menu())
            self.tray.connect("popup-menu", self.tray_menu)
        if self.tray or self.indicator:
            if self.tray:
                self.tray.set_visible(settings.get("tray", True))
            current = next((a for a in self.service.state()["accounts"] if a["active"]), None)
            usage = (current or {}).get("usage") or {}
            values = [usage.get(window) for window in ("session", "weekly")]
            key = (self.service.settings["provider"], repr(values))
            if self.tray_key != key:
                surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, 32, 32)
                context = cairo.Context(surface)
                for radius, window in zip((9, 14), values):
                    context.set_line_width(3)
                    context.set_source_rgba(.5, .5, .6, .3)
                    context.arc(16,16,radius,0,math.tau); context.stroke()
                    percent = (window or {}).get("used", 0)
                    context.set_source_rgb(*((1,.35,.4) if percent >= 84 else (1,.7,.28) if percent >= 75 else (.55,.48,1)))
                    context.arc(16,16,radius,-math.pi/2,-math.pi/2+math.tau*max(0,min(100,percent))/100); context.stroke()
                if self.indicator:
                    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "muisland/tray"
                    cache.mkdir(parents=True, exist_ok=True, mode=0o700)
                    import hashlib
                    icon = cache / (hashlib.sha256(repr(key).encode()).hexdigest()[:16] + ".png")
                    surface.write_to_png(str(icon))
                    self.indicator.set_icon_full(str(icon),"Muisland usage")
                    if self.tray_icon_path and self.tray_icon_path != icon:
                        self.tray_icon_path.unlink(missing_ok=True)
                    self.tray_icon_path = icon
                else:
                    self.tray.set_from_pixbuf(Gdk.pixbuf_get_from_surface(surface,0,0,32,32))
                    self.tray.set_tooltip_text("Muisland · " + self.service.settings["provider"].title())
                self.tray_key = key
        want_shortcut = settings.get("hotkey", True) and not self.wayland and not self.service.preview
        if want_shortcut and self.shortcut is None and not self.shortcut_failed:
            self.shortcut = subprocess.Popen([sys.executable,"-u","-c",X11_SHORTCUT], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            GLib.io_add_watch(self.shortcut.stdout, GLib.IO_IN | GLib.IO_HUP, self.shortcut_event)
        elif not want_shortcut and self.shortcut is not None:
            self.shortcut.terminate()
            self.shortcut = None
            self.shortcut_failed = False
        if not self.open:
            if self.in_tray or not settings.get("show_island", True):
                self.windows["float"].hide()
            else:
                self.windows["float"].show_all()

    def shortcut_event(self, stream, condition):
        if condition & GLib.IO_HUP:
            if self.shortcut is not None and stream is self.shortcut.stdout:
                self.shortcut = None
                self.shortcut_failed = True
            return False
        line = stream.readline().strip()
        if line == b"toggle":
            self.close_menu() if self.open else self.show_menu()
        return True

    def build_tray_menu(self):
        menu = Gtk.Menu()
        arabic = self.service.settings.get("language") == "ar"
        for label, action in [(("فتح Muisland" if arabic else "Open Muisland"), self.show_menu), (("إنهاء Muisland" if arabic else "Quit Muisland"), self.request_quit)]:
            item = Gtk.MenuItem(label=label)
            item.connect("activate", lambda _, action=action: action())
            menu.append(item)
        menu.show_all()
        return menu

    def tray_menu(self, icon, button, timestamp):
        menu = self.build_tray_menu()
        menu.popup(None,None,None,None,button,timestamp)

    def minimize_to_tray(self):
        self.in_tray = True
        self.close_menu()
        self.windows["float"].hide()
        self.windows["bubble"].hide()

    def area(self):
        display = Gdk.Display.get_default()
        x, y = self.floating
        monitor = (
            display.get_monitor_at_point(x, y)
            or display.get_primary_monitor()
            or display.get_monitor(0)
        )
        return monitor.get_geometry() if self.layer else monitor.get_workarea()

    def resize_all(self):
        s = self.service.settings
        area = self.area()
        for role, w, h, k in [
            (
                "float",
                76 if s["circle"] else 240,
                76 if s["circle"] else 64,
                s["float_scale"],
            ),
            ("menu", 420, 628, s["menu_scale"]),
            ("bubble", 312, 246, s["bubble_scale"]),
        ]:
            k = min(k, (area.width - 16) / w, (area.height - 16) / h)
            self.scales[role] = k
            width, height = max(1, round(w * k)), max(1, round(h * k))
            self.placed[role] = (width, height)
            self.windows[role].set_size_request(width, height)
            self.windows[role].set_default_size(width, height)
            self.windows[role].resize(width, height)
            self.eval(
                role,
                "window.nativeScale=" + str(k) + ";document.body.style.zoom=" + str(k),
            )

    def position(self, role, x, y):
        win = self.windows[role]
        if self.layer:
            display = Gdk.Display.get_default()
            monitor = display.get_monitor_at_point(
                *self.floating
            ) or display.get_monitor(0)
            geometry = monitor.get_geometry()
            if self.layer_monitors.get(role) != monitor:
                GtkLayerShell.set_monitor(win, monitor)
                self.layer_monitors[role] = monitor
            GtkLayerShell.set_margin(
                win, GtkLayerShell.Edge.LEFT, max(0, int(x - geometry.x))
            )
            GtkLayerShell.set_margin(
                win, GtkLayerShell.Edge.TOP, max(0, int(y - geometry.y))
            )
        elif not self.wayland:
            win.move(int(x), int(y))

    def move_float(self):
        if self.wayland and not self.layer:
            return
        area = self.area()
        self.floating = clamped_position(
            self.floating,
            self.placed["float"],
            (area.x, area.y, area.width, area.height),
        )
        self.position("float", *self.floating)
        if self.position_timer:
            GLib.source_remove(self.position_timer)
        self.position_timer = GLib.timeout_add(600, self.save_position)

    def save_position(self):
        self.position_timer = 0
        if not hasattr(self.service, "startup_error") and list(
            self.floating
        ) != self.service.settings.get("position"):
            try:
                self.service.handle("position", {"position": list(self.floating)})
            except Exception:
                pass
        return False

    def reset_position(self):
        display = Gdk.Display.get_default()
        monitor = display.get_primary_monitor() or display.get_monitor(0)
        area = monitor.get_workarea()
        self.floating = (area.x + 40, area.y + 60)
        self.close_menu()
        self.resize_all()
        self.move_float()
        self.windows["float"].show_all()
        return False

    def monitors_changed(self):
        for backdrop in self.backdrops:
            backdrop.destroy()
        self.backdrops = []
        self.resize_all()
        self.move_float()
        if self.open:
            self.show_menu()
        else:
            self.windows["bubble"].hide()
        return False

    def configured(self, role):
        if self.clamping:
            return False
        win = self.windows[role]
        if role == "float" and not self.wayland and win.get_visible():
            self.floating = win.get_position()
            self.clamping = True
            self.move_float()
            self.clamping = False
        if win.get_window():
            w, h = win.get_size()
            radius = (
                min(w, h) // 2
                if role == "float" and self.service.settings["circle"]
                else min(30, w // 2, h // 2)
            )
            rects = []
            for y in range(h):
                dy = max(radius - y - 0.5, y + 0.5 - (h - radius), 0)
                inset = (
                    math.ceil(radius - math.sqrt(max(0, radius * radius - dy * dy)))
                    if dy
                    else 0
                )
                rects.append(cairo.RectangleInt(inset, y, max(1, w - inset * 2), 1))
            win.get_window().input_shape_combine_region(cairo.Region(rects), 0, 0)
        return False

    def fade(self, role, show):
        previous = self.fades.pop(role, None)
        if previous:
            GLib.source_remove(previous)
        win = self.windows[role]
        start = time.monotonic()
        initial = win.get_opacity() if win.get_visible() else 0.0
        target = 1.0 if show else 0.0
        if show:
            win.show_all()
        if self.service.settings["reduced_motion"]:
            win.set_opacity(target)
            if not show:
                win.hide()
            return

        def tick():
            t = min(1.0, (time.monotonic() - start) / 0.18)
            win.set_opacity(initial + (target - initial) * (1 - (1 - t) ** 3))
            if t >= 1:
                self.fades.pop(role, None)
                if not show:
                    win.hide()
                return False
            return True

        self.fades[role] = GLib.timeout_add(16, tick)

    def pointer_buttons(self):
        pointer = Gdk.Display.get_default().get_default_seat().get_pointer()
        root = Gdk.get_default_root_window()
        if root is None or pointer is None:
            return 0, 0, 0
        result = root.get_device_position(pointer)
        return result[-3], result[-2], int(result[-1]) & 0x1F00

    def prepare_outside_click(self):
        if not self.wayland:
            self.outside_buttons = self.pointer_buttons()[2]
        elif self.layer:
            if not self.backdrops:
                display = Gdk.Display.get_default()
                for index in range(display.get_n_monitors()):
                    backdrop = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
                    backdrop.set_decorated(False)
                    backdrop.set_accept_focus(False)
                    backdrop.set_app_paintable(True)
                    visual = backdrop.get_screen().get_rgba_visual()
                    if visual:
                        backdrop.set_visual(visual)
                    GtkLayerShell.init_for_window(backdrop)
                    GtkLayerShell.set_namespace(backdrop, "muisland-outside-click")
                    GtkLayerShell.set_layer(backdrop, GtkLayerShell.Layer.OVERLAY)
                    GtkLayerShell.set_monitor(backdrop, display.get_monitor(index))
                    GtkLayerShell.set_keyboard_mode(
                        backdrop, GtkLayerShell.KeyboardMode.NONE
                    )
                    GtkLayerShell.set_exclusive_zone(backdrop, 0)
                    for edge in (
                        GtkLayerShell.Edge.TOP,
                        GtkLayerShell.Edge.BOTTOM,
                        GtkLayerShell.Edge.LEFT,
                        GtkLayerShell.Edge.RIGHT,
                    ):
                        GtkLayerShell.set_anchor(backdrop, edge, True)

                    def transparent(_widget, context):
                        context.set_operator(cairo.OPERATOR_SOURCE)
                        context.set_source_rgba(0, 0, 0, 0)
                        context.paint()
                        return True

                    backdrop.connect("draw", transparent)
                    backdrop.add_events(Gdk.EventMask.BUTTON_PRESS_MASK)
                    backdrop.connect(
                        "button-press-event", lambda *_: (self.close_menu(), True)[1]
                    )
                    self.backdrops.append(backdrop)
            # Map below the menu, then remap the menu above the click surfaces.
            self.windows["menu"].hide()
            for backdrop in self.backdrops:
                backdrop.show_all()

    def watch_outside_click(self):
        floating = bool(self.down and self.down[0] == "float")
        if not self.open and not floating:
            return True
        try:
            x, y, buttons = self.pointer_buttons()
            if floating and not self.wayland:
                self.update_float_drag(x, y)
                if not buttons & int(Gdk.ModifierType.BUTTON1_MASK):
                    self.release()
            pressed = buttons & ~self.outside_buttons
            self.outside_buttons = buttons
            if self.open and pressed:
                win = self.windows["menu"]
                mx, my = win.get_position()
                width, height = win.get_size()
                if not (mx <= x < mx + width and my <= y < my + height):
                    self.close_menu()
        except (TypeError, AttributeError):
            pass
        return True

    def show_menu(self):
        self.in_tray = False
        self.prepare_outside_click()
        self.open = True
        self.windows["bubble"].hide()
        self.windows["float"].hide()
        self.resize_all()
        if not self.wayland or self.layer:
            area = self.area()
            fw, _ = self.placed["float"]
            w, h = self.placed["menu"]
            x, y = self.floating
            self.position(
                "menu",
                max(area.x + 8, min(x + fw // 2 - w // 2, area.x + area.width - w - 8)),
                max(area.y + 8, min(y, area.y + area.height - h - 8)),
            )
        self.fade("menu", True)
        self.windows["menu"].present()
        self.push()
        # Plays the panel's opening morph and drops half-finished flows.
        self.eval("menu", "window.nativeOpen&&window.nativeOpen()")

    def close_menu(self):
        self.service.usage_alert = None
        if not self.open:
            return
        self.open = False
        for backdrop in self.backdrops:
            backdrop.hide()
        if not self.service.busy:
            self.service.handle("discard")
        self.fade("menu", False)
        self.resize_all()
        self.move_float()
        if self.service.settings.get("show_island", True) and not self.in_tray:
            self.windows["float"].show_all()
        else:
            self.windows["float"].hide()
        self.windows["float"].set_opacity(1.0)
        self.push()

    def hover(self, inside):
        if self.down or self.dragging:
            return
        if self.hide_source:
            GLib.source_remove(self.hide_source)
            self.hide_source = 0
        if inside and not self.open and self.service.settings["circle"]:
            self.resize_all()
            if not self.wayland or self.layer:
                area = self.area()
                x, y = self.floating
                fw, fh = self.placed["float"]
                bw, bh = self.placed["bubble"]
                right = x + fw / 2 < area.x + area.width / 2
                bx = x + fw + 8 if right else x - bw - 8
                by = max(
                    area.y + 8,
                    min(y + fh // 2 - bh // 2, area.y + area.height - bh - 8),
                )
                self.position(
                    "bubble", max(area.x + 8, min(bx, area.x + area.width - bw - 8)), by
                )
            if not self.windows["bubble"].get_visible():
                self.eval(
                    "bubble",
                    "(()=>{const b=document.querySelector('.bubble');if(b){b.style.animation='none';void b.offsetWidth;b.style.animation='';}})()",
                )
                self.fade("bubble", True)
            self.push()
        elif not inside:
            self.hide_source = GLib.timeout_add(
                280,
                lambda: (
                    self.fade("bubble", False),
                    setattr(self, "hide_source", 0),
                    False,
                )[2],
            )

    def press(self, role, event):
        scale = self.scales[role]
        if event.button == 1 and (
            role == "float" or event.y / scale < 50 and event.x / scale < 300
        ):
            self.drag_sequence += 1
            self.dragging = False
            self.drag_anchor = self.floating
            self.down = (role, event.x_root, event.y_root, event.time, event.x, event.y)
            self.windows["bubble"].hide()
            # GTK owns floating pointer input. WebKit must not turn it into a
            # cancelled DOM click/gesture when fast movement leaves the circle.
            return role == "float"
        return False

    def update_float_drag(self, x, y):
        if not self.down or self.down[0] != "float":
            return
        dx, dy = x - self.down[1], y - self.down[2]
        if self.dragging or math.hypot(dx, dy) > 4:
            self.dragging = True
            self.floating = (
                self.drag_anchor[0] + int(dx),
                self.drag_anchor[1] + int(dy),
            )
            self.move_float()

    def apply_layer_motion(self):
        self.layer_motion_source = 0
        if self.layer_motion and self.down and self.down[0] == "float":
            x, y = self.layer_motion
            dx, dy = x - self.down[4], y - self.down[5]
            if self.dragging or math.hypot(dx, dy) > 4:
                self.dragging = True
                self.floating = (self.floating[0] + int(dx), self.floating[1] + int(dy))
                self.move_float()
        self.layer_motion = None
        return False

    def motion(self, role, event):
        if self.down and self.down[0] == "float":
            if self.layer:
                self.layer_motion = (event.x, event.y)
                if not self.layer_motion_source:
                    self.layer_motion_source = GLib.timeout_add(
                        16, self.apply_layer_motion
                    )
            else:
                self.update_float_drag(event.x_root, event.y_root)
            return True
        if (
            self.down
            and self.down[0] == role
            and math.hypot(event.x_root - self.down[1], event.y_root - self.down[2]) > 4
        ):
            self.dragging = True
            self.windows[role].begin_move_drag(
                1, int(event.x_root), int(event.y_root), event.time
            )
            self.down = None
            sequence = self.drag_sequence
            GLib.timeout_add(50, lambda: self.drag_finished(sequence))
        return False

    def drag_finished(self, sequence=None):
        if sequence is not None and sequence != self.drag_sequence:
            return False
        pointer = Gdk.Display.get_default().get_default_seat().get_pointer()
        mask = self.windows["float"].get_window().get_device_position(pointer)[-1]
        if mask & Gdk.ModifierType.BUTTON1_MASK:
            return True
        self.down = None
        self.dragging = False
        self.save_position()
        return False

    def release(self, event=None):
        floating = bool(self.down and self.down[0] == "float")
        if floating:
            if self.layer and self.layer_motion:
                self.apply_layer_motion()
            elif event is not None:
                self.update_float_drag(event.x_root, event.y_root)
        clicked = floating and not self.dragging
        self.down = None
        self.dragging = False
        self.layer_motion = None
        self.save_position()
        if clicked:
            self.show_menu()
        return floating

    def backup_dialog(self, exporting):
        language = self.service.settings.get("language", "auto")
        arabic = str(language if language != "auto" else os.environ.get("LANG", "en")).startswith("ar")
        title = ("تصدير نسخة احتياطية مشفرة" if exporting else "استيراد نسخة احتياطية") if arabic else ("Export encrypted backup" if exporting else "Import backup")
        chooser = Gtk.FileChooserDialog(title=title, transient_for=self.windows["menu"], action=Gtk.FileChooserAction.SAVE if exporting else Gtk.FileChooserAction.OPEN)
        chooser.add_buttons(Gtk.STOCK_CANCEL, Gtk.ResponseType.CANCEL, Gtk.STOCK_SAVE if exporting else Gtk.STOCK_OPEN, Gtk.ResponseType.OK)
        file_filter = Gtk.FileFilter()
        file_filter.set_name("MuIsland Linux backup (*.muisland)")
        file_filter.add_pattern("*.muisland")
        chooser.add_filter(file_filter)
        if exporting:
            chooser.set_current_name("accounts-linux.muisland")
        try:
            if chooser.run() != Gtk.ResponseType.OK:
                return None
            path = chooser.get_filename()
        finally:
            chooser.destroy()
        dialog = Gtk.Dialog(title=title, transient_for=self.windows["menu"], modal=True)
        dialog.add_buttons(Gtk.STOCK_CANCEL, Gtk.ResponseType.CANCEL, Gtk.STOCK_OK, Gtk.ResponseType.OK)
        content = dialog.get_content_area()
        content.set_spacing(10)
        content.set_border_width(18)
        note = Gtk.Label(label=("كلمة سر النسخة الاحتياطية · 8 أحرف على الأقل" if arabic else "Backup password · at least 8 characters"))
        content.pack_start(note, False, False, 0)
        password, confirm = Gtk.Entry(), Gtk.Entry()
        password.set_visibility(False)
        password.set_max_length(1024)
        content.pack_start(password, False, False, 0)
        if exporting:
            confirm.set_visibility(False)
            confirm.set_max_length(1024)
            confirm.set_placeholder_text("تأكيد كلمة السر" if arabic else "Confirm password")
            content.pack_start(confirm, False, False, 0)
        show = Gtk.CheckButton(label="إظهار كلمة السر" if arabic else "Show password")
        show.connect("toggled", lambda button: (password.set_visibility(button.get_active()), confirm.set_visibility(button.get_active())))
        content.pack_start(show, False, False, 0)
        error = Gtk.Label()
        content.pack_start(error, False, False, 0)
        dialog.show_all()
        try:
            while dialog.run() == Gtk.ResponseType.OK:
                value = password.get_text()
                if len(value) < 8:
                    error.set_text("استخدم 8 أحرف على الأقل" if arabic else "Use at least 8 characters.")
                elif exporting and value != confirm.get_text():
                    error.set_text("كلمتا السر غير متطابقتين" if arabic else "Passwords do not match.")
                else:
                    return dict(path=path, password=value)
            return None
        finally:
            password.set_text("")
            confirm.set_text("")
            dialog.destroy()

    def message(self, role, result):
        try:
            message = json.loads(result.get_js_value().to_string())
            number = message["id"]
            action = message["action"]
            data = message.get("data", {})
            self.requests += 1
        except (ValueError, KeyError):
            return

        def answer(ok, value):
            self.eval(
                role,
                "window.nativeResult("
                + str(int(number))
                + ","
                + ("true" if ok else "false")
                + ","
                + json.dumps(value)
                + ")",
            )

        if action == "view":
            if not self.dragging:
                self.show_menu() if data.get("view") == "menu" else self.close_menu()
            answer(True, {})
            return
        if action == "hover":
            self.hover(bool(data.get("inside")))
            answer(True, {})
            return
        if action == "quit":
            answer(True, {})
            self.request_quit()
            return
        if action == "retry-storage":
            try:
                self.service = Service(network=self.service.network)
                self.floating = tuple(self.service.settings.get("position", (100, 80)))
                self.resize_all()
                self.move_float()
                answer(True, self.service.state())
                self.push()
            except Exception:
                answer(
                    False,
                    "The desktop keyring is still locked or unavailable. Unlock it and retry; existing encrypted files were kept.",
                )
            return
        if action == "reset-position":
            self.reset_position()
            answer(True, {})
            return
        if action in ("handoff_copy", "handoff_continue", "handoff_choose", "handoff_open", "handoff_dismiss"):
            try:
                self.handoff_action(action,data)
                answer(True,dict(self.service.state(),handoff={"copied":self.handoff_since is not None,"ready":self.handoff_ready,"folders":list(self.handoff_folders),"folder":self.service.settings.get("handoff_folder")}))
            except (OSError,ValueError,GLib.Error):
                answer(False,"Could not open the project folder. Choose it again and retry.")
            return
        if action == "minimize":
            self.minimize_to_tray()
            answer(True, {})
            return
        if action == "autostart":
            try:
                if not self.service.preview:
                    set_autostart(bool(data.get("enabled")))
                answer(True, {})
                self.push()
            except OSError:
                answer(
                    False,
                    "Could not update desktop autostart. Check your config folder permissions.",
                )
            return
        if hasattr(self.service, "startup_error") and action != "state":
            answer(False, self.service.startup_error)
            return

        if action in ("backup_export", "backup_import"):
            with self.service.lock:
                if self.service.busy or self.service.preview:
                    answer(False, "Wait for the current action" if self.service.busy else "Account backup is available outside preview mode")
                    return
                self.service.busy = True
            try:
                data = self.backup_dialog(action == "backup_export")
            finally:
                self.service.busy = False
            if data is None:
                answer(True, dict(self.service.state(), backup_cancelled=True))
                return

        def work():
            try:
                value = self.service.handle(action, data)
                if not self.open and not self.service.busy:
                    self.service.handle("discard")
                extra = {key: value[key] for key in ("notice", "terminal_busy", "terminal_only", "codex_setup_required", "codex_launch_failed") if key in value} if isinstance(value, dict) else {}
                if not (isinstance(value, dict) and "folder" in value):
                    value = self.service.state()
                if extra:
                    value.update(extra)
                switched_handoff = (action == "switch" and self.service.settings["provider"] == "claude" and self.service.switches_desktop("claude") and self.handoff_since is not None and not extra.get("terminal_busy"))
                def finish_handoff():
                    if switched_handoff:
                        self.handoff_ready = True
                        self.handoff_action("handoff_continue",{})
                        folders = self.handoff_folders or [self.service.settings.get("handoff_folder")]
                        if folders and folders[0]:
                            try:
                                self.handoff_action("handoff_open",{})
                            except (OSError,ValueError,GLib.Error):
                                pass
                GLib.idle_add(
                    lambda: (
                        finish_handoff(),
                        answer(True, value),
                        self.resize_all(),
                        self.push(),
                        False,
                    )[4]
                )
            except Exception as error:
                if not self.open and not self.service.busy:
                    self.service.handle("discard")
                # Error messages are ours or filesystem errors, never response bodies/auth JSON.
                text = (
                    str(error)
                    if isinstance(error, (ValueError, RuntimeError, FileNotFoundError))
                    else "The operation failed safely. Check app availability, permissions, or your desktop keyring."
                )
                GLib.idle_add(lambda: (answer(False, text), False)[1])
            finally:
                if action in ("backup_export", "backup_import"):
                    data["password"] = ""
                if self.quit_when_idle and not self.service.busy:
                    GLib.idle_add(self.request_quit)

        threading.Thread(target=work, daemon=True).start()

    def request_quit(self):
        if self.service.busy:
            self.quit_when_idle = True
            return False
        Gtk.main_quit()
        return False

    def refresh(self):
        if not self.polling:
            self.polling = True

            def work():
                try:
                    self.service.poll()
                finally:
                    self.polling = False
                    GLib.idle_add(self.push)

            threading.Thread(target=work, daemon=True).start()
        return True


if __name__ == "__main__":
    main()
