//! Request Electron's own tray Quit action, including when no window is visible.
//! Never terminate a process or send input to an unrelated application.
use std::time::{Duration, Instant};
use windows::{
    core::VARIANT,
    Win32::{System::Com::*, UI::Accessibility::*},
};
use windows_sys::Win32::{
    Foundation::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub fn is_quit_label(label: &str) -> bool {
    let label = label.replace('&', "");
    let label = label
        .split('\t')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches(['…', '.'])
        .trim()
        .to_lowercase();
    matches!(
        label.as_str(),
        "quit"
            | "exit"
            | "quit codex"
            | "exit codex"
            | "quit chatgpt"
            | "exit chatgpt"
            | "quit claude"
            | "exit claude"
            | "خروج"
            | "إنهاء"
    )
}

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

unsafe fn invoke_native_quit(ids: &[u32]) -> bool {
    struct Search<'a> {
        ids: &'a [u32],
        invoked: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        let search = &mut *(data as *mut Search<'_>);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !search.ids.contains(&pid) {
            return 1;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if String::from_utf16_lossy(&class[..len.max(0) as usize]) != "#32768" {
            return 1;
        }
        let mut menu = 0;
        // MN_GETHMENU retrieves the HMENU of a native popup menu.
        if SendMessageTimeoutW(hwnd, 0x01e1, 0, 0, SMTO_ABORTIFHUNG, 500, &mut menu) == 0 {
            return 1;
        }
        let Some(command) = crate::profiles::quit_menu_command(menu as HMENU, 0) else {
            return 1;
        };
        for position in 0..GetMenuItemCount(menu as HMENU) {
            if GetMenuItemID(menu as HMENU, position) != command {
                continue;
            }
            // Select within the verified popup, then let its modal menu loop
            // handle Enter. Electron uses TPM_RETURNCMD, so posting WM_COMMAND
            // to the owner bypasses the actual selection and leaves it open.
            let mut result = 0;
            if SendMessageTimeoutW(
                hwnd,
                0x01e5, /* MN_SELECTITEM */
                position as WPARAM,
                0,
                SMTO_ABORTIFHUNG,
                100,
                &mut result,
            ) != 0
            {
                search.invoked = PostMessageW(hwnd, WM_KEYDOWN, 0x0d /* VK_RETURN */, 0) != 0;
            }
            break;
        }
        if search.invoked {
            0
        } else {
            1
        }
    }
    let mut search = Search {
        ids,
        invoked: false,
    };
    EnumWindows(Some(visit), (&mut search as *mut Search<'_>) as LPARAM);
    search.invoked
}

struct QuitAutomation {
    automation: IUIAutomation2,
    condition: IUIAutomationCondition,
    _com: Com,
}
impl QuitAutomation {
    unsafe fn new() -> windows::core::Result<Self> {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Com;
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(150)?;
        automation.SetTransactionTimeout(250)?;
        let condition = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_MenuItemControlTypeId.0),
        )?;
        Ok(Self {
            automation,
            condition,
            _com,
        })
    }
    unsafe fn invoke(&self, ids: &[u32]) -> windows::core::Result<bool> {
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
            let (ids, menus) = &mut *(data as *mut (&[u32], Vec<HWND>));
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if !ids.contains(&pid) || IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut class = [0u16; 64];
            let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            // Chromium Views menus are not Win32 #32768 menus. Avoid walking
            // every application's accessibility tree (or Claude's whole chat).
            let name = String::from_utf16_lossy(&class[..len.max(0) as usize]);
            if name == "#32768"
                || (name.starts_with("Chrome_WidgetWin_")
                    && GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == 0)
            {
                menus.push(hwnd);
            }
            1
        }
        let mut search = (ids, Vec::<HWND>::new());
        EnumWindows(
            Some(visit),
            (&mut search as *mut (&[u32], Vec<HWND>)) as LPARAM,
        );
        for hwnd in search.1 {
            let Ok(window) = self
                .automation
                .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd))
            else {
                continue;
            };
            if !window
                .CurrentProcessId()
                .is_ok_and(|pid| ids.contains(&(pid as u32)))
            {
                continue;
            }
            let Ok(items) = window.FindAll(TreeScope_Descendants, &self.condition) else {
                continue;
            };
            for j in 0..items.Length()? {
                let Ok(item) = items.GetElement(j) else {
                    continue;
                };
                if !item
                    .CurrentProcessId()
                    .is_ok_and(|pid| ids.contains(&(pid as u32)))
                    || !item
                        .CurrentIsOffscreen()
                        .is_ok_and(|offscreen| !offscreen.as_bool())
                    || !item
                        .CurrentIsEnabled()
                        .is_ok_and(|enabled| enabled.as_bool())
                    || !item
                        .CurrentName()
                        .is_ok_and(|name| is_quit_label(&name.to_string()))
                {
                    continue;
                }
                if item
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|invoke| invoke.Invoke())
                    .is_ok()
                {
                    return Ok(true);
                }
                if item
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                        UIA_LegacyIAccessiblePatternId,
                    )
                    .and_then(|legacy| legacy.DoDefaultAction())
                    .is_ok()
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

