//! Codex file-auth profiles and read-only official app-server quota requests.
use crate::{
    accounts::{self, SwitchTarget},
    profiles,
    usage::{Usage, Window},
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};
pub fn home() -> io::Result<PathBuf> {
    let path = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".codex")))
        .ok_or_else(|| io::Error::other("Codex home not found"))?;
    if path == desktop_home()? {
        let path: PathBuf = serde_json::from_slice(&fs::read(
            profiles::guest_base()?.join("codex-terminal-home.json"),
        )?)
        .map_err(io::Error::other)?;
        return Ok(path);
    }
    Ok(path)
}
fn dir() -> io::Result<PathBuf> {
    Ok(profiles::base()?.join("codex"))
}
fn snapshot(slot: usize) -> io::Result<PathBuf> {
    Ok(dir()?.join(format!("account-{slot}.bin")))
}
fn read_live() -> io::Result<Value> {
    serde_json::from_slice(&fs::read(home()?.join("auth.json"))?).map_err(|_| {
        io::Error::other(
            "Codex sign-in is unreadable. Sign in using Codex CLI with file credential storage.",
        )
    })
}
fn stored(slot: usize) -> io::Result<Value> {
    serde_json::from_slice(&profiles::dpapi(&fs::read(snapshot(slot)?)?, false)?)
        .map_err(|_| io::Error::other("Saved Codex sign-in is invalid"))
}
pub fn identity(auth: &Value) -> io::Result<String> {
    auth["tokens"]["account_id"].as_str().filter(|id|!id.is_empty()).map(str::to_owned).ok_or_else(||io::Error::other("Sign in to Codex with ChatGPT using file credentials. API-key and OS-keyring logins cannot be saved as ChatGPT quota profiles."))
}
pub fn current_identity() -> io::Result<String> {
    identity(&read_live()?)
}
pub fn desktop_home() -> io::Result<PathBuf> {
    crate::codex_desktop::home()
}
pub fn prepare_desktop_home() -> io::Result<()> {
    crate::codex_desktop::prepare()
}
pub fn desktop_launch_target() -> io::Result<profiles::LaunchTarget> {
    Ok(profiles::LaunchTarget::CodexDesktop(
        profiles::codex_executable()?,
    ))
}
pub fn open_desktop() -> io::Result<()> {
    let target = desktop_launch_target()?;
    if profiles::codex_isolated_or_closed()? && desktop_home()?.join(".muisland-ready").is_file() {
        return profiles::reopen_codex(&target);
    }
    profiles::close_codex_for_switch()?;
    profiles::reopen_codex(&target)
}
fn identity_at(home: PathBuf) -> io::Result<String> {
    identity(&serde_json::from_slice(&fs::read(home.join("auth.json"))?).map_err(io::Error::other)?)
}
pub fn current_identity_for(target: SwitchTarget) -> io::Result<String> {
    identity_at(current_home_for(target)?)
}
fn current_home_for(target: SwitchTarget) -> io::Result<PathBuf> {
    if target.desktop()
        && desktop_home()?.join(".muisland-ready").is_file()
        && profiles::codex_isolated_or_closed()?
    {
        desktop_home()
    } else {
        home()
    }
}
/// The home a Save reads. Normally the target's home; but when the user signed
/// in to a new account in the OTHER home (e.g. `codex login` in Terminal while
/// switching targets Desktop, or Desktop opened from the Start menu), that
/// newer, not yet saved sign-in is the one meant to be saved.
fn save_source(slot: usize, target: SwitchTarget) -> io::Result<PathBuf> {
    let current = current_home_for(target)?;
    let other = if current == home()? { desktop_home()? } else { home()? };
    if !other.join("auth.json").is_file() || (other != home()? && !other.join(".muisland-ready").is_file()) {
        return Ok(current);
    }
    Ok(pick_save_source(current, other, |id| slot_holding(id, slot).is_some()))
}
fn pick_save_source(current: PathBuf, other: PathBuf, saved_elsewhere: impl Fn(&str) -> bool) -> PathBuf {
    let modified = |home: &PathBuf| fs::metadata(home.join("auth.json")).and_then(|m| m.modified()).ok();
    let current_saved = identity_at(current.clone()).map_or(true, |id| saved_elsewhere(&id));
    let other_new = identity_at(other.clone()).is_ok_and(|id| !saved_elsewhere(&id));
    if current_saved && other_new && modified(&other) > modified(&current) {
        other
    } else {
        current
    }
}
/// The account a Save of this slot would store.
pub fn identity_to_save(slot: usize, target: SwitchTarget) -> io::Result<String> {
    identity_at(save_source(slot, target)?)
}
pub fn account_identity(slot: usize) -> io::Result<String> {
    identity(&stored(slot)?)
}
pub fn saved(slot: usize) -> bool {
    snapshot(slot).is_ok_and(|p| p.is_file())
}
/// Plaintext Codex sign-in for the cloud copy, and its fingerprint.
pub fn cloud_export(slot: usize) -> io::Result<Vec<u8>> {
    profiles::dpapi(&fs::read(snapshot(slot)?)?, false)
}
pub fn cloud_stamp(slot: usize) -> io::Result<String> {
    let meta = fs::symlink_metadata(snapshot(slot)?)?;
    let changed = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|t| t.as_nanos())
        .unwrap_or(0);
    Ok(format!("{}:{changed}", meta.len()))
}
/// Installs a plaintext Codex sign-in into a slot that has none yet.
pub fn cloud_install(slot: usize, bytes: &[u8]) -> io::Result<()> {
    if !(1..=accounts::MAX_ACCOUNTS).contains(&slot) {
        return Err(io::Error::other("Invalid account slot"));
    }
    let auth: Value = serde_json::from_slice(bytes).map_err(|_| {
        io::Error::other("Saved Codex sign-in is invalid")
    })?;
    identity(&auth)?;
    if saved(slot) {
        return Err(io::Error::other("This account already has a saved sign-in"));
    }
    profiles::write_atomic(&snapshot(slot)?, &profiles::dpapi(bytes, true)?)
}
/// Another saved slot holding this Codex account, if any.
pub fn slot_holding(identity: &str, except: usize) -> Option<usize> {
    (1..=accounts::MAX_ACCOUNTS)
        .filter(|slot| *slot != except && saved(*slot))
        .find(|slot| account_identity(*slot).ok().as_deref() == Some(identity))
}
pub fn is_current_for(slot: usize, target: SwitchTarget) -> bool {
    let Ok(saved) = account_identity(slot) else {
        return false;
    };
    (!target.desktop() || profiles::codex_isolated_or_closed().unwrap_or(false))
        && (!target.terminal() || current_identity().ok().as_ref() == Some(&saved))
        && (!target.desktop()
            || identity_at(desktop_home().unwrap_or_default())
                .ok()
                .as_ref()
                == Some(&saved))
}
fn file_store_policy(config: &str) -> bool {
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == "cli_auth_credentials_store" {
                return value
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches(['\"', '\''])
                    == "file";
            }
        }
    }
    true
}
fn require_file_store_at(home: &std::path::Path) -> io::Result<()> {
    let config = match fs::read_to_string(home.join("config.toml")) {
        Ok(config) => config,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if file_store_policy(&config) {
        Ok(())
    } else {
        Err(io::Error::other("Codex is configured for keyring/auto/ephemeral credentials. This file-profile switcher will not change that storage policy."))
    }
}
pub fn save_for(slot: usize, target: SwitchTarget) -> io::Result<()> {
    let _guard = sign_in_lock();
    let source = save_source(slot, target)?;
    require_file_store_at(&source)?;
    let first = fs::read(source.join("auth.json"))?;
    let mut auth: Value = serde_json::from_slice(&first).map_err(io::Error::other)?;
    identity(&auth)?;
    if first != fs::read(source.join("auth.json"))? {
        return Err(io::Error::other(
            "Codex refreshed its sign-in while saving. Please retry.",
        ));
    }
    if let Ok(previous) = stored(slot) { prefer_newer(&mut auth, previous); }
    for path in [home()?, desktop_home()?] {
        if let Ok(bytes) = fs::read(path.join("auth.json")) {
            if let Ok(live) = serde_json::from_slice(&bytes) { prefer_newer(&mut auth, live); }
        }
    }
    if let Ok(previous) = fs::read(snapshot(slot)?) {
        profiles::write_atomic(
            &dir()?
                .join("saved-versions")
                .join(format!("{slot}-{}.bin", accounts::now())),
            &previous,
        )?;
    }
    profiles::write_atomic(&snapshot(slot)?, &profiles::dpapi(&serde_json::to_vec(&auth).map_err(io::Error::other)?, true)?)
}
pub fn switch_for(slot: usize, target: SwitchTarget) -> io::Result<()> {
    if target.desktop() {
        prepare_desktop_home()?;
    }
    let _guard = sign_in_lock();
    if target.terminal() && !profiles::codex_isolated_or_closed()? {
        return Err(io::Error::other("Open Codex Desktop from General once to separate its sign-in before switching Terminal. Use the Codex Desktop (Muisland) shortcut afterwards."));
    }
    // Preserve rotated refresh tokens before replacing either live home.
    for outgoing in 1..=accounts::MAX_ACCOUNTS {
        if saved(outgoing) {
            latest_auth(outgoing)?;
        }
    }
    let auth = latest_auth(slot)?;
    identity(&auth)?;
    let mut homes = Vec::new();
    if target.desktop() {
        homes.push(("desktop", desktop_home()?));
    }
    if target.terminal() {
        homes.push(("terminal", home()?));
    }
    replace_sign_ins(
        &homes,
        &serde_json::to_vec_pretty(&auth).map_err(io::Error::other)?,
        &dir()?,
    )
}
fn replace_sign_ins(
    homes: &[(&str, PathBuf)],
    bytes: &[u8],
    backup: &std::path::Path,
) -> io::Result<()> {
    let mut previous = Vec::new();
    for (name, home) in homes {
        require_file_store_at(home)?;
        let path = home.join("auth.json");
        let old = match fs::read(&path) {
            Ok(old) => Some(old),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        previous.push((name, path, old));
    }
    let manifest: Vec<Value> = previous
        .iter()
        .map(|(name, _, old)| json!({"home":name,"auth":old}))
        .collect();
    let encrypted = profiles::dpapi(
        &serde_json::to_vec(&manifest).map_err(io::Error::other)?,
        true,
    )?;
    let mut changes: Vec<_> = previous
        .into_iter()
        .map(|(_, path, _)| (path, Some(bytes.to_vec())))
        .collect();
    // Commit the complete encrypted backup in the same rollback transaction.
    changes.push((backup.join("previous-targets.bin"), Some(encrypted)));
    apply_sign_ins(&changes)
}
fn apply_sign_ins(files: &[(PathBuf, Option<Vec<u8>>)]) -> io::Result<()> {
    let previous: Vec<Option<Vec<u8>>> = files
        .iter()
        .map(|(path, _)| match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
        .collect::<io::Result<_>>()?;
    let apply = |path: &std::path::Path, bytes: &Option<Vec<u8>>| match bytes {
        Some(bytes) => profiles::write_atomic(path, bytes),
        None => match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    };
    for (index, (path, bytes)) in files.iter().enumerate() {
        if let Err(error) = apply(path, bytes) {
            for (i, (path, _)) in files[..index].iter().enumerate().rev() {
                if let Err(rollback) = apply(path, &previous[i]) {
                    return Err(io::Error::other(format!("Switch failed: {error}. Rollback failed: {rollback}. Encrypted backups were kept.")));
                }
            }
            return Err(error);
        }
    }
    Ok(())
}
pub fn rollback() -> io::Result<()> {
    let _guard = sign_in_lock();
    let backup = dir()?.join("previous-targets.bin");
    if backup.exists() {
        let rows: Vec<Value> = serde_json::from_slice(&profiles::dpapi(&fs::read(backup)?, false)?)
            .map_err(io::Error::other)?;
        if rows.iter().any(|row| row["home"] == "terminal")
            && !profiles::codex_isolated_or_closed()?
        {
            return Err(io::Error::other("Open Codex Desktop using its Muisland shortcut before restoring the Terminal sign-in."));
        }
        let mut restore = Vec::new();
        for row in rows {
            let name = row["home"].as_str().unwrap_or("");
            let home = match name {
                "desktop" => desktop_home()?,
                "terminal" => home()?,
                _ => return Err(io::Error::other("Invalid switch backup")),
            };
            require_file_store_at(&home)?;
            let bytes: Option<Vec<u8>> =
                serde_json::from_value(row["auth"].clone()).map_err(io::Error::other)?;
            if let Some(bytes) = bytes.as_ref() {
                identity(&serde_json::from_slice(&bytes).map_err(io::Error::other)?)?;
            }
            restore.push((home.join("auth.json"), bytes));
        }
        return apply_sign_ins(&restore);
    }
    require_file_store_at(&home()?)?;
    let bytes = profiles::dpapi(&fs::read(dir()?.join("previous.bin"))?, false)?;
    let auth: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    identity(&auth)?;
    profiles::write_atomic(&home()?.join("auth.json"), &bytes)
}
pub fn rollback_touches_desktop() -> io::Result<bool> {
    let path = dir()?.join("previous-targets.bin");
    if !path.exists() {
        return Ok(false);
    }
    let rows: Vec<Value> = serde_json::from_slice(&profiles::dpapi(&fs::read(path)?, false)?)
        .map_err(io::Error::other)?;
    Ok(rows.iter().any(|row| row["home"] == "desktop"))
}
pub fn archive(slot: usize) -> io::Result<Option<PathBuf>> {
    let path = snapshot(slot)?;
    if !path.exists() {
        return Ok(None);
    }
    let archive = dir()?
        .join("removed")
        .join(format!("{slot}-{}.bin", accounts::now()));
    fs::create_dir_all(archive.parent().unwrap())?;
    fs::rename(path, &archive)?;
    Ok(Some(archive))
}
pub fn restore_archive(slot: usize, archive: &std::path::Path) -> io::Result<()> {
    fs::rename(archive, snapshot(slot)?)
}
fn executable() -> io::Result<PathBuf> {
    if let Some(p) = std::env::var_os("MUISLAND_CODEX_BIN") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for path in std::env::split_paths(&paths) {
            let exe = path.join("codex.exe");
            if exe.is_file() {
                return Ok(exe);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local).join("OpenAI/Codex/bin");
        if let Ok(entries) = fs::read_dir(base) {
            let mut candidates = entries
                .flatten()
                .map(|p| p.path().join("codex.exe"))
                .filter(|p| p.is_file())
                .collect::<Vec<_>>();
            candidates.sort();
            if let Some(p) = candidates.pop() {
                return Ok(p);
            }
        }
    }
    Err(io::Error::other(
        "Codex CLI not found. Install Codex CLI or set MUISLAND_CODEX_BIN to codex.exe.",
    ))
}
pub fn parse_limits(v: &Value) -> io::Result<Usage> {
    let limits = v
        .get("rateLimitsByLimitId")
        .and_then(|m| m.get("codex"))
        .or_else(|| v.get("rateLimits"))
        .ok_or_else(|| io::Error::other("Codex returned no quota windows"))?;
    let window = |key: &str| {
        limits[key].as_object().and_then(|w| {
            let used = w.get("usedPercent")?.as_f64()?;
            if !used.is_finite() || !(0.0..=100.0).contains(&used) {
                return None;
            }
            Some(Window {
                used,
                resets: w.get("resetsAt").and_then(Value::as_u64),
            })
        })
    };
    let session = window("primary");
    let weekly = window("secondary");
    if session.is_none() && weekly.is_none() {
        return Err(io::Error::other("This Codex account has no usage readings"));
    }
    Ok(Usage {
        session,
        weekly,
        updated: accounts::now(),
        plan: limits["planType"]
            .as_str()
            .or(v["planType"].as_str())
            .unwrap_or("Codex")
            .into(),
    })
}
pub fn fetch_current() -> io::Result<Usage> {
    fetch_auth(read_live()?)
}
pub fn fetch(slot: usize) -> io::Result<Usage> {
    fetch_auth(latest_auth(slot)?)
}
fn refreshed_at(auth: &Value) -> u64 {
    auth["last_refresh"].as_str().and_then(crate::usage::parse_time).unwrap_or(0)
}
fn prefer_newer(auth: &mut Value, candidate: Value) {
    if identity(auth).ok().is_some()
        && identity(auth).ok() == identity(&candidate).ok()
        && refreshed_at(&candidate) > refreshed_at(auth)
    {
        *auth = candidate;
    }
}
fn latest_auth(slot: usize) -> io::Result<Value> {
    let original = stored(slot)?;
    let mut auth = original.clone();
    for path in [home()?, desktop_home()?] {
        if let Ok(bytes) = fs::read(path.join("auth.json")) {
            if let Ok(candidate) = serde_json::from_slice(&bytes) {
                prefer_newer(&mut auth, candidate);
            }
        }
    }
    if auth != original {
        let path = snapshot(slot)?;
        // Keep the previous encrypted version for recovery.
        profiles::write_atomic(&dir()?.join("saved-versions").join(format!("{slot}-{}.bin", accounts::now())), &fs::read(&path)?)?;
        profiles::write_atomic(&path, &profiles::dpapi(&serde_json::to_vec(&auth).map_err(io::Error::other)?, true)?)?;
    }
    Ok(auth)
}
/// Serializes every write to the live sign-ins and saved slots, so a background
/// sync can never put an outgoing account back over a switch in progress.
static SIGN_IN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn sign_in_lock() -> std::sync::MutexGuard<'static, ()> {
    SIGN_IN_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
/// Codex renews a ChatGPT sign-in after about eight days; a saved copy older
/// than this has likely been replaced by a rotated refresh token elsewhere.
const STALE_SECONDS: u64 = 8 * 24 * 60 * 60;
fn live_homes() -> io::Result<Vec<PathBuf>> {
    let mut homes = vec![home()?];
    let desktop = desktop_home()?;
    if desktop.join(".muisland-ready").is_file() {
        homes.push(desktop);
    }
    Ok(homes)
}
/// Gives every home that holds the SAME account the newest refresh of it.
/// Refresh tokens are single-use, so Terminal and Desktop sharing one account
/// must never keep different copies. Never changes which account a home holds.
fn sync_homes(homes: &[PathBuf]) -> io::Result<()> {
    let live: Vec<(PathBuf, Vec<u8>, Value)> = homes
        .iter()
        .filter_map(|home| {
            let path = home.join("auth.json");
            let bytes = fs::read(&path).ok()?;
            let auth: Value = serde_json::from_slice(&bytes).ok()?;
            identity(&auth).ok()?;
            Some((path, bytes, auth))
        })
        .collect();
    for (path, bytes, auth) in &live {
        let mut newest = auth.clone();
        for (_, _, other) in &live {
            prefer_newer(&mut newest, other.clone());
        }
        // Skip a file Codex rewrote since it was read: its copy wins next pass.
        if newest != *auth && fs::read(path).ok().as_ref() == Some(bytes) {
            profiles::write_atomic(path, &serde_json::to_vec_pretty(&newest).map_err(io::Error::other)?)?;
        }
    }
    Ok(())
}
fn sync_unlocked() -> io::Result<()> {
    sync_homes(&live_homes()?)?;
    for slot in 1..=accounts::MAX_ACCOUNTS {
        // One unreadable slot must not stop the others from being kept current.
        if saved(slot) {
            let _ = latest_auth(slot);
        }
    }
    Ok(())
}
/// Keeps Terminal, Desktop and the saved slots on the newest refresh of each
/// account. Cheap when nothing changed: it only reads file timestamps.
pub fn sync_sign_ins() -> io::Result<()> {
    static SEEN: std::sync::Mutex<Vec<(PathBuf, Option<std::time::SystemTime>)>> =
        std::sync::Mutex::new(Vec::new());
    let _guard = sign_in_lock();
    let stamps: Vec<_> = live_homes()?
        .into_iter()
        .map(|home| {
            let modified = fs::metadata(home.join("auth.json")).and_then(|m| m.modified()).ok();
            (home, modified)
        })
        .collect();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if *seen == stamps {
        return Ok(());
    }
    sync_unlocked()?;
    // Record the stamps after our own writes so they do not trigger another pass.
    *seen = stamps
        .into_iter()
        .map(|(home, _)| {
            let modified = fs::metadata(home.join("auth.json")).and_then(|m| m.modified()).ok();
            (home, modified)
        })
        .collect();
    Ok(())
}
/// True when the saved sign-in is old and no open Codex holds this account,
/// so its refresh token may already have been replaced and rejected.
pub fn likely_expired(slot: usize) -> bool {
    let Ok(auth) = stored(slot) else { return false };
    let Ok(id) = identity(&auth) else { return false };
    let live = live_homes().unwrap_or_default().iter().any(|home| {
        identity_at(home.clone()).ok().as_deref() == Some(id.as_str())
    });
    !live && is_stale(&auth, accounts::now())
}
fn is_stale(auth: &Value, now: u64) -> bool {
    now.saturating_sub(refreshed_at(auth)) > STALE_SECONDS
}
/// On restart, share only newer credentials for the SAME account. This never
/// changes which account is selected in Terminal or Desktop.
pub fn reconcile_desktop_auth() -> io::Result<()> {
    let _guard = sign_in_lock();
    sync_homes(&live_homes()?)
}
fn fetch_auth(auth: Value) -> io::Result<Usage> {
    let id = identity(&auth)?;
    let access = auth["tokens"]["access_token"]
        .as_str()
        .ok_or_else(|| io::Error::other("Codex access token unavailable"))?;
    let mut command = Command::new(executable()?);
    command
        .args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "cli_auth_credentials_store=\"ephemeral\"",
            "-c",
            "analytics.enabled=false",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000);
    let mut child = command.spawn()?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let result = (|| {
        let mut call = |method: &str, params: Value, n: u64| -> io::Result<Value> {
            writeln!(input, "{}", json!({"id":n,"method":method,"params":params}))?;
            input.flush()?;
            let deadline = std::time::Instant::now() + Duration::from_secs(25);
            loop {
                let msg = rx
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .map_err(|_| io::Error::other("Codex usage request timed out"))?;
                if msg["id"].as_u64() == Some(n) {
                    if msg.get("error").is_some() {
                        return Err(io::Error::other("Codex could not read usage. Your session may have expired; sign in and save again."));
                    }
                    if n == 1 {
                        writeln!(input, "{}", json!({"method":"initialized"}))?;
                        input.flush()?;
                    }
                    return Ok(msg["result"].clone());
                }
                if msg.get("method").is_some() && msg.get("id").is_some() {
                    writeln!(
                        input,
                        "{}",
                        json!({"id":msg["id"],"error":{"code":-32601,"message":"Read-only usage client; token refresh unavailable"}})
                    )?;
                    input.flush()?;
                }
            }
        };
        call(
            "initialize",
            json!({"clientInfo":{"name":"muisland","version":"0.4.0"},"capabilities":{"experimentalApi":true}}),
            1,
        )?;
        call(
            "account/login/start",
            json!({"type":"chatgptAuthTokens","accessToken":access,"chatgptAccountId":id}),
            2,
        )?;
        parse_limits(&call("account/rateLimits/read", json!({}), 3)?)
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refreshed_credentials_never_regress_or_cross_accounts() {
        let auth = |id: &str, time: &str, token: &str| json!({"tokens":{"account_id":id,"refresh_token":token},"last_refresh":time});
        let mut saved = auth("a", "2026-12-13T10:00:00Z", "old");
        let newest = auth("a", "2026-12-13T14:00:00.123Z", "rotated");
        prefer_newer(&mut saved, newest.clone());
        prefer_newer(&mut saved, auth("a", "2026-12-13T11:00:00Z", "older-desktop"));
        prefer_newer(&mut saved, auth("b", "2026-12-14T10:00:00Z", "different-account"));
        prefer_newer(&mut saved, json!({"tokens":{"account_id":"a"}}));
        assert_eq!(saved, newest);
    }
    #[test]
    fn targeted_switch_preserves_the_other_sign_in_and_backs_up_both() {
        let root = std::env::temp_dir().join(format!(
            "muisland-codex-targets-{}-{}",
            std::process::id(),
            accounts::now()
        ));
        let terminal = root.join("terminal");
        let desktop = root.join("desktop");
        let backup = root.join("backup");
        fs::create_dir_all(&terminal).unwrap();
        fs::create_dir_all(&desktop).unwrap();
        fs::write(terminal.join("auth.json"), b"terminal-a").unwrap();
        fs::write(desktop.join("auth.json"), b"desktop-b").unwrap();
        replace_sign_ins(&[("desktop", desktop.clone())], b"desktop-c", &backup).unwrap();
        assert_eq!(fs::read(terminal.join("auth.json")).unwrap(), b"terminal-a");
        assert_eq!(fs::read(desktop.join("auth.json")).unwrap(), b"desktop-c");
        replace_sign_ins(&[("terminal", terminal.clone())], b"terminal-d", &backup).unwrap();
        assert_eq!(fs::read(desktop.join("auth.json")).unwrap(), b"desktop-c");
        replace_sign_ins(
            &[("desktop", desktop.clone()), ("terminal", terminal.clone())],
            b"both-e",
            &backup,
        )
        .unwrap();
        for home in [&terminal, &desktop] {
            assert_eq!(fs::read(home.join("auth.json")).unwrap(), b"both-e");
        }
        let saved_backup = fs::read(backup.join("previous-targets.bin")).unwrap();
        assert!(!String::from_utf8_lossy(&saved_backup).contains("terminal-d"));
        let manifest: Vec<Value> =
            serde_json::from_slice(&profiles::dpapi(&saved_backup, false).unwrap()).unwrap();
        assert_eq!(
            serde_json::from_value::<Vec<u8>>(manifest[0]["auth"].clone()).unwrap(),
            b"desktop-c"
        );
        assert_eq!(
            serde_json::from_value::<Vec<u8>>(manifest[1]["auth"].clone()).unwrap(),
            b"terminal-d"
        );
        // A failed backup commit must restore both sign-ins and the previous backup.
        let mut permissions = fs::metadata(backup.join("previous-targets.bin"))
            .unwrap()
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(backup.join("previous-targets.bin"), permissions.clone()).unwrap();
        assert!(replace_sign_ins(
            &[("desktop", desktop.clone()), ("terminal", terminal.clone())],
            b"failed",
            &backup
        )
        .is_err());
        for home in [&terminal, &desktop] {
            assert_eq!(fs::read(home.join("auth.json")).unwrap(), b"both-e");
        }
        assert_eq!(
            fs::read(backup.join("previous-targets.bin")).unwrap(),
            saved_backup
        );
        permissions.set_readonly(false);
        fs::set_permissions(backup.join("previous-targets.bin"), permissions).unwrap();
        // Reject an unsupported second store before touching the first home.
        fs::write(
            terminal.join("config.toml"),
            "cli_auth_credentials_store = 'keyring'",
        )
        .unwrap();
        assert!(replace_sign_ins(
            &[("desktop", desktop.clone()), ("terminal", terminal.clone())],
            b"bad",
            &backup
        )
        .is_err());
        assert_eq!(fs::read(desktop.join("auth.json")).unwrap(), b"both-e");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn homes_share_the_newest_refresh_of_the_same_account_only() {
        let root = std::env::temp_dir().join(format!(
            "muisland-codex-sync-{}-{}",
            std::process::id(),
            accounts::now()
        ));
        let (terminal, desktop) = (root.join("terminal"), root.join("desktop"));
        fs::create_dir_all(&terminal).unwrap();
        fs::create_dir_all(&desktop).unwrap();
        let auth = |id: &str, time: &str, token: &str| {
            serde_json::to_vec(&json!({"tokens":{"account_id":id,"refresh_token":token},"last_refresh":time})).unwrap()
        };
        let read = |home: &PathBuf| -> Value {
            serde_json::from_slice(&fs::read(home.join("auth.json")).unwrap()).unwrap()
        };
        // Desktop rotated the shared token: Terminal must pick it up.
        fs::write(terminal.join("auth.json"), auth("a", "2026-12-01T10:00:00Z", "old")).unwrap();
        fs::write(desktop.join("auth.json"), auth("a", "2026-12-09T10:00:00Z", "rotated")).unwrap();
        let homes = [terminal.clone(), desktop.clone()];
        sync_homes(&homes).unwrap();
        assert_eq!(read(&terminal)["tokens"]["refresh_token"], "rotated");
        // And the other way round, when Terminal refreshes first.
        fs::write(terminal.join("auth.json"), auth("a", "2026-12-12T10:00:00Z", "terminal")).unwrap();
        sync_homes(&homes).unwrap();
        assert_eq!(read(&desktop)["tokens"]["refresh_token"], "terminal");
        // Different accounts are never touched.
        fs::write(desktop.join("auth.json"), auth("b", "2026-12-13T10:00:00Z", "other")).unwrap();
        sync_homes(&homes).unwrap();
        assert_eq!(read(&terminal)["tokens"]["account_id"], "a");
        assert_eq!(read(&desktop)["tokens"]["account_id"], "b");
        // A home being rewritten (unreadable) is skipped, not overwritten.
        fs::write(desktop.join("auth.json"), b"{partial").unwrap();
        sync_homes(&homes).unwrap();
        assert_eq!(fs::read(desktop.join("auth.json")).unwrap(), b"{partial");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn save_reads_the_newer_unsaved_sign_in_from_the_other_home() {
        let root = std::env::temp_dir().join(format!(
            "muisland-codex-save-{}-{}",
            std::process::id(),
            accounts::now()
        ));
        let (desktop, terminal) = (root.join("desktop"), root.join("terminal"));
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(&terminal).unwrap();
        let write = |home: &PathBuf, id: &str| {
            fs::write(home.join("auth.json"), serde_json::to_vec(&json!({"tokens":{"account_id":id}})).unwrap()).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        };
        let saved = |id: &str| id == "a";
        // Desktop still holds saved "a"; the user signed in to "b" in Terminal.
        write(&desktop, "a");
        write(&terminal, "b");
        assert_eq!(pick_save_source(desktop.clone(), terminal.clone(), saved), terminal);
        // An unsaved account in the target's own home always wins.
        write(&desktop, "c");
        assert_eq!(pick_save_source(desktop.clone(), terminal.clone(), saved), desktop);
        // An older leftover sign-in in the other home is never picked.
        write(&terminal, "b");
        write(&desktop, "a");
        assert_eq!(pick_save_source(desktop.clone(), terminal.clone(), saved), desktop);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn old_saved_sign_ins_are_flagged_as_likely_expired() {
        let auth = json!({"tokens":{"account_id":"a"},"last_refresh":"2026-11-19T13:01:43.874769Z"});
        let refreshed = crate::usage::parse_time("2026-11-19T13:01:43Z").unwrap();
        assert!(!is_stale(&auth, refreshed + 24 * 60 * 60));
        assert!(is_stale(&auth, refreshed + 9 * 24 * 60 * 60));
        assert!(is_stale(&json!({"tokens":{"account_id":"a"}}), refreshed));
    }
    #[test]
    fn codex_quotas_keep_missing_windows_unavailable() {
        let u=parse_limits(&json!({"rateLimits":{"primary":{"usedPercent":34,"resetsAt":2000000000},"secondary":null}})).unwrap();
        assert_eq!(u.session.unwrap().used, 34.);
        assert!(u.weekly.is_none());
        assert!(parse_limits(&json!({"rateLimits":{"primary":{"usedPercent":234}}})).is_err());
    }
    #[test]
    fn file_profiles_do_not_override_keyring_policy() {
        assert!(file_store_policy(""));
        assert!(file_store_policy("cli_auth_credentials_store = \"file\""));
        assert!(!file_store_policy(
            "cli_auth_credentials_store = \"keyring\""
        ));
        assert!(!file_store_policy("cli_auth_credentials_store = \"auto\""));
    }
    #[test]
    fn rejects_api_key_only_auth() {
        assert!(identity(&json!({"OPENAI_API_KEY":"example"})).is_err());
    }
}
