# Linux installation and desktop support

Muisland runs as a desktop application on Linux, with the same Claude/Codex profiles, usage polling, confirmations, themes, and independent size controls. Windows keeps its native Win32 renderer.

## MuIsland account and cross-platform sync

Open **Settings → MuIsland account** to create an account (email verification and an 8-character minimum password) or sign in to the same account used on another PC. **Start with my saved accounts and appearance** is on by default: it copies local sign-ins into the user's separate encrypted profile and retains the original local list. Signing out restores that local list without signing out of Claude or Codex.

The updated clients support Windows ↔ Linux and Linux ↔ Linux, including Ubuntu and the distributions supported below. **Sync saved sign-ins between my PCs** controls provider credentials separately from names and appearance. Use **Sync now** before moving between devices. Conflicting list edits require an explicit choice; a remote deletion cannot silently remove a linked local account.

Claude's cookies and Safe Storage cache are converted from the shared Windows-compatible wire format to the receiving Linux keyring. Install and open Claude Desktop once so its own Safe Storage secret exists, and unlock the Secret Service keyring. If that key is unavailable, the cloud copy is retained and the card reports what is needed; Codex restoration can still complete. Codex file authentication and saved Claude Code OAuth keys are portable without a new provider login while the sessions remain valid. Chats, projects and running tasks are outside this sync.

The remembered MuIsland session is encrypted in the local vault's `member.bin`; per-user profiles live below `users/muisland-3ddb8/`. Firebase receives encrypted account documents, never the plaintext saved provider sign-ins. Unsupported/app-bound formats and expired or revoked credentials still require local recovery or a fresh provider login. Tests cover real GTK/WebKit forms, a disposable Secret Service keyring and encrypted fixtures exchanged by the actual Rust and Python clients. Real provider sessions on two physical PCs have not been verified.

Version **0.8.1** brings the Windows 0.8 switching controls to the shared Linux runtime. This applies to the Ubuntu/Debian package, compiled archives, and `linux-any` on the other supported distributions. Close an older running Muisland instance before launching the update; opening its launcher again otherwise restores the existing process.

![Linux 0.8.1 General settings, with separate Terminal/Desktop/Both choices](images/linux-general.png)

The General page now includes independent **Terminal only / Desktop only / Both** controls for Claude and Codex, an isolated Codex Desktop launcher, tray usage rings, island visibility, and the keyboard shortcut. Backup & recovery also includes Code-tab session sharing. The account switch dialog includes Cowork handoff requests and project-folder selection. The same controls are available in Arabic with a mirrored layout.

Saved account cards and their details include **Open in browser**. Native Brave, Chrome, Edge and Chromium launchers are supported. Each account gets a separate persistent browser profile: Claude opens `claude.ai`, and Codex opens `chatgpt.com`. Sign in once on the source device if no synced website session exists. Reopening or renaming the card keeps that profile; Desktop and Terminal sign-ins are unchanged. Browser profiles stay in a local sibling `*.browser-profiles` directory. Supported Claude/ChatGPT session cookies sync separately with AES-256-GCM encryption when **Sync browser sessions between my PCs** is enabled in MuIsland account settings. A login downloads the encrypted snapshot; Open in browser applies it before opening the site. Browser sessions are outside offline account backups. Expired or device-bound sessions may still need provider verification. Close browser windows started by the older version once, then reopen the profile from MuIsland to enable the loopback-only session connection.

**General → Account switching** includes **Browser only**, plus **Open browser when switching** to combine the browser with Desktop, Terminal or both. Claude and Codex keep independent settings. Browser-only switches keep Desktop and Terminal sign-ins unchanged. Already-active Desktop/Terminal accounts can still open their browser profile when the additional browser option is on.

**Settings → Backup & recovery** also offers **Export encrypted backup** and **Import backup**, whether signed in to MuIsland or using the local list. Export includes all saved accounts in the current profile, protected by a separate password of at least 8 characters using AES-256-GCM and PBKDF2-HMAC-SHA256 with 600,000 iterations. Import keeps existing accounts and skips duplicates. It works offline and never includes your MuIsland login session. Linux and Windows offline archive formats are separate; use automatic MuIsland sync for migration between systems. Sync starts during login and after restored accounts are detected.

![Actual Linux WebKitGTK interface with sample accounts: accounts, settings, and the Arabic right-to-left layout in the Daylight theme](images/linux.png)

## Ubuntu / Debian package

