//! Portable cookies from MuIsland-owned browser profiles. No default-profile access.
use serde_json::{json, Value};
use std::{collections::BTreeSet, ffi::c_void, fs, io, path::{Path, PathBuf}, ptr::{null, null_mut}, sync::{Mutex, OnceLock}, time::{Duration, Instant}};
use windows_sys::Win32::Networking::WinHttp::*;
pub const ERROR: &str = "Browser session sync is unavailable. Existing browser profiles were kept.";
pub const CONFLICT: &str = "Browser sessions changed on both devices. Choose which copy to keep.";
pub const LIMIT: usize = 80_000;
static LOCK: Mutex<()> = Mutex::new(());
static WATCHERS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
fn error() -> io::Error { io::Error::other(ERROR) }
fn valid_id(id: &str) -> bool { id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) }
fn path(provider: usize, id: &str) -> io::Result<PathBuf> {
    if provider > 1 || !valid_id(id) { return Err(error()); }
    Ok(crate::profiles::base()?.join("browser").join(if provider == 0 { "claude" } else { "codex" }).join(format!("{id}.bin")))
}
fn load(provider: usize, id: &str) -> io::Result<Option<Value>> {
    let p = path(provider, id)?;
    if !p.try_exists()? { return Ok(None); }
    let bytes = fs::read(p)?;
    if bytes.len() > 128_000 { return Err(error()); }
    Ok(Some(serde_json::from_slice(&crate::profiles::dpapi(&bytes, false)?)?))
}
fn save(provider: usize, id: &str, value: &Value) -> io::Result<()> {
    crate::profiles::write_atomic(&path(provider, id)?, &crate::profiles::dpapi(&serde_json::to_vec(value)?, true)?)
}
pub fn read(provider: usize, id: &str) -> io::Result<Option<Value>> {
    let _guard = LOCK.lock().map_err(|_| error())?;
    load(provider, id)
}
pub fn normalize(provider: usize, cookies: &Value) -> io::Result<Value> {
    let roots: &[&str] = match provider { 0 => &["claude.ai"], 1 => &["chatgpt.com", "openai.com"], _ => return Err(error()) };
    let list = cookies.as_array().filter(|v| v.len() <= 1000).ok_or_else(error)?;
    let mut result = Vec::new();
    for cookie in list {
        let domain = cookie["domain"].as_str().unwrap_or("").trim_start_matches('.').to_lowercase();
        if !roots.iter().any(|root| domain == *root || domain.ends_with(&format!(".{root}"))) { continue; }
        let name = cookie["name"].as_str().ok_or_else(error)?;
        let value = cookie["value"].as_str().ok_or_else(error)?;
        if name.len() > 256 || value.len() > 16384 || name.chars().chain(value.chars()).any(|c| c < ' ') { return Err(error()); }
        if name.starts_with("__cf") || name.starts_with("cf_") { continue; }
        let p = cookie["path"].as_str().filter(|s| s.starts_with('/') && s.len() <= 2048).ok_or_else(error)?;
        let _ = p;
        if !cookie["secure"].is_boolean() || !cookie["httpOnly"].is_boolean() { return Err(error()); }
        let expires = match cookie.get("expires") { Some(v) => v.as_f64().filter(|v| v.is_finite()).ok_or_else(error)?, None => -1. };
        if expires > 0. && expires <= crate::accounts::now() as f64 { continue; }
        if let Some(partition) = cookie.get("partitionKey") {
            if !matches!(partition["topLevelSite"].as_str(), Some("https://claude.ai" | "https://chatgpt.com" | "https://openai.com")) { continue; }
        }
        let mut row = serde_json::Map::new();
        for key in ["name", "value", "domain", "path", "secure", "httpOnly", "sameSite", "expires", "priority", "sourceScheme", "sourcePort", "partitionKey"] {
            if key == "expires" && expires <= 0. { continue; }
            if let Some(value) = cookie.get(key) { row.insert(key.into(), value.clone()); }
        }
        result.push(Value::Object(row));
    }
    result.sort_by_key(Value::to_string);
    let value = Value::Array(result);
    if value.to_string().len() > LIMIT { return Err(io::Error::other("Browser session is too large to sync safely.")); }
    Ok(value)
}
pub fn authenticated(provider: usize, cookies: &Value) -> bool {
    cookies.as_array().is_some_and(|rows| rows.iter().any(|c| c["secure"] == true && c["name"].as_str().is_some_and(|n| if provider == 0 { matches!(n, "sessionKey" | "__Secure-sessionKey") } else { n.starts_with("__Secure-") && n.contains("session-token") })))
}
pub fn capture(provider: usize, id: &str, cookies: &Value) -> io::Result<()> {
    let cookies = normalize(provider, cookies)?;
    if !authenticated(provider, &cookies) { return Ok(()); }
    let _guard = LOCK.lock().map_err(|_| error())?;
    let old = load(provider, id)?;
    if old.as_ref().is_some_and(|v| v["pending"] == true || v["cookies"] == cookies) { return Ok(()); }
    let snapshot = crate::cloud::new_browser_snapshot().map_err(io::Error::other)?;
    save(provider, id, &json!({"version":1,"snapshot":snapshot,"base":old.as_ref().and_then(|v| v["base"].as_str()).unwrap_or(""),"pending":false,"cookies":cookies}))
}
pub fn stage(provider: usize, id: &str, remote: &Value, force: bool) -> io::Result<()> {
    let cookies = normalize(provider, &remote["cookies"])?;
    if !remote["snapshot"].as_str().is_some_and(valid_id) || !authenticated(provider, &cookies) { return Err(io::Error::other("Saved browser session expired or is unsupported. Sign in to the website again.")); }
    let _guard = LOCK.lock().map_err(|_| error())?;
    if load(provider, id)?.is_some_and(|v| v["snapshot"] != v["base"]) && !force { return Err(io::Error::other(CONFLICT)); }
    save(provider, id, &json!({"version":1,"snapshot":remote["snapshot"],"base":remote["snapshot"],"pending":true,"cookies":cookies}))
}
pub fn acknowledge(provider: usize, id: &str, snapshot: &Value) -> io::Result<()> {
    let _guard = LOCK.lock().map_err(|_| error())?;
    if let Some(mut local) = load(provider, id)? {
        local["base"] = snapshot.clone();
        save(provider, id, &local)?;
    }
    Ok(())
}
pub fn copy_seed(source: &Path, settings: &crate::accounts::Settings, target: &crate::accounts::Settings) -> io::Result<()> {
    let destination = crate::profiles::base()?;
    if source == destination { return Ok(()); }
    let rows = |s: &crate::accounts::Settings| s.accounts.iter().map(|a| (s.provider, a)).chain(s.other_accounts.iter().map(|a| (1 - s.provider, a))).filter(|(_, a)| !a.draft).map(|(p, a)| (p, a.sync_id.clone())).collect::<Vec<_>>();
    let existing = rows(target);
    for (provider, id) in rows(settings).into_iter().filter(|pair| existing.contains(pair)) {
        crate::profiles::select_workspace(Some(source.to_path_buf()));
        capture_open(provider, &id);
        let result = read(provider, &id);
        crate::profiles::select_workspace(Some(destination.clone()));
        if let Some(mut value) = result? {
            let _guard = LOCK.lock().map_err(|_| error())?;
            if load(provider, &id)?.is_none() {
                value["base"] = json!("");
                value["pending"] = json!(true);
                save(provider, &id, &value)?;
            }
        }
    }
    Ok(())
}
struct Handle(*mut c_void);
impl Drop for Handle { fn drop(&mut self) { unsafe { WinHttpCloseHandle(self.0); } } }
fn handle(value: *mut c_void) -> io::Result<Handle> { if value.is_null() { Err(error()) } else { Ok(Handle(value)) } }
fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(Some(0)).collect() }
pub struct Cdp { socket: Handle, _request: Handle, _connection: Handle, _session: Handle, next: u64 }
impl Cdp {
    fn connect(profile: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(profile.join("DevToolsActivePort"))?;
        let lines: Vec<_> = text.lines().collect();
        if lines.len() != 2 || lines[1].len() > 128 || !lines[1].starts_with("/devtools/browser/") || !lines[1].bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-')) { return Err(error()); }
        let port = lines[0].parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(error)?;
        unsafe {
            let session = handle(WinHttpOpen(wide("MuIslandBrowserSync/1").as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0))?;
            if WinHttpSetTimeouts(session.0, 1500, 1500, 5000, 10000) == 0 { return Err(error()); }
            let connection = handle(WinHttpConnect(session.0, wide("127.0.0.1").as_ptr(), port, 0))?;
            let request = handle(WinHttpOpenRequest(connection.0, wide("GET").as_ptr(), wide(lines[1]).as_ptr(), null(), null(), null(), 0))?;
            if WinHttpSetOption(request.0, WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, null(), 0) == 0 || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(request.0, null_mut()) == 0 { return Err(error()); }
            let socket = handle(WinHttpWebSocketCompleteUpgrade(request.0, 0))?;
            Ok(Self { socket, _request: request, _connection: connection, _session: session, next: 0 })
        }
    }
    fn wait(profile: &Path) -> io::Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Ok(client) = Self::connect(profile) { return Ok(client); }
            if Instant::now() >= deadline { return Err(io::Error::other("Close this account's browser windows once, then Open in browser to enable encrypted session sync.")); }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    pub fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.next += 1;
        let request = serde_json::to_vec(&json!({"id":self.next,"method":method,"params":params}))?;
        unsafe {
            if WinHttpWebSocketSend(self.socket.0, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, request.as_ptr().cast(), request.len() as u32) != 0 { return Err(error()); }
            let deadline = Instant::now() + Duration::from_secs(15);
            let mut message = Vec::new();
            while Instant::now() < deadline {
                let mut buffer = [0u8; 65536];
                let mut count = 0;
                let mut kind = 0;
                if WinHttpWebSocketReceive(self.socket.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut count, &mut kind) != 0 || !matches!(kind, WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE | WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE) { return Err(error()); }
                message.extend_from_slice(&buffer[..count as usize]);
                if message.len() > 2 * 1024 * 1024 { return Err(error()); }
                if kind == WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE { continue; }
                let value: Value = serde_json::from_slice(&message)?;
                message.clear();
                if value["id"].as_u64() == Some(self.next) {
                    if value.get("error").is_some() { return Err(error()); }
                    return Ok(value["result"].clone());
                }
            }
            Err(error())
        }
    }
}
pub fn capture_open(provider: usize, id: &str) {
    let Ok(folder) = crate::browser::folder(provider, id) else { return; };
    if let Ok(mut client) = Cdp::connect(&folder.join("UserData")) {
        if let Ok(value) = client.call("Storage.getCookies", json!({})) { let _ = capture(provider, id, &value["cookies"]); }
    }
}
pub fn restore_and_watch(provider: usize, id: &str, profile: &Path) -> io::Result<()> {
    let mut client = Cdp::wait(profile)?;
    {
        let _guard = LOCK.lock().map_err(|_| error())?;
        if let Some(mut local) = load(provider, id)? {
            if local["pending"] == true {
                let cookies = normalize(provider, &local["cookies"])?;
                client.call("Storage.setCookies", json!({"cookies":cookies}))?;
                local["pending"] = json!(false);
                save(provider, id, &local)?;
            }
        }
    }
    client.call("Target.createTarget", json!({"url":if provider == 0 { "https://claude.ai/" } else { "https://chatgpt.com/" }}))?;
    if let Ok(value) = client.call("Storage.getCookies", json!({})) { capture(provider, id, &value["cookies"])?; }
    let watchers = WATCHERS.get_or_init(Default::default);
    if !watchers.lock().map_err(|_| error())?.insert(profile.to_path_buf()) { return Ok(()); }
    let profile = profile.to_path_buf();
    let id = id.to_string();
    crate::profiles::spawn_worker(move || {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let Ok(mut client) = Cdp::connect(&profile) else { break; };
            let Ok(value) = client.call("Storage.getCookies", json!({})) else { break; };
            if capture(provider, &id, &value["cookies"]).is_err() { break; }
        }
        if let Ok(mut watchers) = WATCHERS.get().unwrap().lock() { watchers.remove(&profile); }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cookie_scope_excludes_other_sites_and_device_bound_challenges() {
        let cookie = |domain: &str, name: &str| json!({"domain":domain,"name":name,"value":"invented-value","path":"/","secure":true,"httpOnly":true});
        let normalized = normalize(0, &json!([cookie(".claude.ai", "sessionKey"), cookie(".google.com", "SID"), cookie("evilclaude.ai", "sessionKey"), cookie(".claude.ai", "cf_clearance")])).unwrap();
        assert_eq!(normalized.as_array().unwrap().len(), 1);
        assert!(authenticated(0, &normalized));
        assert!(!authenticated(1, &normalized));
    }
    #[test]
    #[ignore = "Launches only a disposable installed Chromium profile; run explicitly on a desktop host"]
    fn real_chromium_transport_roundtrip_without_real_logins() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let executable = crate::browser::candidates().into_iter().next().expect("Chromium browser installed");
        let root = std::env::temp_dir().join(format!("muisland-browser-transport-{}-{}", std::process::id(), crate::accounts::now()));
        fs::create_dir(&root).unwrap();
        let result = std::panic::catch_unwind(|| {
            let mut process = Command::new(executable).creation_flags(0x08000000)
                .arg(format!("--user-data-dir={}", root.display()))
                .args(["--headless=new", "--disable-gpu", "--disable-background-networking", "--disable-component-update", "--disable-sync", "--no-first-run", "--no-default-browser-check", "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0", "about:blank"])
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let outcome = (|| -> io::Result<()> {
                let mut client = Cdp::wait(&root)?;
                client.call("Storage.setCookies", json!({"cookies":[{"name":"sessionKey","value":"invented-transport-fixture","domain":"claude.ai","path":"/","secure":true,"httpOnly":true}]}))?;
                let cookies = client.call("Storage.getCookies", json!({}))?;
                assert!(normalize(0, &cookies["cookies"])?.as_array().unwrap().iter().any(|c| c["value"] == "invented-transport-fixture"));
                let _ = client.call("Browser.close", json!({}));
                Ok(())
            })();
            let deadline = Instant::now() + Duration::from_secs(5);
            while process.try_wait().unwrap().is_none() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
            if process.try_wait().unwrap().is_none() { process.kill().unwrap(); }
            let _ = process.wait();
            outcome.unwrap();
        });
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert!(root.file_name().unwrap().to_string_lossy().starts_with("muisland-browser-transport-"));
        let _ = fs::remove_dir_all(root);
        if let Err(panic) = result { std::panic::resume_unwind(panic); }
    }
}
