//! Claude Desktop auth-profile snapshots. No networking; DPAPI encrypted on disk.
//! This is an unofficial compatibility layer; Claude can change its storage format.
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::UNIX_EPOCH,
};

#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *mut core::ffi::c_void,
        prompt: *mut core::ffi::c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut core::ffi::c_void,
        prompt: *mut core::ffi::c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(ptr: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
}

fn json<T>(result: serde_json::Result<T>) -> io::Result<T> {
    result.map_err(io::Error::other)
}
pub fn dpapi(bytes: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    let input = Blob {
        len: bytes.len() as u32,
        data: bytes.as_ptr() as *mut u8,
    };
    let mut output = Blob {
        len: 0,
        data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = unsafe { std::slice::from_raw_parts(output.data, output.len as usize).to_vec() };
    unsafe {
        LocalFree(output.data.cast());
    }
    Ok(result)
}
// A background usage read may outlive sign-out. Keep the selected profile
// attached to the worker that started it, including when switching users.
thread_local! {
    static WORKSPACE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}
pub fn select_workspace(path: Option<PathBuf>) {
    WORKSPACE.set(path);
}
pub fn spawn_worker(f: impl FnOnce() + Send + 'static) {
    let workspace = WORKSPACE.with_borrow(Clone::clone);
    std::thread::spawn(move || {
        select_workspace(workspace);
        f();
    });
}
pub fn base() -> io::Result<PathBuf> {
    if let Some(root) = WORKSPACE.with_borrow(Clone::clone) {
        return Ok(root);
    }
    guest_base()
}
pub fn guest_base() -> io::Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA missing"))?,
    )
    .join("ClaudeIsland"))
}
/// Bounded, local phase timings only: never log identities or credential data.
pub fn timed<T>(phase: &str, run: impl FnOnce() -> T) -> T {
    let started = std::time::Instant::now();
    let result = run();
    if let Ok(root) = guest_base() {
        use std::io::Write;
        let path = root.join("switch-timing.log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > 65536) { let _ = fs::write(&path, b""); }
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{} pid={} {phase} {}ms", crate::accounts::now(), std::process::id(), started.elapsed().as_millis());
        }
    }
    result
}
pub fn account_dir(index: usize) -> io::Result<PathBuf> {
    Ok(base()?.join(format!("account-{index}")))
}
fn auth_items() -> &'static [&'static str] {
    &[
        "Local State",
        "Network",
        "Local Storage",
        "Session Storage",
        "Cookies",
        "Cookies-wal",
        "Cookies-shm",
        "Cookies-journal",
    ]
}
fn config_keys() -> &'static [&'static str] {
    &[
        "oauth:tokenCacheV2",
        "oauth:tokenCache",
        "lastKnownAccountUuid",
    ]
}

pub fn find_claude() -> io::Result<PathBuf> {
    let local = PathBuf::from(
        env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA missing"))?,
    );
    let roaming =
        PathBuf::from(env::var_os("APPDATA").ok_or_else(|| io::Error::other("APPDATA missing"))?);
    // Newer Store builds: LOCALAPPDATA/Claude-Data/claude_...; old Store builds: Packages/.../LocalCache/Roaming/Claude.
    let modern = local.join("Claude-Data");
    if modern.is_dir() {
        let mut candidates = fs::read_dir(modern)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .starts_with("claude_")
            })
            .collect::<Vec<_>>();
        candidates.sort();
        if let Some(p) = candidates
            .into_iter()
            .find(|p| p.join("config.json").exists())
        {
            return Ok(p);
        }
    }
    let legacy = local
        .join("Packages")
        .join("Claude_pzs8sxrjxfjjc")
        .join("LocalCache")
        .join("Roaming")
        .join("Claude");
    if legacy.join("config.json").exists() {
        return Ok(legacy);
    }
    let standalone = roaming.join("Claude");
    if standalone.join("config.json").exists() {
        return Ok(standalone);
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Claude config.json not found in known locations",
    ))
}

