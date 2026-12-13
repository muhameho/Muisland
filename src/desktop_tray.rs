//! Request Electron's own tray Quit action, including when no window is visible.
//! Never terminate a process or send input to an unrelated application.
use std::time::{Duration, Instant};
use windows::{
    core::VARIANT,
    Win32::{System::Com::*, UI::Accessibility::*},
};
use windows_sys::Win32::{Foundation::*, UI::{Shell::*, WindowsAndMessaging::*}};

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
            if SendMessageTimeoutW(hwnd, 0x01e5 /* MN_SELECTITEM */, position as WPARAM, 0, SMTO_ABORTIFHUNG, 100, &mut result) != 0 {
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

unsafe fn invoke_quit(ids: &[u32]) -> windows::core::Result<bool> {
    CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    let _com = Com;
    let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
    automation.SetConnectionTimeout(500)?;
    automation.SetTransactionTimeout(1000)?;
    let condition = automation.CreatePropertyCondition(
        UIA_ControlTypePropertyId,
        &VARIANT::from(UIA_MenuItemControlTypeId.0),
    )?;
    let root = automation.GetRootElement()?;
    let windows = root.FindAll(TreeScope_Children, &automation.CreateTrueCondition()?)?;
    for i in 0..windows.Length()? {
        let Ok(window) = windows.GetElement(i) else {
            continue;
        };
        if !window
            .CurrentProcessId()
            .is_ok_and(|pid| ids.contains(&(pid as u32)))
        {
            continue;
        }
        let Ok(items) = window.FindAll(TreeScope_Descendants, &condition) else {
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

pub fn request_quit(ids: &[u32]) -> bool {
    unsafe {
        // Electron's notify icon host uses WM_APP+1, with increasing icon ids.
        // Restrict the callback to a host belonging to the verified Desktop PIDs.
        // https://github.com/electron/electron/blob/main/shell/browser/ui/win/notify_icon_host.cc
        let class: Vec<u16> = "Electron_NotifyIconHostWindow\0".encode_utf16().collect();
        let mut host = std::ptr::null_mut();
        let mut hosts = Vec::new();
        loop {
            host = FindWindowExW(std::ptr::null_mut(), host, class.as_ptr(), std::ptr::null());
            if host.is_null() {
                break;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(host, &mut pid);
            if ids.contains(&pid) {
                AllowSetForegroundWindow(pid);
                hosts.push(host);
            }
        }
        for host in hosts {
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
            // Keep the original callback as a fallback in that case.
            if icons.is_empty() {
                icons.push(2);
            }
            for icon in icons {
                if PostMessageW(host, WM_APP + 1, icon as WPARAM, WM_RBUTTONDOWN as LPARAM) == 0 {
                    continue;
                }
                std::thread::sleep(Duration::from_millis(20));
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    if invoke_native_quit(ids) {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if invoke_quit(ids).unwrap_or(false) { return true; }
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
                let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, 50, 50, 0, hwnd, std::ptr::null());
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
            assert!(!request_quit(&[std::process::id()]), "another process's tray must be ignored");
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
            let name: Vec<u16> = "Electron_NotifyIconHostWindow\0".encode_utf16().collect();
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