Download the `.deb` for your architecture and Ubuntu baseline from [the build artifacts](https://github.com/muhameho/Muisland/actions/workflows/build.yml), extract the artifact ZIP, then run:

```bash
sudo apt install ./muisland_0.8.1_amd64.deb
```

Open **Muisland** in your application launcher. Installing with `apt` resolves runtime dependencies. An unlocked desktop Secret Service keyring (GNOME Keyring, or an equivalent provider) is required for encrypted profiles. Installing a keyring package does not silently unlock or migrate an existing keyring.

Ubuntu 22.04 and 24.04 build jobs exercise their own system Python, GTK, WebKitGTK, Secret Service, X11 and headless Wayland environments. Additional runtime jobs cover Debian 12, Fedora 44, Arch rolling, openSUSE Tumbleweed, and Alpine 3.23 (musl). Pick the 22.04 build for its older glibc baseline. Compiled launchers are x86-64; the **linux-any** archive has no architecture-specific launcher and uses the target machine’s native Python/GTK libraries. Other CPU architectures have not been separately tested on hardware.

## Portable archive / other distributions

The **linux-any** archive contains the GTK/Python application instead of a glibc-linked launcher. It uses the distribution's system libraries and runs on supported CPU architectures, including ARM64, without rebuilding Rust. It still needs Python 3.10+ and the runtime packages below; it is not a bundle of those libraries.

Its dependency helper prints the distro-specific package command by default. Installation is opt-in:

```bash
bash dependencies.sh           # show the native package-manager recipe
bash dependencies.sh --install # install system packages (root/sudo)
bash install.sh                # install Muisland for the current user
```

Recipes cover Ubuntu/Debian derivatives, Fedora, Arch derivatives, openSUSE, and Alpine. Unknown distribution IDs are reported with manual requirements rather than guessed. XWayland and an unlocked Secret Service keyring are installed/configured by the system; the helper does not disable sandboxing or weaken credential storage.

Install the equivalent runtime packages first:

```bash
# Ubuntu / Debian
sudo apt install python3 python3-gi python3-gi-cairo python3-cryptography \
  gir1.2-gtk-3.0 gir1.2-webkit2-4.1 libsecret-tools gnome-keyring \
  gir1.2-gtklayershell-0.1 xwayland
```

Other distributions need Python 3.10+, PyGObject with Cairo, GTK 3, WebKitGTK 4.1 (4.0 also accepted by the runtime), Python cryptography, libsecret's `secret-tool`, and a desktop Secret Service provider. Native layer-shell desktops additionally need the GTK Layer Shell introspection typelib. Distribution package names differ; the Ubuntu package cannot be installed with Fedora/Arch package managers. Use **linux-any** on those families. The compiled x86-64 archive remains available for glibc systems; **linux-any** is the option for musl systems such as Alpine.

Extract `muisland-0.8.1-linux-any.tar.gz`, open a terminal in its folder, then:

```bash
./muisland --check-env
bash install.sh
```

The installer places the binary under `~/.local/bin` and the launcher/icon under `$XDG_DATA_HOME` (normally `~/.local/share`). It needs no root privileges and quotes launcher paths, including paths containing spaces. Uninstall with `bash install.sh --uninstall`; encrypted account profiles and local backups are retained.

## Desktop behaviour

| Desktop session | Window integration |
| --- | --- |
| X11 (GNOME, KDE, Xfce, etc.) | Floating window, normal drag, separate hover card, monitor clamping and position restore. The window manager controls always-on-top policy. |
| Ubuntu/GNOME Wayland with XWayland | Automatically uses the GTK X11 backend when `DISPLAY` is available. No GNOME Shell extension is required. |
| KDE / Sway / wlroots native Wayland | Set `GDK_BACKEND=wayland`; GTK Layer Shell anchors the circle, menu and hover card, with a draggable circle and keyboard focus only for the menu. |
| Native Wayland without layer-shell support or XWayland | Managed-window fallback. Absolute positioning and always-on-top cannot be guaranteed by an ordinary client. |

GTK Layer Shell [does not support GNOME-on-Wayland](https://github.com/wmww/gtk-layer-shell#supported-desktops). XWayland is the supported Ubuntu GNOME route for full floating placement. This is a compositor constraint, not something a theme or packaging change can remove. Native layer-shell geometry is tested on headless Sway; it has not been visually validated on every KDE/wlroots desktop.

## Everyday controls

- Open the application launcher entry again to open the existing island; it does not start a duplicate instance.
- **Preferences → Start with desktop** enables standard XDG autostart. It starts collapsed and can be disabled from the same control.
- **Preferences → Reset floating position** or the launcher's **Reset floating position** action returns the circle to the primary display.
- The last floating location is encrypted with settings. Disconnecting a monitor or changing its bounds clamps the island to an available display.
- Circle/pill size, menu size and hover card size remain independent. On a small monitor the effective rendering scale is capped to keep the menu usable.
- **General → Show tray icon** uses Ayatana/AppIndicator when available and falls back to a GTK status icon. Ubuntu needs `gir1.2-ayatanaappindicator3-0.1` and its desktop's indicator support. On desktops without a tray host, reopen Muisland from its launcher or `muisland --show` after minimizing it. The native Wayland compositor controls global shortcuts; bind `muisland --show` in its shortcut settings. Ctrl+Alt+M is registered directly on X11 when the shortcut is available.
- Keyring errors appear inside Muisland. Unlock the original desktop keyring and choose **Retry keyring**. Existing encrypted profiles never cause a replacement encryption key to be generated if the original key is missing.

Terminal commands:

```bash
muisland --show
muisland --reset-position
muisland --quit
muisland --preview         # invented accounts; no credential access or network
muisland --check-env       # runtime imports; no credential access
```

## Claude / Codex

Install and sign in to each provider separately before saving its account in Muisland. Claude Desktop discovery supports its standard config directories and `MUISLAND_CLAUDE_CONFIG`; a custom launch path can be provided with `MUISLAND_CLAUDE_BIN`.

Claude Save/Switch requests a normal exit, waits, snapshots or restores authentication, and reopens the app when appropriate. Unsaved work or local tasks can stop; review the in-island confirmation. Local checkpoints recover into a separate folder and do not overwrite live work.

Codex requires file-based ChatGPT sign-in and an installed Codex CLI (`PATH` or `MUISLAND_CODEX_BIN`). It uses the official app-server quota method. Switching changes the auth cache for new sessions; existing Codex processes must restart. Chat ownership and account-bound cloud data do not move between accounts.

Choose **General → Open Codex Desktop** once to separate Desktop authentication, then launch it from that button or **Codex Desktop (Muisland)** in the application launcher. Terminal keeps its existing `CODEX_HOME`; Desktop uses `$XDG_DATA_HOME/muisland/codex-desktop-home`. Desktop/Terminal/Both switches update only the chosen sign-ins, and Undo restores those same homes. Existing sessions and working-data directories are linked into the Desktop home; authentication files remain separate and private. Configuration files are copied on first setup. Terminals opened inside the isolated Desktop inherit its home; use a separate system terminal for the independent CLI account.

Codex Desktop must be installed separately. Discovery checks running Electron Desktop processes, known desktop executables, and `MUISLAND_CODEX_DESKTOP_BIN`. Set the latter to an absolute executable or AppImage path for a custom installation. The CLI executable is never treated as Desktop. Desktop switching requests SIGTERM and waits, including when only a tray process remains; it never uses SIGKILL. If Desktop cannot reopen, use the retry button or the General launcher. If an instance was opened through an original, nonisolated launcher, Terminal switching stops before changing credentials and asks you to open the isolated Desktop first.

**Claude Terminal only** switches the saved CLI credentials without closing or changing Claude Desktop. **Desktop only** leaves the CLI sign-in untouched. **Both** changes both when the terminal profile has been saved. Sign in once per account using `claude /login`, then save that account while Terminal/Both is selected. Existing CLI sessions are asked to close and reopen in the same folders; a session that refuses to exit blocks the switch. Cowork handoff copies a request to save `HANDOFF.md`, watches ordinary project folders under your home directory, and offers a folder picker for projects elsewhere. After a Desktop switch it copies the continuation request and opens the selected project through Claude's URI handler.

Muisland's own profiles and backups use authenticated encryption, with a random key in the user's desktop keyring. There is no plaintext fallback. Stored Claude session encryption must be a supported Chromium v10/v11 format; unknown formats fail without changing credentials. A real signed-in Claude Linux session still needs end-to-end validation; automated provider tests use disposable fixtures and never log in or close a real app.

## Build and verify

```bash
cargo test --locked
python3 -m unittest discover -s linux -v
bash build.sh --deb
bash build.sh --tar
bash build.sh --source # architecture-independent archive; no Rust compiler needed
dbus-run-session -- xvfb-run -a ./target/release/muisland --preview --smoke-test
```

The repository also contains isolated Secret Service and headless Sway test scripts. Run those in a disposable test session/container; they are CI checks, not commands required to use Muisland.


## Scope of compatibility

The automated matrix exercises real distro packages and isolated graphical sessions. It does not establish that every derivative, historical release, GPU driver, or desktop shell is supported. GNOME/KDE/Xfce/Cinnamon/MATE/Budgie on X11 or XWayland use the same GTK integration; native Wayland placement additionally requires the compositor's layer-shell protocol. Non-Linux systems and Linux systems missing Python 3.10+/GTK3/WebKitGTK are outside this runtime's requirements.

The **linux-any** package has no CPU-specific launcher, but each target still needs native dependencies from its own distribution. Hosted container tests currently run on x86-64. Other architectures are enabled by this packaging design and are not claimed as separately tested hardware.


## Claude usage diagnostics on Ubuntu

Saving a profile and reading its quota are separate operations. A usage error does not mean the saved login was deleted. The card now distinguishes local cache/keyring problems, expired sessions, network/TLS failures, and HTTP 401/403/429 without exposing service response bodies.

```bash
muisland --diagnose-usage
```

This command performs a local Claude-format check only. It prints fixed metadata: whether the profile/identity fields exist, the cache format marker (for example v10/v11), how many cached credentials exist and how many belong to the signed-in account, their scope names, whether a session cookie and Claude's local usage history are present, and whether a matching usage credential can be decoded. It never prints account IDs, paths, OAuth tokens, cache plaintext, or Safe Storage keys, and makes no network request.

Remote usage is polled every 75 seconds for the signed-in account and every five minutes for others, with increasing pauses after errors and full respect for HTTP 429 `Retry-After`. Occasional 429 responses are retried at the normal pace; pauses grow only when they persist. Current local samples are checked every background tick, including during remote cooldowns. Cookie-only Claude logins do not require an OAuth usage token to display a proven account/org-bound local sample. Local readings carry their source and age; reset times or missing weekly values are not invented. A rejected remote credential is reported separately.

To add a second Claude account, choose **Add account → Save** while the first is still signed in: Muisland reopens Claude at its sign-in screen without signing the saved account out. Do not use Claude's own Log out to change accounts; it ends the saved session, and a later switch then asks for a new sign-in. Sharing this report is enough to identify many Linux-specific failures; do not share config.json or auth tokens.

The expanded island closes on an outside button press, not on pointer-driven focus loss. X11/XWayland checks button transitions; native layer-shell uses a transparent click surface beneath the menu. Moving the pointer outside the menu keeps it open.


## 0.5.4 session and interface fixes

- Both Electron cookie layouts (`Cookies` and `Network/Cookies`) and their WAL/journal files are included in authentication snapshots. Old snapshots which omitted the root cookie file cannot reconstruct a cookie they never contained: save each signed-in account again with the updated version.
- Cookie-only Claude Desktop logins are recognised without requiring an OAuth usage token. Saving while signed out opens Claude for sign-in and does not overwrite a saved account. Preparing another account keeps an encrypted rollback copy and the existing Local State key.
- Local usage is accepted only when `os-entry-points.json` links the live account and organization, and the sample matches that organization and is newer than the entry-point record. It updates on background ticks, independently of HTTP backoff. Local readings are labelled, with their age; missing weekly/reset data is not invented.
- On Hyprland/Sway/River, Claude launched by Muisland uses `gnome-libsecret` when Muisland's own unlocked Secret Service key is available. This avoids Electron's unrecognised-desktop `basic_text` selection. Existing explicit secure choices are honoured via `MUISLAND_CLAUDE_PASSWORD_STORE=gnome-libsecret|kwallet|kwallet5|kwallet6`; `default` leaves the app's choice unchanged. Muisland does not select a plaintext backend.
- Browser pinch/Control-wheel/page zoom is blocked inside the island; independent size controls remain available. Floating pointer input is owned by GTK, with motion coalescing on layer-shell and absolute pointer tracking on X11, avoiding stale release timers stopping a new drag.
- Quit requests wait for a profile operation to finish. Save/Switch no longer clear unrelated server cooldowns. Windows requests normal Claude exit and does not terminate it automatically after four seconds.

Installation does not replace code already loaded by a running Python process. Quit the old Muisland when no Save/Switch is underway, install the new archive, and open the installed launcher. The Linux footer displays the version actually running. Do not use Claude's own Log out to add a second account; use Add account → Save and the in-island confirmation.