#[derive(Clone)]
pub enum LaunchTarget {
    Store(String),
    Executable(PathBuf),
    CodexDesktop(PathBuf),
    Uri,
}
impl LaunchTarget {
    pub fn open(&self) -> io::Result<()> {
        match self {
            Self::Store(id) => {
                Command::new("explorer.exe")
                    .arg(format!("shell:AppsFolder\\{id}"))
                    .spawn()?;
            }
            Self::Executable(path) => {
                Command::new(path).env_remove("ELECTRON_RUN_AS_NODE").spawn()?;
            }
            Self::CodexDesktop(path) => {
                crate::codex::prepare_desktop_home()?;
                Command::new(path)
                    .env_remove("ELECTRON_RUN_AS_NODE")
                    .env("CODEX_HOME", crate::codex::desktop_home()?)
                    .env("CODEX_SQLITE_HOME", crate::codex::home()?.join("sqlite"))
                    .env(
                        "CODEX_ELECTRON_USER_DATA_PATH",
                        PathBuf::from(
                            env::var_os("APPDATA")
                                .ok_or_else(|| io::Error::other("APPDATA missing"))?,
                        )
                        .join("Codex"),
                    )
                    .spawn()?;
            }
            Self::Uri => {
                Command::new("explorer.exe").arg("claude://").spawn()?;
            }
        }
        Ok(())
    }
}
/// Opens a `claude://` link; when Claude is closed this also starts it.
pub fn open_link(url: &str) -> io::Result<()> {
    if !url.starts_with("claude://") {
        return Err(io::Error::other("Not a Claude link"));
    }
    Command::new("explorer.exe").arg(url).spawn()?;
    Ok(())
}
fn is_desktop_executable(path: &Path) -> bool {
    let p = path.to_string_lossy().to_lowercase();
    ![
        "\\claude-code\\",
        "\\.claude\\",
        "\\.local\\bin\\",
        "\\node_modules\\",
        "\\roaming\\npm\\",
    ]
    .iter()
    .any(|part| p.contains(part))
}
fn is_codex_desktop(path: &Path) -> bool {
    let Some(app) = path.parent() else {
        return false;
    };
    let package = app
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    app.file_name()
        .is_some_and(|v| v.eq_ignore_ascii_case("app"))
        && package.starts_with("openai.codex_")
        && package.ends_with("__2p2nqsd0c76g0")
        && path.file_name().is_some_and(|v| {
            v.eq_ignore_ascii_case("codex.exe") || v.eq_ignore_ascii_case("chatgpt.exe")
        })
}
fn desktop_processes(codex: bool) -> io::Result<Vec<(u32, PathBuf)>> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{Diagnostics::ToolHelp::*, Threading::*},
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut candidates = Vec::new();
            let mut found = Process32FirstW(snapshot, &mut entry);
            while found != 0 {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
                let matches = if codex {
                    matches!(name.as_str(), "codex.exe" | "chatgpt.exe")
                } else {
                    name == "claude.exe"
                };
                if matches {
                    candidates.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
                }
                found = Process32NextW(snapshot, &mut entry);
            }
            let mut processes = Vec::new();
            let mut own_session = 0;
            use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
            if codex && ProcessIdToSessionId(std::process::id(), &mut own_session) == 0 {
                return Err(io::Error::last_os_error());
            }
            for (pid, parent, name) in &candidates {
                if codex {
                    let mut session = 0;
                    if ProcessIdToSessionId(*pid, &mut session) == 0 || session != own_session {
                        continue;
                    }
                    // Electron's sandboxed child processes have the same executable
                    // name. The main process owns the desktop windows and launch identity.
                    if candidates
                        .iter()
                        .any(|(id, _, exe)| id == parent && name == exe)
                    {
                        continue;
                    }
                }
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, *pid);
                if process.is_null() {
                    // A process can exit between the snapshot and OpenProcess,
                    // especially Claude's renderer helpers during normal Quit.
                    if io::Error::last_os_error().raw_os_error() == Some(87) {
                        continue;
                    }
                    if codex {
                        return Err(io::Error::other(
                            "Cannot inspect Codex Desktop. Close it manually and retry.",
                        ));
                    }
                    return Err(io::Error::other("Cannot inspect a Claude process. Close Claude Desktop manually before retrying."));
                }
                let mut name = vec![0u16; 32768];
                let mut count = name.len() as u32;
                let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut count);
                let mut exit_code = 259; // STILL_ACTIVE
                let exited = ok == 0 && GetExitCodeProcess(process, &mut exit_code) != 0 && exit_code != 259;
                CloseHandle(process);
                if exited {
                    continue;
                }
                if ok == 0 {
                    return Err(io::Error::other(
                        "Cannot identify the desktop process safely.",
                    ));
                }
                let path = PathBuf::from(String::from_utf16_lossy(&name[..count as usize]));
                let desktop = if codex {
                    is_codex_desktop(&path)
                } else {
                    is_desktop_executable(&path)
                };
                if desktop {
                    processes.push((*pid, path));
                }
            }
            Ok(processes)
        })();
        CloseHandle(snapshot);
        result
    }
}
fn running_target(pid: u32, path: PathBuf) -> LaunchTarget {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetApplicationUserModelId(
            process: *mut core::ffi::c_void,
            length: *mut u32,
            id: *mut u16,
        ) -> i32;
    }
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !process.is_null() {
            let mut n = 0;
            GetApplicationUserModelId(process, &mut n, std::ptr::null_mut());
            if n > 1 && n < 4096 {
                let mut id = vec![0; n as usize];
                let ok = GetApplicationUserModelId(process, &mut n, id.as_mut_ptr());
                CloseHandle(process);
                if ok == 0 {
                    let length = id.iter().position(|c| *c == 0).unwrap_or(id.len());
                    return LaunchTarget::Store(String::from_utf16_lossy(&id[..length]));
                }
            } else {
                CloseHandle(process);
            }
        }
    }
    LaunchTarget::Executable(path)
}
pub fn claude_launch_target() -> LaunchTarget {
    if let Some((pid, path)) = desktop_processes(false)
        .ok()
        .and_then(|list| list.into_iter().next())
    {
        return running_target(pid, path);
    }
    if let Ok(dir) = find_claude() {
        if dir
            .to_string_lossy()
            .to_lowercase()
            .contains("claude_pzs8sxrjxfjjc")
        {
            return LaunchTarget::Store("Claude_pzs8sxrjxfjjc!Claude".into());
        }
    }
    LaunchTarget::Uri
}
pub fn reopen_claude(target: &LaunchTarget) -> io::Result<()> {
    timed("claude.launch", || target.open())?;
    for attempt in 0..60 {
        std::thread::sleep(std::time::Duration::from_millis(150));
        if !desktop_processes(false)?.is_empty() {
            return Ok(());
        }
        // Shell activation can reach a retiring Electron singleton. Retry only
        // after confirming no Claude process started; never start two copies.
        if attempt == 19 {
            target.open()?;
        }
    }
    Err(io::Error::other("Claude Desktop did not start. Open Claude manually."))
}
pub(crate) unsafe fn quit_menu_command(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    depth: u32,
) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if menu.is_null() || depth > 8 {
        return None;
    }
    for position in 0..GetMenuItemCount(menu) {
        if GetMenuState(menu, position as u32, MF_BYPOSITION) & (MF_DISABLED | MF_GRAYED) != 0 {
            continue;
        }
        let mut label = [0u16; 256];
        let count = GetMenuStringW(
            menu,
            position as u32,
            label.as_mut_ptr(),
            label.len() as i32,
            MF_BYPOSITION,
        );
        let name = String::from_utf16_lossy(&label[..count.max(0) as usize]);
        let id = GetMenuItemID(menu, position);
        if crate::desktop_tray::is_quit_label(&name) && id != u32::MAX {
            return Some(id);
        }
        if let Some(command) = quit_menu_command(GetSubMenu(menu, position), depth + 1) {
            return Some(command);
        }
    }
    None
}
pub fn close_claude_for_save() -> io::Result<()> {
    let launch = claude_launch_target();
    timed("claude.close", || close_and_recover(|| close_desktop(false), || launch.open()))
}
fn close_and_recover(close: impl FnOnce() -> io::Result<()>, reopen: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    match close() {
        Ok(()) => Ok(()),
        Err(error) => {
            // No account write has begun. Restore access to the original app
            // even if Quit partially succeeded before the close check failed.
            let _ = reopen();
            Err(error)
        }
    }
}
pub fn close_codex_for_switch() -> io::Result<Option<LaunchTarget>> {
    let Some((pid, path)) = desktop_processes(true)?.into_iter().next() else {
        return Ok(None);
    };
    let _ = pid;
    let target = LaunchTarget::CodexDesktop(path);
    close_and_recover(|| close_desktop(true), || target.open())?;
    Ok(Some(target))
}
pub fn reopen_codex(target: &LaunchTarget) -> io::Result<()> {
    if desktop_processes(true)?.is_empty() {
        target.open()?;
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            if !desktop_processes(true)?.is_empty() {
                if matches!(target, LaunchTarget::CodexDesktop(_)) {
                    record_codex_isolation()?;
                }
                return Ok(());
            }
        }
        return Err(io::Error::other("Codex Desktop did not start."));
    }
    Ok(())
}
pub(crate) fn codex_instances() -> io::Result<Vec<(u32, u64)>> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::*,
    };
    let mut instances = Vec::new();
    for (pid, _) in desktop_processes(true)? {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut times: [FILETIME; 4] = std::mem::zeroed();
            let ok = GetProcessTimes(
                process,
                &mut times[0],
                &mut times[1],
                &mut times[2],
                &mut times[3],
            );
            CloseHandle(process);
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            instances.push((
                pid,
                (times[0].dwHighDateTime as u64) << 32 | times[0].dwLowDateTime as u64,
            ));
        }
    }
    instances.sort_unstable();
    Ok(instances)
}
fn record_codex_isolation() -> io::Result<()> {
    write_atomic(
        &guest_base()?.join("codex-desktop-instance.json"),
        &serde_json::to_vec(&codex_instances()?).map_err(io::Error::other)?,
    )
}
pub fn codex_isolated_or_closed() -> io::Result<bool> {
    let current = codex_instances()?;
    if current.is_empty() {
        return Ok(true);
    }
    let known: Vec<(u32, u64)> = fs::read(guest_base()?.join("codex-desktop-instance.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    Ok(current == known)
}
pub fn codex_executable() -> io::Result<PathBuf> {
    if let Some((_, path)) = desktop_processes(true)?.into_iter().next() {
        return Ok(path);
    }
    use std::os::windows::process::CommandExt;
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; Get-AppxPackage -Name OpenAI.Codex | Select-Object -First 1 -ExpandProperty InstallLocation"])
        .creation_flags(0x08000000)
        .output()?;
    if output.status.success() {
        let install = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        for name in ["ChatGPT.exe", "Codex.exe"] {
            let path = install.join("app").join(name);
            if path.is_file() && is_codex_desktop(&path) {
                return Ok(path);
            }
        }
    }
    Err(io::Error::other(
        "Codex Desktop was not found. Install it before switching Desktop accounts.",
    ))
}
fn close_desktop(codex: bool) -> io::Result<()> {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
    let processes = desktop_processes(codex)?;
    if processes.is_empty() {
        return Ok(());
    }
    let ids = processes.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    unsafe extern "system" fn close_window(hwnd: HWND, data: LPARAM) -> BOOL {
        let ids = &*(data as *const Vec<u32>);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if ids.contains(&pid) {
            if let Some(command) = quit_menu_command(GetMenu(hwnd), 0) {
                PostMessageW(hwnd, WM_COMMAND, command as WPARAM, 0);
            } else if IsWindowVisible(hwnd) != 0 {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    let request = |ids: &[u32]| {
        let sent = timed("desktop.quit-menu", || crate::desktop_tray::request_quit(ids));
        if codex {
            timed(if sent { "codex.quit-invoked" } else { "codex.quit-unavailable" }, || ());
        }
        sent
    };
    if !request(&ids) {
        unsafe {
            EnumWindows(Some(close_window), (&ids as *const Vec<u32>) as LPARAM);
        }
        // Some Desktop versions create their tray icon only when the main
        // window closes. Request Quit again after that transition rather than
        // merely waiting for an app which has just minimized to the tray.
        std::thread::sleep(Duration::from_millis(350));
        let remaining = desktop_processes(codex)?
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        if !remaining.is_empty() {
            if !request(&remaining) && codex && !desktop_processes(true)?.is_empty() {
                return Err(io::Error::other("Codex did not accept Quit. Choose Quit from its tray icon and retry Switch. No sign-in was changed."));
            }
        }
    }
    let wait = |limit: Duration| -> io::Result<bool> {
        let deadline = Instant::now() + limit;
        loop {
            if desktop_processes(codex)?.is_empty() {
                std::thread::sleep(Duration::from_millis(350));
                if desktop_processes(codex)?.is_empty() {
                    return Ok(true);
                }
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    };
    if timed("desktop.exit-wait", || wait(Duration::from_secs(15)))? {
        return Ok(());
    }
    if codex {
        return Err(io::Error::other(
            "Codex Desktop is still running. Quit it normally and retry.",
        ));
    }
    Err(io::Error::other("Claude is still running in its tray or finishing work. Quit it normally from its tray, then retry. No account files were changed and Muisland did not force-close it."))
}
pub fn claude_running() -> bool {
    desktop_processes(false)
        .map(|p| !p.is_empty())
        .unwrap_or(true)
}
pub fn allow_desktop_foreground(codex: bool) {
    // Called on the user's Switch/Save click, while MuIsland still owns
    // foreground permission. Hiding its panel can otherwise lose that right
    // before Electron tries to open its Quit menu in the worker.
    if let Ok(processes) = desktop_processes(codex) {
        for (pid, _) in processes {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid); }
        }
    }
}
fn check_closed() -> io::Result<()> {
    if claude_running() {
        Err(io::Error::other(
            "Close Claude Desktop completely (including system tray), then retry.",
        ))
    } else {
        Ok(())
    }
}
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Replacing an extension aliases LOG and LOG.old (and other Chromium
    // pairs). Give EVERY write its own sibling temp, including concurrent
    // writes, and never truncate an existing file when creating it.
    static PREFIX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let prefix = if let Some(prefix) = PREFIX.get() { prefix } else {
        let nonce = crate::backup::random_key()?;
        PREFIX.get_or_init(|| nonce[..12].iter().map(|b| format!("{b:02x}")).collect())
    };
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".muisland-{prefix}-{sequence}.tmp"));
    use std::io::Write;
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result
}
const SESSION_PACK: &str = "session-pack.bin";
const SNAPSHOT_LIMIT: usize = 64 * 1024 * 1024;
fn collect_plain(src: &Path, relative: &str, files: &mut BTreeMap<String, Vec<u8>>, total: &mut usize) -> io::Result<()> {
    if src.is_dir() {
        for item in fs::read_dir(src)? {
            let item = item?;
            let name = item.file_name();
            if item.file_type()?.is_symlink() {
                return Err(io::Error::other("Refusing symlink in session data"));
            }
            let name = name.to_string_lossy();
            collect_plain(&item.path(), &format!("{relative}/{name}"), files, total)?;
        }
    } else if src.is_file() {
        let bytes = fs::read(src)?;
        *total = total.saturating_add(bytes.len());
        if *total > SNAPSHOT_LIMIT { return Err(io::Error::other("Saved session is too large")); }
        files.insert(relative.into(), bytes);
    }
    Ok(())
}
fn session_path(relative: &str) -> bool {
    cloud_path(relative) && relative.split('/').next().is_some_and(|p| auth_items().contains(&p))
}
fn write_pack(root: &Path, files: &BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    let mut bytes = json(serde_json::to_vec(files))?;
    let encrypted = dpapi(&bytes, true);
    bytes.fill(0);
    write_atomic(&root.join(SESSION_PACK), &encrypted?)
}
fn read_pack(root: &Path) -> io::Result<Option<BTreeMap<String, Vec<u8>>>> {
    let path = root.join(SESSION_PACK);
    let encrypted = match fs::read(path) { Ok(bytes) => bytes, Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None), Err(e) => return Err(e) };
    let mut plain = dpapi(&encrypted, false)?;
    let decoded = serde_json::from_slice::<BTreeMap<String, Vec<u8>>>(&plain).map_err(io::Error::other);
    plain.fill(0);
    let files = decoded?;
    if files.len() > 10000 || files.iter().any(|(p, _)| !session_path(p)) || files.values().map(Vec::len).sum::<usize>() > SNAPSHOT_LIMIT {
        return Err(io::Error::other("Invalid saved session archive"));
    }
    Ok(Some(files))
}
pub(crate) fn saved_session_file(slot: usize, relative: &str) -> io::Result<Vec<u8>> {
    if !session_path(relative) { return Err(io::Error::other("Invalid saved session path")); }
    let root = account_dir(slot)?;
    if let Some(mut files) = read_pack(&root)? {
        return files.remove(relative).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Saved session file missing"));
    }
    dpapi(&fs::read(root.join(relative))?, false)
}
fn copy_packed_snapshot(source: &Path, dest: &Path) -> io::Result<()> {
    // The outgoing capture is already encrypted. Reuse its exact bytes for
    // rollback rather than encrypting the same live session a second time.
    let auth = fs::read(source.join("auth.json"))?;
    let session = fs::read(source.join(SESSION_PACK))?;
    if dest.exists() { fs::remove_dir_all(dest)?; }
    write_atomic(&dest.join("auth.json"), &auth)?;
    write_atomic(&dest.join(SESSION_PACK), &session)
}
fn save_snapshot(source: &Path, dest: &Path) -> io::Result<()> {
    if dest.exists() {
        fs::remove_dir_all(dest)?;
    }
    fs::create_dir_all(dest)?;
    let mut files = BTreeMap::new();
    let mut total = 0;
    for item in auth_items() {
        let p = source.join(item);
        if p.exists() {
            collect_plain(&p, item, &mut files, &mut total)?;
        }
    }
    // One Windows protection operation for the session, rather than one per
    // LevelDB/cookie file. The separately protected identity stays compatible.
    write_pack(dest, &files)?;
    let config: Value = json(serde_json::from_slice(&fs::read(
        source.join("config.json"),
    )?))?;
    let mut selected = Map::new();
    for key in config_keys() {
        if let Some(v) = config.get(*key) {
            selected.insert((*key).to_string(), v.clone());
        }
    }
    if selected.is_empty() {
        return Err(io::Error::other(
            "No supported authentication fields found in config.json",
        ));
    }
    write_atomic(
        &dest.join("auth.json"),
        &dpapi(&json(serde_json::to_vec(&Value::Object(selected)))?, true)?,
    )?;
    Ok(())
}
fn restore_snapshot(snapshot: &Path, dest: &Path) -> io::Result<()> {
    let selected: Value = json(serde_json::from_slice(&dpapi(
        &fs::read(snapshot.join("auth.json"))?,
        false,
    )?))?;
    let mut config: Value = json(serde_json::from_slice(&fs::read(dest.join("config.json"))?))?;
    let object = config
        .as_object_mut()
        .ok_or_else(|| io::Error::other("Invalid Claude config"))?;
    for key in config_keys() {
        object.remove(*key);
    }
    for (k, v) in selected
        .as_object()
        .ok_or_else(|| io::Error::other("Invalid auth snapshot"))?
    {
        if config_keys().contains(&k.as_str()) {
            object.insert(k.clone(), v.clone());
        }
    }
    // Decode all data before changing Claude's files.
    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    if let Some(packed) = timed("claude.restore-decode-pack", || read_pack(snapshot))? {
        files.extend(packed.into_iter().map(|(p, bytes)| (dest.join(p), bytes)));
    } else { for item in auth_items() {
        let folder = snapshot.join(item);
        if folder.exists() {
            collect_decrypted(&folder, &dest.join(item), &mut files)?;
        }
    } }
    timed("claude.restore-remove-files", || -> io::Result<()> { for item in auth_items() {
        let path = dest.join(item);
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else if path.is_file() {
            fs::remove_file(path)?;
        }
    } Ok(()) })?;
    timed("claude.restore-write-files", || write_session_files(&files))?;
    write_atomic(
        &dest.join("config.json"),
        &json(serde_json::to_vec_pretty(&config))?,
    )?;
    Ok(())
}
fn write_session_files(files: &[(PathBuf, Vec<u8>)]) -> io::Result<()> {
    // All data was validated/decrypted before this point and Claude is closed.
    // Independent files can commit concurrently; wait for EVERY writer before
    // returning so rollback or reopening never races a remaining write.
    std::thread::scope(|scope| {
        let handles: Vec<_> = files.chunks(files.len().div_ceil(8).max(1))
            .map(|chunk| scope.spawn(move || chunk.iter().try_for_each(|(p, bytes)| write_atomic(p, bytes))))
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(io::Error::other("Session writer failed")))).collect();
        results.into_iter().collect()
    })
}
fn collect_decrypted(src: &Path, dst: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) -> io::Result<()> {
    if src.is_dir() {
        for item in fs::read_dir(src)? {
            let item = item?;
            if item.file_type()?.is_symlink() {
                return Err(io::Error::other("Symlink not supported"));
            }
            collect_decrypted(&item.path(), &dst.join(item.file_name()), out)?;
        }
    } else if src.is_file() {
        out.push((dst.to_path_buf(), dpapi(&fs::read(src)?, false)?));
    }
    Ok(())
}

