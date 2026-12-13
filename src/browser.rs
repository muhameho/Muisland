//! Dedicated Chromium user-data directories. Never touches the user's usual browser.
use std::{env, fs, io, path::{Path, PathBuf}, process::Command};
use std::os::windows::{fs::MetadataExt, process::CommandExt};

const BROWSERS: [&str; 4] = ["brave.exe", "chrome.exe", "msedge.exe", "chromium.exe"];

fn url(provider: usize) -> io::Result<&'static str> {
    match provider {
        0 => Ok("https://claude.ai/"),
        1 => Ok("https://chatgpt.com/"),
        _ => Err(io::Error::other("Unknown browser account provider.")),
    }
}

fn account_dir(base: &Path, provider: usize, id: &str) -> io::Result<PathBuf> {
    url(provider)?;
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(io::Error::other("Invalid browser account ID."));
    }
    let mut sibling = base.file_name().ok_or_else(|| io::Error::other("Missing profile directory."))?.to_os_string();
    sibling.push(".browser-profiles");
    Ok(base.with_file_name(sibling).join(if provider == 0 { "claude" } else { "chatgpt" }).join(id))
}
pub fn folder(provider: usize, id: &str) -> io::Result<PathBuf> {
    account_dir(&crate::profiles::base()?, provider, id)
}

fn private_dir(path: &Path) -> io::Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_attributes() & 0x400 != 0 || !metadata.is_dir() {
            return Err(io::Error::other("Browser profile cannot use links or junctions."));
        }
        return Ok(());
    }
    fs::create_dir(path)
}

pub(crate) fn candidates() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::*;
    let mut preferred = String::new();
    unsafe {
        let key: Vec<u16> = "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\https\\UserChoice\0".encode_utf16().collect();
        let value: Vec<u16> = "ProgId\0".encode_utf16().collect();
        let mut buffer = [0u16; 256];
        let mut bytes = (buffer.len() * 2) as u32;
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes) == 0 {
            preferred = String::from_utf16_lossy(&buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())]).to_lowercase();
        }
    }
    let mut brands = [
        ("brave", "BraveSoftware/Brave-Browser/Application/brave.exe"),
        ("chrome", "Google/Chrome/Application/chrome.exe"),
        ("msedge", "Microsoft/Edge/Application/msedge.exe"),
        ("chromium", "Chromium/Application/chromium.exe"),
    ];
    brands.sort_by_key(|(brand, _)| !preferred.contains(brand));
    let mut found = Vec::new();
    for (_, relative) in brands {
        for variable in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(folder) = env::var_os(variable) {
                let path = PathBuf::from(folder).join(relative);
                if path.is_file() { found.push(path); }
            }
        }
    }
    found
}

fn launch_command(executable: &Path, data: &Path, provider: usize, managed: bool) -> io::Result<Command> {
    let mut command = Command::new(executable);
    command.creation_flags(0x0800_0000)
        .env_remove("ELECTRON_RUN_AS_NODE")
        .arg(format!("--user-data-dir={}", data.display()))
        .args(["--no-first-run", "--no-default-browser-check"]);
    if managed { command.args(["--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0"]); }
    command.args(["--new-window", if managed { "about:blank" } else { url(provider)? }]);
    Ok(command)
}

pub fn open(provider: usize, id: &str, managed: bool) -> io::Result<()> {
    let base = crate::profiles::base()?;
    let folder = account_dir(&base, provider, id)?;
    // Outside the vault: account imports must not copy a running browser's DBs.
    let root = folder.parent().unwrap().parent().unwrap();
    fs::create_dir_all(root.parent().ok_or_else(|| io::Error::other("Missing browser root."))?)?;
    for path in [root, folder.parent().unwrap(), &folder, &folder.join("UserData")] {
        private_dir(path)?;
    }
    let metadata = folder.join("launcher.json");
    let executable = if metadata.try_exists()? {
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&metadata)?)?;
        PathBuf::from(value["executable"].as_str().ok_or_else(|| io::Error::other("Invalid saved browser."))?)
    } else {
        let executable = candidates().into_iter().next().ok_or_else(|| io::Error::other("Install Brave, Chrome, Edge or Chromium to open isolated browser accounts."))?;
        crate::profiles::write_atomic(&metadata, &serde_json::to_vec(&serde_json::json!({"executable":executable}))?)?;
        executable
    };
    if !executable.is_absolute() || !executable.is_file() || !executable.file_name().is_some_and(|n| BROWSERS.iter().any(|b| n.eq_ignore_ascii_case(b))) {
        return Err(io::Error::other("This account's browser is unavailable. Reinstall that browser to keep its saved session."));
    }
    launch_command(&executable, &folder.join("UserData"), provider, managed)?.spawn()?;
    if managed { crate::browser_session::restore_and_watch(provider, id, &folder.join("UserData"))?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_follow_ids_and_isolate_users_and_providers() {
        let base = Path::new(r"C:\Users\Example\MuIslandUsers\user-one");
        let id = "a".repeat(32);
        let a = account_dir(base, 0, &id).unwrap();
        assert_eq!(a, account_dir(base, 0, &id).unwrap());
        assert_ne!(a, account_dir(base, 1, &id).unwrap());
        assert_ne!(a, account_dir(base, 0, &"b".repeat(32)).unwrap());
        assert_ne!(a, account_dir(&base.with_file_name("user-two"), 0, &id).unwrap());
        assert!(!a.starts_with(base));
        assert!(account_dir(base, 0, "../escape").is_err());
        assert!(account_dir(base, 2, &id).is_err());
    }
    #[test]
    fn browser_launch_keeps_paths_in_one_argument_and_pins_provider_urls() {
        let path = Path::new(r"C:\Profiles with spaces\حساب\UserData");
        let command = launch_command(Path::new("brave.exe"), path, 1, false).unwrap();
        let args: Vec<_> = command.get_args().map(|v| v.to_string_lossy().into_owned()).collect();
        assert_eq!(args[0], format!("--user-data-dir={}", path.display()));
        assert_eq!(args.last().unwrap(), "https://chatgpt.com/");
        assert!(!args.iter().any(|a| a == "--incognito"));
    }
}