// Packaged Codex uses an Electron fork that prefixes the tray host class.
unsafe fn tray_hosts(ids: &[u32]) -> Vec<HWND> {
    let mut hosts = Vec::new();
    for name in [
        "Electron_NotifyIconHostWindow",
        "OwlElectron_NotifyIconHostWindow",
    ] {
        let class: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let mut host = std::ptr::null_mut();
        loop {
            host = FindWindowExW(std::ptr::null_mut(), host, class.as_ptr(), std::ptr::null());
            if host.is_null() {
                break;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(host, &mut pid);
            if ids.contains(&pid) {
                hosts.push(host);
            }
        }
    }
    hosts
}

pub fn request_quit(ids: &[u32]) -> bool {
    unsafe {
        // Initialize accessibility BEFORE showing a menu. Native and Chromium
        // menus must be checked together, without a three-second native-only wait.
        let automation = QuitAutomation::new().ok();
        // Electron's notify icon host uses WM_APP+1, with increasing icon ids.
        // Restrict the callback to a host belonging to the verified Desktop PIDs.
        // https://github.com/electron/electron/blob/main/shell/browser/ui/win/notify_icon_host.cc
        for host in tray_hosts(ids) {
            // Query the shell rather than assuming that the first icon still
            // exists. Recreating a Tray increments Electron's icon id.
            let mut icons = Vec::new();
            for icon in 2..=256 {
                let mut identifier: NOTIFYICONIDENTIFIER = std::mem::zeroed();
                identifier.cbSize = std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32;
                identifier.hWnd = host;
                identifier.uID = icon;
                let mut bounds: RECT = std::mem::zeroed();
                if Shell_NotifyIconGetRect(&identifier, &mut bounds) >= 0 {
                    icons.push(icon);
                }
            }
            // GUID icons and an unavailable Explorer may not resolve by id.
            // Different Electron versions start their IDs at 2 or 3.
            let fallback = icons.is_empty();
            if fallback {
                icons.extend([3, 2]);
            }
            for icon in icons {
                let mut owner = 0;
                GetWindowThreadProcessId(host, &mut owner);
                if !ids.contains(&owner) {
                    break;
                }
                AllowSetForegroundWindow(owner);
                if PostMessageW(host, WM_APP + 1, icon as WPARAM, WM_RBUTTONDOWN as LPARAM) == 0 {
                    continue;
                }
                std::thread::sleep(Duration::from_millis(20));
                let deadline = Instant::now()
                    + if fallback && icon == 3 {
                        Duration::from_millis(900)
                    } else {
                        Duration::from_secs(3)
                    };
                while Instant::now() < deadline {
                    if invoke_native_quit(ids) {
                        return true;
                    }
                    if automation
                        .as_ref()
                        .is_some_and(|a| a.invoke(ids).unwrap_or(false))
                    {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                // Dismiss only this verified app's menu before another icon.
                PostMessageW(host, WM_CANCELMODE, 0, 0);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "read-only detection requires a running packaged Codex Desktop"]
    fn detects_installed_codex_tray_without_opening_it() {
        let ids = crate::profiles::codex_instances()
            .unwrap()
            .into_iter()
            .map(|p| p.0)
            .collect::<Vec<_>>();
        let hosts = unsafe { tray_hosts(&ids) };
        assert!(!hosts.is_empty(), "No matching Codex tray");
        for hwnd in hosts {
            unsafe {
                let mut class = [0u16; 80];
                let n = GetClassNameW(hwnd, class.as_mut_ptr(), 80);
                let mut hits = Vec::new();
                for icon in 2..=256 {
                    let mut key: NOTIFYICONIDENTIFIER = std::mem::zeroed();
                    key.cbSize = std::mem::size_of_val(&key) as u32;
                    key.hWnd = hwnd;
                    key.uID = icon;
                    let mut bounds = std::mem::zeroed();
                    if Shell_NotifyIconGetRect(&key, &mut bounds) >= 0 {
                        hits.push(icon);
                    }
                }
                println!(
                    "class={} numeric ids={hits:?}",
                    String::from_utf16_lossy(&class[..n as usize])
                );
            }
        }
    }
    // Install a disposable runtime under target/electron-tray-runtime with
    // npm install --prefix target/electron-tray-runtime --no-save electron.
    #[test]
    #[ignore = "requires a disposable Electron runtime and interactive Windows desktop"]
    fn chromium_views_menu_quits_without_the_native_menu_delay() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let data = root
            .join("target")
            .join(format!("electron-tray-profile-{}", std::process::id()));
        let mut child = Command::new(
            root.join("target/electron-tray-runtime/node_modules/electron/dist/electron.exe"),
        )
        .arg(root.join("tests/fixtures/electron-tray.cjs"))
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env("MUISLAND_TRAY_FIXTURE_DIR", &data)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        while lines.next().expect("Electron must start").unwrap() != "ELECTRON_TRAY_READY" {}
        assert!(!request_quit(&[std::process::id()]));
        let started = Instant::now();
        let requested = request_quit(&[child.id()]);
        let request_time = started.elapsed();
        while child.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(10));
        }
        if child.try_wait().unwrap().is_none() {
            child.kill().unwrap();
        }
        let status = child.wait().unwrap();
        for line in lines.flatten() {
            println!("fixture: {line}");
        }
        let _ = std::fs::remove_dir_all(&data);
        println!(
            "Electron Views Quit requested in {} ms; total exit {} ms",
            request_time.as_millis(),
            started.elapsed().as_millis()
        );
        assert!(requested, "must invoke the actual Chromium Views Quit item");
        assert!(
            status.success(),
            "must select Quit, never Sign out or Show App"
        );
        assert!(
            request_time < Duration::from_secs(2),
            "must not wait three seconds for an incompatible native menu"
        );
    }
    #[test]
    fn recognizes_only_quit_commands() {
        for label in ["&Quit Codex\tCtrl+Q", "Exit", "Quit…", "إنهاء"] {
            assert!(is_quit_label(label));
        }
        for label in ["Close window", "Sign out", "Exit full screen", "Open Codex"] {
            assert!(!is_quit_label(label));
        }
    }
    #[test]
    fn quits_a_hidden_tray_fixture_without_a_visible_main_window() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static QUIT: AtomicBool = AtomicBool::new(false);
        unsafe extern "system" fn procedure(
            hwnd: HWND,
            message: u32,
            w: WPARAM,
            l: LPARAM,
        ) -> LRESULT {
            if message == WM_COMMAND {
                // Electron consumes TrackPopupMenu's return value. A posted
                // WM_COMMAND is not a selection and must not pass this fixture.
                return 0;
            }
            if message == WM_APP + 1 && w == 7 && l == WM_RBUTTONDOWN as LPARAM {
                let menu = CreatePopupMenu();
                let label: Vec<u16> = "Quit Codex\0".encode_utf16().collect();
                AppendMenuW(menu, MF_STRING, 1001, label.as_ptr());
                SetForegroundWindow(hwnd);
                let command = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY,
                    50,
                    50,
                    0,
                    hwnd,
                    std::ptr::null(),
                );
                DestroyMenu(menu);
                if command == 1001 {
                    QUIT.store(true, Ordering::SeqCst);
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                return 0;
            }
            if message == WM_CLOSE {
                let mut icon: NOTIFYICONDATAW = std::mem::zeroed();
                icon.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                icon.hWnd = hwnd;
                icon.uID = 7;
                Shell_NotifyIconW(NIM_DELETE, &icon);
                DestroyWindow(hwnd);
                PostQuitMessage(0);
                return 0;
            }
            DefWindowProcW(hwnd, message, w, l)
        }
        if std::env::var_os("MUISLAND_TRAY_FIXTURE_CHILD").is_none() {
            use std::io::{BufRead, BufReader};
            use std::process::{Command, Stdio};
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "desktop_tray::tests::quits_a_hidden_tray_fixture_without_a_visible_main_window", "--nocapture"])
                .env("MUISLAND_TRAY_FIXTURE_CHILD", "1")
                .stdout(Stdio::piped()).spawn().unwrap();
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            let mut line = String::new();
            let hwnd = loop {
                line.clear();
                assert_ne!(
                    reader.read_line(&mut line).unwrap(),
                    0,
                    "fixture must start"
                );
                if let Some(handle) = line
                    .trim()
                    .split_once("TRAY_FIXTURE=")
                    .map(|(_, handle)| handle)
                {
                    break handle.parse::<usize>().unwrap() as HWND;
                }
            };
            assert!(
                !request_quit(&[std::process::id()]),
                "another process's tray must be ignored"
            );
            assert!(child.try_wait().unwrap().is_none());
            let requested = request_quit(&[child.id()]);
            let deadline = Instant::now() + Duration::from_secs(3);
            while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            unsafe {
                if child.try_wait().unwrap().is_none() {
                    PostMessageW(hwnd, WM_CANCELMODE, 0, 0);
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            }
            if child.try_wait().unwrap().is_none() {
                child.kill().unwrap();
            }
            let result = child.wait().unwrap();
            assert!(requested, "the tray Quit command should be invoked");
            assert!(result.success(), "the fixture must observe the Quit action");
            return;
        }
        unsafe {
            use std::io::Write;
            let name: Vec<u16> = "OwlElectron_NotifyIconHostWindow\0"
                .encode_utf16()
                .collect();
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(procedure);
            class.lpszClassName = name.as_ptr();
            assert_ne!(RegisterClassW(&class), 0);
            let hwnd = CreateWindowExW(
                0,
                name.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            // A recreated Electron tray no longer has id 2. Publish a real
            // shell icon so discovery must find id 7 to open this menu.
            let mut icon: NOTIFYICONDATAW = std::mem::zeroed();
            icon.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            icon.hWnd = hwnd;
            icon.uID = 7;
            icon.uFlags = NIF_MESSAGE | NIF_ICON;
            icon.uCallbackMessage = WM_APP + 1;
            icon.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            assert_ne!(Shell_NotifyIconW(NIM_ADD, &icon), 0);
            println!("TRAY_FIXTURE={}", hwnd as usize);
            std::io::stdout().flush().unwrap();
            let mut message = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            UnregisterClassW(name.as_ptr(), std::ptr::null_mut());
        }
        assert!(QUIT.load(Ordering::SeqCst));
    }
}