// Windows ships SQLite with the OS; keep the native build dependency-free.
#[link(name = "winsqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        path: *const i8,
        db: *mut *mut core::ffi::c_void,
        flags: i32,
        vfs: *const i8,
    ) -> i32;
    fn sqlite3_prepare_v2(
        db: *mut core::ffi::c_void,
        sql: *const i8,
        bytes: i32,
        statement: *mut *mut core::ffi::c_void,
        tail: *mut *const i8,
    ) -> i32;
    fn sqlite3_step(statement: *mut core::ffi::c_void) -> i32;
    fn sqlite3_finalize(statement: *mut core::ffi::c_void) -> i32;
    fn sqlite3_close(db: *mut core::ffi::c_void) -> i32;
}
pub fn session_cookie_present(root: &Path) -> bool {
    for relative in ["Network/Cookies", "Cookies"] {
        let path = root.join(relative);
        if !path.is_file() || path.is_symlink() {
            continue;
        }
        let Ok(path) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else {
            continue;
        };
        let mut db = std::ptr::null_mut();
        let mut statement = std::ptr::null_mut();
        // Names only. This read-only connection includes live WAL records.
        let sql = c"SELECT 1 FROM cookies WHERE name='sessionKey' AND host_key IN ('claude.ai','.claude.ai','claude.com','.claude.com') LIMIT 1";
        let found = unsafe {
            let opened = sqlite3_open_v2(path.as_ptr(), &mut db, 1, std::ptr::null()) == 0;
            let ready = opened
                && sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut statement, std::ptr::null_mut())
                    == 0;
            let row = ready && sqlite3_step(statement) == 100;
            if !statement.is_null() {
                sqlite3_finalize(statement);
            }
            if !db.is_null() {
                sqlite3_close(db);
            }
            row
        };
        if found {
            return true;
        }
    }
    false
}

pub fn account_identity(index: usize) -> io::Result<String> {
    let config: Value = json(serde_json::from_slice(&dpapi(
        &fs::read(account_dir(index)?.join("auth.json"))?,
        false,
    )?))?;
    config["lastKnownAccountUuid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("Save this account again to identify it"))
}
pub fn is_current(index: usize) -> io::Result<bool> {
    Ok(account_identity(index)? == crate::usage::current_account_identity()?)
}
/// Removing a slot is reversible: archive its encrypted snapshot, never touch Claude.
pub fn archive_account(slot: usize) -> io::Result<Option<PathBuf>> {
    if !(1..=crate::accounts::MAX_ACCOUNTS).contains(&slot) {
        return Err(io::Error::other("Invalid account slot"));
    }
    let source = account_dir(slot)?;
    if !source.exists() {
        return Ok(None);
    }
    let root = base()?.join("removed-accounts");
    fs::create_dir_all(&root)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dest = root.join(format!("account-{slot}-{stamp}"));
    fs::rename(source, &dest)?;
    Ok(Some(dest))
}
pub fn restore_archived_account(slot: usize, path: &Path) -> io::Result<()> {
    let root = base()?.join("removed-accounts");
    if path.parent() != Some(root.as_path()) {
        return Err(io::Error::other("Invalid archive path"));
    }
    fs::rename(path, account_dir(slot)?)
}
pub fn saved(index: usize) -> bool {
    account_dir(index)
        .map(|p| p.join("auth.json").is_file())
        .unwrap_or(false)
}

// Only files that carry a saved sign-in may leave this computer, and only as
// DPAPI-free bytes sealed with the MuIsland vault key by the caller.
const CLOUD_FILES: &[&str] = &[
    "auth.json",
    "cli.bin",
    "Local State",
    "Cookies",
    "Cookies-wal",
    "Cookies-shm",
    "Cookies-journal",
];
const CLOUD_DIRS: &[&str] = &["Network", "Local Storage", "Session Storage"];
const CLOUD_LIMIT: u64 = 3 * 1024 * 1024;

fn cloud_path(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let ordinary = |p: &str| {
        let upper = p.to_ascii_uppercase();
        !p.is_empty()
            && p != "."
            && p != ".."
            && !p.contains(['\\', ':'])
            && !p.ends_with('.')
            && !p.ends_with(' ')
            && !p.chars().any(char::is_control)
            && !matches!(
                upper.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5"
                    | "COM6" | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4"
                    | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
            )
    };
    if !parts.iter().all(|p| ordinary(p)) {
        return false;
    }
    if parts.len() == 1 {
        CLOUD_FILES.contains(&parts[0])
    } else {
        CLOUD_DIRS.contains(&parts[0])
    }
}

fn cloud_walk(
    root: &Path,
    rel: &str,
    mut files: Option<&mut BTreeMap<String, Vec<u8>>>,
    mut stamp: Option<&mut String>,
    total: &mut u64,
) -> io::Result<()> {
    let path = root.join(rel);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() {
        return Err(io::Error::other("Refusing symlink in session data"));
    }
    if meta.is_dir() {
        for item in fs::read_dir(&path)? {
            let name = item?.file_name().to_string_lossy().into_owned();
            cloud_walk(root, &format!("{rel}/{name}"), files.as_deref_mut(), stamp.as_deref_mut(), total)?;
        }
    } else if meta.is_file() {
        *total += meta.len();
        if *total > CLOUD_LIMIT {
            return Err(io::Error::other("Saved sign-ins are too large to sync"));
        }
        if let Some(stamp) = stamp {
            let changed = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| t.as_nanos())
                .unwrap_or(0);
            stamp.push_str(&format!("{rel}:{}:{changed};", meta.len()));
        }
        if let Some(files) = files {
            files.insert(rel.into(), dpapi(&fs::read(&path)?, false)?);
        }
    }
    Ok(())
}

fn cloud_roots() -> impl Iterator<Item = &'static str> {
    CLOUD_FILES.iter().chain(CLOUD_DIRS.iter()).copied()
}

/// Plaintext copies of one saved Claude sign-in, keyed by relative path.
pub fn cloud_export(slot: usize) -> io::Result<BTreeMap<String, Vec<u8>>> {
    if !(1..=crate::accounts::MAX_ACCOUNTS).contains(&slot) {
        return Err(io::Error::other("Invalid account slot"));
    }
    let root = account_dir(slot)?;
    let mut files = BTreeMap::new();
    let mut total = 0;
    for item in cloud_roots() {
        cloud_walk(&root, item, Some(&mut files), None, &mut total)?;
    }
    if let Some(packed) = read_pack(&root)? {
        for (name, bytes) in packed {
            total += bytes.len() as u64;
            if total > CLOUD_LIMIT { return Err(io::Error::other("Saved sign-ins are too large to sync")); }
            files.insert(name, bytes);
        }
    }
    Ok(files)
}

/// A cheap fingerprint of the saved sign-in files, used to skip re-uploading
/// unchanged snapshots on every sync.
pub fn cloud_stamp(slot: usize) -> io::Result<String> {
    let root = account_dir(slot)?;
    let mut stamp = String::new();
    let mut total = 0;
    for item in cloud_roots() {
        cloud_walk(&root, item, None, Some(&mut stamp), &mut total)?;
    }
    if let Ok(meta) = fs::metadata(root.join(SESSION_PACK)) {
        let changed = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|t| t.as_nanos()).unwrap_or(0);
        stamp.push_str(&format!("{SESSION_PACK}:{}:{changed};", meta.len()));
    }
    Ok(stamp)
}

/// Installs DPAPI-free sign-in files into a free slot, archiving any previous
/// snapshot exactly like a local capture.
pub fn cloud_install(slot: usize, files: &BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    if !(1..=crate::accounts::MAX_ACCOUNTS).contains(&slot) {
        return Err(io::Error::other("Invalid account slot"));
    }
    if !files.contains_key("auth.json") {
        return Err(io::Error::other("Saved sign-in has no identity"));
    }
    let mut total = 0;
    for (rel, bytes) in files {
        if !cloud_path(rel) {
            return Err(io::Error::other("Invalid saved sign-in path"));
        }
        total += bytes.len() as u64;
        if total > CLOUD_LIMIT {
            return Err(io::Error::other("Saved sign-ins are too large to sync"));
        }
    }
    let dest = account_dir(slot)?;
    let stage = dest.with_extension("cloud");
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    fs::create_dir_all(&stage)?;
    for (rel, bytes) in files {
        write_atomic(&stage.join(rel.as_str()), &dpapi(bytes, true)?)?;
    }
    install_snapshot(&stage, &dest, &base()?.join("saved-versions"), slot)
}
pub fn capture(index: usize, expected_identity: &str) -> io::Result<()> {
    if !(1..=crate::accounts::MAX_ACCOUNTS).contains(&index) {
        return Err(io::Error::other("Invalid account"));
    }
    check_closed()?;
    let identity=crate::usage::current_account_identity().map_err(|_|io::Error::other("Claude's signed-in session is not available on disk. Your existing saved account was kept. Sign in to Claude again, let it finish loading, then retry."))?;
    if identity != expected_identity {
        return Err(io::Error::other("Claude's account changed while closing. Your existing saved account was kept; sign in and retry."));
    }
    let source = find_claude()?;
    let dest = account_dir(index)?;
    let stage = dest.with_extension("stage");
    save_snapshot(&source, &stage)?;
    install_snapshot(&stage, &dest, &base()?.join("saved-versions"), index)?;
    Ok(())
}
fn install_snapshot(stage: &Path, dest: &Path, versions: &Path, index: usize) -> io::Result<()> {
    let archived = if dest.exists() {
        fs::create_dir_all(versions)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let previous = versions.join(format!("account-{index}-{stamp}"));
        fs::rename(&dest, &previous)?;
        Some(previous)
    } else {
        None
    };
    if let Err(error) = fs::rename(&stage, &dest) {
        if let Some(previous) = archived {
            let _ = fs::rename(previous, &dest);
        }
        return Err(error);
    }
    // Retention cleanup may touch many legacy per-file snapshots. It must
    // neither delay reopening Claude nor run before the new snapshot commits.
    let versions = versions.to_owned();
    let _ = std::thread::Builder::new().name("snapshot-retention".into())
        .spawn(move || prune_versions(&versions, index));
    Ok(())
}
/// Superseded copies are a safety net, not an archive: keep the newest three per slot.
fn prune_versions(versions: &Path, index: usize) {
    let prefix = format!("account-{index}-");
    let Ok(entries) = fs::read_dir(versions) else {
        return;
    };
    let mut stamps = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stamp = name.strip_prefix(&prefix)?.parse::<u128>().ok()?;
            Some((stamp, e.path()))
        })
        .collect::<Vec<_>>();
    stamps.sort();
    let extra = stamps.len().saturating_sub(3);
    for (_, path) in stamps.into_iter().take(extra) {
        let _ = fs::remove_dir_all(path);
    }
}
/// The saved slot, other than `except`, that already holds this Claude account.
pub fn slot_holding(identity: &str, except: usize) -> Option<usize> {
    (1..=crate::accounts::MAX_ACCOUNTS)
        .filter(|slot| *slot != except && saved(*slot))
        .find(|slot| account_identity(*slot).ok().as_deref() == Some(identity))
}
/// Claude renews its session while it runs, so the copy taken at the last Save can
/// stop working. Re-capture the signed-in account into its own slot before leaving it.
fn refresh_current_slot(except: usize) -> io::Result<Option<usize>> {
    // Requires a usable sign-in on disk, so a signed-out Claude never replaces a good copy.
    if let Ok(identity) = crate::usage::current_account_identity() {
        if let Some(slot) = slot_holding(&identity, except) {
            capture(slot, &identity)?;
            return Ok(Some(slot));
        }
    }
    Ok(None)
}
fn clear_sign_in(dest: &Path) -> io::Result<()> {
    let mut config: Value = json(serde_json::from_slice(&fs::read(dest.join("config.json"))?))?;
    let object = config
        .as_object_mut()
        .ok_or_else(|| io::Error::other("Invalid Claude config"))?;
    for key in config_keys() {
        object.remove(*key);
    }
    // "Local State" holds this computer's storage key, not a sign-in; it stays.
    for item in auth_items()
        .iter()
        .copied()
        .filter(|item| *item != "Local State")
    {
        let path = dest.join(item);
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    write_atomic(
        &dest.join("config.json"),
        &json(serde_json::to_vec_pretty(&config))?,
    )
}
/// Make room for another account without Claude's own Log out, which ends the
/// session on Anthropic's side and would make the saved copy useless. This only
/// forgets the sign-in on this computer after refreshing the saved copy.
pub fn sign_in_another(saved_slot: usize, identity: &str) -> io::Result<()> {
    check_closed()?;
    capture(saved_slot, identity)?;
    let dest = find_claude()?;
    let backup = base()?.join("last-switch-backup");
    save_snapshot(&dest, &backup)?;
    if let Err(error) = clear_sign_in(&dest) {
        let restored = restore_snapshot(&backup, &dest).is_ok();
        return Err(io::Error::other(format!("Could not prepare another sign-in: {error}. Previous session restored: {restored}. Backup kept.")));
    }
    Ok(())
}
/// Extra work done while Claude was closed for a switch.
pub struct SwitchReport {
    /// Code-tab sessions shared, when sharing is on.
    pub shared: Option<crate::sessions::Shared>,
    /// The terminal Claude Code, when switching it is on.
    pub terminal: Option<crate::cli::Terminal>,
}
pub fn switch(
    index: usize,
    protect_local: bool,
    share_sessions: bool,
    switch_terminal: bool,
) -> io::Result<SwitchReport> {
    let current = timed("claude.identity", || is_current(index)).unwrap_or(false);
    if current && switch_terminal {
        return Ok(SwitchReport {
            shared: None,
            terminal: Some(crate::cli::switch_to(index)?),
        });
    }
    if current {
        return Err(io::Error::other("This account is already logged in."));
    }
    if !(1..=crate::accounts::MAX_ACCOUNTS).contains(&index) {
        return Err(io::Error::other("Invalid account"));
    }
    check_closed()?;
    let dest = find_claude()?;
    let profile = account_dir(index)?;
    if !profile.join("auth.json").exists() {
        return Err(io::Error::other("Save this account first"));
    }
    if protect_local {
        crate::backup::checkpoint(&dest)?;
        check_closed()?;
    }
    let outgoing = timed("claude.capture-outgoing", || refresh_current_slot(index))?;
    let backup = base()?.join("last-switch-backup");
    timed("claude.switch-backup", || match outgoing {
        Some(slot) => copy_packed_snapshot(&account_dir(slot)?, &backup),
        None => save_snapshot(&dest, &backup),
    })?;
    if let Err(err) = timed("claude.restore", || restore_snapshot(&profile, &dest)) {
        let recovery = restore_snapshot(&backup, &dest);
        return Err(io::Error::other(format!(
            "Switch failed: {err}. Rollback: {}",
            if recovery.is_ok() {
                "OK"
            } else {
                "FAILED — backup preserved"
            }
        )));
    }
    // Best effort: failures here must not undo a completed switch.
    Ok(SwitchReport {
        shared: share_sessions
            .then(|| {
                timed("claude.share-sessions", || crate::sessions::share(&dest, &base().ok()?.join("shared-sessions-replaced")).ok())
            })
            .flatten(),
        terminal: switch_terminal
            .then(|| timed("claude.terminal", || crate::cli::switch_to(index).ok()))
            .flatten(),
    })
}
pub fn restore_backup() -> io::Result<()> {
    check_closed()?;
    let backup = base()?.join("last-switch-backup");
    if !backup.join("auth.json").exists() {
        return Err(io::Error::other("No switch backup exists"));
    }
    restore_snapshot(&backup, &find_claude()?)
}

fn finish_save(
    save: impl FnOnce() -> io::Result<()>,
    reopen: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let saved = save();
    let opened = reopen();
    match (saved, opened) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), Ok(())) => Err(e),
        (Ok(()), Err(_)) => Err(io::Error::other(
            "Account saved, but Claude could not be reopened. Open Claude manually.",
        )),
        (Err(e), Err(_)) => Err(io::Error::other(format!(
            "{e} Open Claude manually to continue."
        ))),
    }
}
pub fn save_and_reopen(index: usize, expected: &str, target: &LaunchTarget) -> io::Result<()> {
    finish_save(|| capture(index, expected), || reopen_claude(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chromium_filename_pairs_restore_concurrently_without_temp_collisions() {
        let root = std::env::temp_dir().join(format!("muisland-names-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let names = ["Local Storage/leveldb/LOG", "Local Storage/leveldb/LOG.old", "Session Storage/LOG", "Session Storage/LOG.old", "Network/Network Persistent State", "Network/Network Persistent State.bad"];
        let files: Vec<_> = names.iter().enumerate().map(|(i, p)| (root.join(p), vec![i as u8 + 1; 128])).collect();
        // These are the exact name pairs that forced every real restore down
        // the old serial fallback. They must now take the parallel writer.
        assert_eq!(files[0].0.with_extension("island-tmp"), files[1].0.with_extension("island-tmp"));
        write_session_files(&files).unwrap();
        for (p, bytes) in &files { assert_eq!(fs::read(p).unwrap(), *bytes); }
        for dir in [root.join("Local Storage/leveldb"), root.join("Session Storage"), root.join("Network")] {
            assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn parallel_session_writers_finish_before_reporting_an_error() {
        let root = std::env::temp_dir().join(format!("muisland-writers-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("blocked"), b"not a directory").unwrap();
        let files: Vec<_> = (0..16).map(|i| (if i == 0 { root.join("blocked/file") } else { root.join(format!("file-{i}")) }, vec![i as u8; 128])).collect();
        assert!(write_session_files(&files).is_err());
        for (p, bytes) in &files[2..] { assert_eq!(fs::read(p).unwrap(), *bytes); }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn packed_sessions_keep_legacy_restore_cloud_wire_and_rollback_compatible() {
        let root = std::env::temp_dir().join(format!("muisland-packed-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let live = root.join("live");
        let dest = root.join("restore");
        fs::create_dir_all(live.join("Network")).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(live.join("config.json"), br#"{"lastKnownAccountUuid":"fake-account","theme":"dark"}"#).unwrap();
        fs::write(live.join("Local State"), b"fake-local-key").unwrap();
        fs::write(live.join("Network/Cookies"), b"fake-session-cookie").unwrap();
        fs::write(dest.join("config.json"), br#"{"theme":"light","lastKnownAccountUuid":"previous"}"#).unwrap();
        select_workspace(Some(root.clone()));
        let profile = account_dir(1).unwrap();
        save_snapshot(&live, &profile).unwrap();
        assert!(!fs::read(profile.join(SESSION_PACK)).unwrap().windows(19).any(|w| w == b"fake-session-cookie"));
        assert_eq!(account_identity(1).unwrap(), "fake-account");
        assert_eq!(saved_session_file(1, "Local State").unwrap(), b"fake-local-key");
        let wire = cloud_export(1).unwrap();
        assert_eq!(wire["Network/Cookies"], b"fake-session-cookie");
        assert!(!wire.contains_key(SESSION_PACK));
        assert!(cloud_stamp(1).unwrap().contains(SESSION_PACK));
        copy_packed_snapshot(&profile, &root.join("rollback")).unwrap();
        restore_snapshot(&root.join("rollback"), &dest).unwrap();
        assert_eq!(fs::read(dest.join("Network/Cookies")).unwrap(), b"fake-session-cookie");
        let config: Value = serde_json::from_slice(&fs::read(dest.join("config.json")).unwrap()).unwrap();
        assert_eq!(config["theme"], "light");
        // The old per-file layout remains importable and restorable.
        let legacy = root.join("legacy");
        for (p, bytes) in &wire { write_atomic(&legacy.join(p), &dpapi(bytes, true).unwrap()).unwrap(); }
        restore_snapshot(&legacy, &dest).unwrap();
        assert_eq!(fs::read(dest.join("Local State")).unwrap(), b"fake-local-key");
        let before = fs::read(dest.join("config.json")).unwrap();
        let invalid = BTreeMap::from([("../escape".into(), b"invalid".to_vec())]);
        write_pack(&profile, &invalid).unwrap();
        assert!(restore_snapshot(&profile, &dest).is_err());
        assert_eq!(fs::read(dest.join("config.json")).unwrap(), before);
        assert_eq!(fs::read(dest.join("Network/Cookies")).unwrap(), b"fake-session-cookie");
        select_workspace(None);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    #[ignore = "diagnostic: gracefully restarts the real idle Claude without switching accounts"]
    fn measure_real_claude_restart_and_encrypted_snapshot() {
        assert!(claude_running());
        let original_identity = crate::usage::current_account_identity().unwrap();
        let launch = claude_launch_target();
        let started = std::time::Instant::now();
        let closed = close_claude_for_save();
        println!("Real Claude close: {}ms, success={}", started.elapsed().as_millis(), closed.is_ok());
        if closed.is_ok() {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("claude-timing-{}", std::process::id()));
            let measured = timed("diagnostic.encrypted-snapshot", || save_snapshot(&find_claude().unwrap(), &root));
            println!("Encrypted snapshot success={}", measured.is_ok());
            if measured.is_ok() {
                let backup = root.with_extension("rollback");
                timed("diagnostic.reuse-backup", || copy_packed_snapshot(&root, &backup)).unwrap();
                // Restore the JUST-captured session to the same live location:
                // measure the full rewrite without selecting a different account.
                let restored = timed("diagnostic.restore-same-account", || restore_snapshot(&root, &find_claude().unwrap()));
                println!("Same-account restore success={}", restored.is_ok());
                let _ = timed("diagnostic.share", || crate::sessions::share(&find_claude().unwrap(), &root.join("replaced")));
                let _ = fs::remove_dir_all(&backup);
            }
            let _ = fs::remove_dir_all(&root);
        }
        let reopened = timed("diagnostic.reopen", || reopen_claude(&launch));
        println!("Real Claude total restart: {}ms, success={}", started.elapsed().as_millis(), reopened.is_ok());
        reopened.unwrap();
        closed.unwrap();
        assert_eq!(crate::usage::current_account_identity().unwrap(), original_identity);
    }
    #[test]
    fn failed_close_reopens_original_app_and_keeps_the_operation_failed() {
        use std::cell::Cell;
        let reopened = Cell::new(false);
        assert!(close_and_recover(|| Err(io::Error::other("Still closing")), || { reopened.set(true); Ok(()) }).is_err());
        assert!(reopened.get());
        reopened.set(false);
        assert!(close_and_recover(|| Ok(()), || { reopened.set(true); Ok(()) }).is_ok());
        assert!(!reopened.get(), "successful Quit stays closed until the switch commits");
    }
    #[test]
    fn save_reopens_claude_on_success_and_on_capture_failure() {
        use std::cell::RefCell;
        let events = RefCell::new(Vec::new());
        assert!(finish_save(
            || {
                events.borrow_mut().push("save");
                Ok(())
            },
            || {
                events.borrow_mut().push("reopen");
                Ok(())
            }
        )
        .is_ok());
        assert_eq!(*events.borrow(), ["save", "reopen"]);
        events.borrow_mut().clear();
        assert!(finish_save(
            || {
                events.borrow_mut().push("save");
                Err(io::Error::other("No valid session"))
            },
            || {
                events.borrow_mut().push("reopen");
                Ok(())
            }
        )
        .is_err());
        assert_eq!(*events.borrow(), ["save", "reopen"]);
    }
    #[test]
    fn replacing_a_snapshot_preserves_old_copy_and_failed_install_rolls_back() {
        let root = std::env::temp_dir().join(format!(
            "muisland-save-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let dest = root.join("account");
        let stage = root.join("stage");
        let versions = root.join("versions");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("auth.bin"), b"old").unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("auth.bin"), b"new").unwrap();
        install_snapshot(&stage, &dest, &versions, 1).unwrap();
        assert_eq!(fs::read(dest.join("auth.bin")).unwrap(), b"new");
        let archived = fs::read_dir(&versions)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(archived.join("auth.bin")).unwrap(), b"old");
        assert!(install_snapshot(&root.join("missing"), &dest, &versions, 1).is_err());
        assert_eq!(fs::read(dest.join("auth.bin")).unwrap(), b"new");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn superseded_copies_are_pruned_per_slot_and_sign_in_is_cleared_locally() {
        let root = std::env::temp_dir().join(format!(
            "muisland-prune-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let versions = root.join("versions");
        for name in [
            "account-1-10",
            "account-1-20",
            "account-1-30",
            "account-1-40",
            "account-1-9",
            "account-12-5",
            "account-2-1",
        ] {
            fs::create_dir_all(versions.join(name)).unwrap();
        }
        prune_versions(&versions, 1);
        let mut left = fs::read_dir(&versions)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        left.sort();
        assert_eq!(
            left,
            [
                "account-1-20",
                "account-1-30",
                "account-1-40",
                "account-12-5",
                "account-2-1"
            ]
        );
        let claude = root.join("claude");
        fs::create_dir_all(claude.join("Network")).unwrap();
        fs::create_dir_all(claude.join("Local Storage").join("leveldb")).unwrap();
        fs::write(claude.join("Network").join("Cookies"), b"session").unwrap();
        fs::write(claude.join("Local State"), b"{}").unwrap();
        fs::write(
            claude.join("config.json"),
            br#"{"oauth:tokenCache":"x","lastKnownAccountUuid":"a","theme":"dark"}"#,
        )
        .unwrap();
        clear_sign_in(&claude).unwrap();
        assert!(!claude.join("Network").exists());
        assert!(!claude.join("Local Storage").exists());
        assert!(claude.join("Local State").exists());
        let config: Value =
            serde_json::from_slice(&fs::read(claude.join("config.json")).unwrap()).unwrap();
        assert_eq!(config, serde_json::json!({"theme":"dark"}));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn codex_desktop_filter_excludes_cli_and_separate_chatgpt_installations() {
        let package =
            Path::new(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.0_x64__2p2nqsd0c76g0\app");
        assert!(is_codex_desktop(&package.join("ChatGPT.exe")));
        assert!(is_codex_desktop(&package.join("Codex.exe")));
        assert!(!is_codex_desktop(&package.join(r"resources\codex.exe")));
        assert!(!is_codex_desktop(Path::new(
            r"C:\OpenAI\Codex\bin\123\codex.exe"
        )));
        assert!(!is_codex_desktop(Path::new(
            r"C:\OpenAI.ChatGPT_1_x64__2p2nqsd0c76g0\app\ChatGPT.exe"
        )));
    }
    #[test]
    fn desktop_process_filter_excludes_bundled_and_user_cli() {
        assert!(is_desktop_executable(Path::new(
            r"C:\Program Files\WindowsApps\Claude_4\app\Claude.exe"
        )));
        assert!(!is_desktop_executable(Path::new(
            r"C:\Users\me\AppData\Local\Claude-Data\claude-code\2\claude.exe"
        )));
        assert!(!is_desktop_executable(Path::new(
            r"C:\Users\me\.local\bin\claude.exe"
        )));
    }
    #[test]
    fn quit_menu_never_selects_sign_out() {
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            let menu = CreatePopupMenu();
            let label = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
            AppendMenuW(menu, MF_STRING, 10, label("Sign out").as_ptr());
            AppendMenuW(menu, MF_STRING, 11, label("Exit fullscreen").as_ptr());
            AppendMenuW(menu, MF_STRING, 12, label("E&xit\tAlt+F4").as_ptr());
            assert_eq!(quit_menu_command(menu, 0), Some(12));
            DestroyMenu(menu);
        }
    }
}

#[cfg(test)]
mod cookie_layout_tests {
    use super::*;
    unsafe extern "C" {
        fn sqlite3_exec(
            db: *mut core::ffi::c_void,
            sql: *const i8,
            callback: *const core::ffi::c_void,
            data: *mut core::ffi::c_void,
            error: *mut *mut i8,
        ) -> i32;
    }
    #[test]
    fn root_and_network_cookies_are_recognised_without_oauth() {
        let root =
            std::env::temp_dir().join(format!("muisland-cookie-layout-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Network")).unwrap();
        let path =
            std::ffi::CString::new(root.join("Cookies").to_string_lossy().as_bytes()).unwrap();
        let mut db = std::ptr::null_mut();
        unsafe {
            assert_eq!(
                sqlite3_open_v2(path.as_ptr(), &mut db, 6, std::ptr::null()),
                0
            );
            assert_eq!(sqlite3_exec(db, c"CREATE TABLE cookies(name TEXT,host_key TEXT); INSERT INTO cookies VALUES('sessionKey','.evilclaude.ai')".as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut()),0);
            assert!(!session_cookie_present(&root));
            assert_eq!(
                sqlite3_exec(
                    db,
                    c"INSERT INTO cookies VALUES('sessionKey','.claude.ai')".as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut()
                ),
                0
            );
            sqlite3_close(db);
        }
        assert!(session_cookie_present(&root));
        std::fs::rename(root.join("Cookies"), root.join("Network/Cookies")).unwrap();
        assert!(session_cookie_present(&root));
        std::fs::remove_dir_all(root).unwrap();
    }
}
