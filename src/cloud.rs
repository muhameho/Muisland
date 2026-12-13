//! MuIsland user profiles. Only the explicit catalog in catalog.rs crosses
//! the cloud boundary. Provider sessions and quotas stay in the local store.
mod catalog;
mod browser;
mod crypto;
mod http;
mod sessions;
#[cfg(test)]
mod tests;
use crate::{
    accounts::{self, Settings},
    profiles,
};
use crypto::{decrypt, derive, encrypt, hex};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};
type Result<T> = std::result::Result<T, &'static str>;
const LOCAL: &str = "Could not open the local profile.";
const LOGIN: &str = "Check your email, password and email confirmation.";
const OFFLINE: &str = "Sync unavailable. Your local changes are safe.";
const INVALID: &str = "Could not verify the encrypted profile.";
const EXPIRED: &str = "Session expired. Sign out and sign in again.";
const RACE: &str = "Profile changed on another device. Sync again.";
pub const CONFLICT: &str = "Both devices changed. Choose which list and appearance to keep.";
pub use crate::browser_session::CONFLICT as BROWSER_CONFLICT;
pub const LINKED: &str = "Remove missing linked accounts locally first, or keep this device.";
pub const BUSY: &str = "Working…";
pub const SYNCED: &str = "Up to date";
pub const VERIFY: &str = "Confirm your email, then sign in.";
fn root() -> Result<PathBuf> {
    Ok(profiles::guest_base()
        .map_err(|_| LOCAL)?
        .with_file_name("MuIslandUsers"))
}

#[derive(Clone)]
pub struct Session {
    pub email: String,
    pub path: PathBuf,

    uid: String,
    key: [u8; 32],
    access: String,
    refresh: String,
    expires: u64,
}

impl Session {
    fn renew(&mut self) -> Result<()> {
        if self.expires <= accounts::now() + 90 {
            let v = http::refresh(&self.refresh)?;
            if v["user_id"] != self.uid {
                return Err(EXPIRED);
            }
            self.access = field(&v, "id_token")?.into();
            self.refresh = field(&v, "refresh_token")?.into();
            self.expires = accounts::now()
                + field(&v, "expires_in")?
                    .parse::<u64>()
                    .map_err(|_| INVALID)?
                    .min(86400);
        }
        Ok(())
    }
    fn path(uid: &str) -> Result<PathBuf> {
        if uid.len() < 16
            || uid.len() > 128
            || !uid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(INVALID);
        }
        // Firebase UIDs are case-sensitive, Windows paths generally aren't.
        Ok(root()?.join(http::PROJECT).join(hex(uid.as_bytes())))
    }
    pub fn remember(&self) -> Result<()> {
        let data = json!({"project":http::PROJECT,"email":self.email,"uid":self.uid,"refresh":self.refresh,"key":self.key});
        let protected = profiles::dpapi(data.to_string().as_bytes(), true).map_err(|_| LOCAL)?;
        profiles::write_atomic(&root()?.join("active.bin"), &protected).map_err(|_| LOCAL)
    }
    pub fn restore() -> Result<Self> {
        let data = fs::read(root()?.join("active.bin")).map_err(|_| LOCAL)?;
        let value: Value =
            serde_json::from_slice(&profiles::dpapi(&data, false).map_err(|_| LOCAL)?)
                .map_err(|_| LOCAL)?;
        if value["project"] != http::PROJECT {
            return Err(INVALID);
        }
        let uid = field(&value, "uid")?;
        Ok(Self {
            uid: uid.into(),
            path: Self::path(uid)?,
            email: field(&value, "email")?.into(),
            access: String::new(),
            refresh: field(&value, "refresh")?.into(),
            expires: 0,
            key: serde_json::from_value(value["key"].clone()).map_err(|_| INVALID)?,
        })
    }
    pub fn forget() -> Result<()> {
        match fs::remove_file(root()?.join("active.bin")) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(LOCAL),
        }
    }
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)
}
pub fn validate(email: &str, password: &[u16]) -> Result<()> {
    if email.len() > 254
        || !email.is_ascii()
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
        || !email.split_once('@').is_some_and(|(a, b)| {
            !a.is_empty()
                && !b.contains('@')
                && b.contains('.')
                && !b.starts_with('.')
                && !b.ends_with('.')
        })
    {
        return Err("Enter a valid email address.");
    }
    if !String::from_utf16(password).is_ok_and(|s| s.chars().count() >= 8 && s.len() <= 512) {
        return Err("Use at least 8 characters.");
    }
    Ok(())
}
pub struct Opened {
    pub session: Session,
    pub settings: Settings,
    pub message: &'static str,
}
pub struct Seed {
    catalog: Value,
    settings: Settings,
    root: PathBuf,
}
pub fn login(email: String, mut password: Vec<u16>, create: bool, seed: Seed) -> Result<Opened> {
    validate(&email, &password)?;
    let mut bytes = String::from_utf16(&password)
        .map_err(|_| LOGIN)?
        .into_bytes();
    password.fill(0);
    let result = authenticate(email, &bytes, create, seed);
    bytes.fill(0);
    result
}
fn authenticate(email: String, password: &[u8], create: bool, seed: Seed) -> Result<Opened> {
    let auth = derive(
        password,
        &format!("MuIsland auth v1/{}/{email}", http::PROJECT),
        600_000,
    )?;
    let method = if create {
        "signUp"
    } else {
        "signInWithPassword"
    };
    let v = http::auth(
        method,
        json!({"email":email,"password":hex(&auth),"returnSecureToken":true}),
    )?;
    let uid = field(&v, "localId")?;
    let token = field(&v, "idToken")?;
    let user = http::auth("lookup", json!({"idToken":token}))?;
    if user["users"][0]["localId"] != uid {
        return Err(INVALID);
    }
    if user["users"][0]["emailVerified"] != true {
        http::auth(
            "sendOobCode",
            json!({"requestType":"VERIFY_EMAIL","idToken":token}),
        )?;
        return Err(VERIFY);
    }
    let mut session = Session {
        email,
        path: Session::path(uid)?,
        uid: uid.into(),
        key: derive(
            password,
            &format!("MuIsland vault v1/{}/{uid}", http::PROJECT),
            600_000,
        )?,
        access: token.into(),
        refresh: field(&v, "refreshToken")?.into(),
        expires: accounts::now()
            + field(&v, "expiresIn")?
                .parse::<u64>()
                .map_err(|_| INVALID)?
                .min(86400),
    };
    profiles::select_workspace(Some(session.path.clone()));
    let fresh = !session
        .path
        .join("muisland-settings.bin")
        .try_exists()
        .map_err(|_| LOCAL)?;
    let mut settings = Settings::load().map_err(|_| LOCAL)?;
    if fresh {
        settings.accounts.clear();
        catalog::apply(&mut settings, &seed.catalog)?;
    }
    let message = {
        let outcome = match sync_seeded(&mut session, &mut settings, Mode::Auto, true, Some(&seed)) {
            Ok(outcome) => outcome,
            Err(e) if !fresh && matches!(e, CONFLICT | OFFLINE | RACE | LINKED) => Synced {
                notice: e,
                ..Synced::default()
            },
            Err(e) => return Err(e),
        };
        if outcome.installed && outcome.notice.is_empty() {
            sessions::SIGNINS
        } else if !outcome.notice.is_empty() {
            outcome.notice
        } else {
            SYNCED
        }
    };
    settings.save().map_err(|_| LOCAL)?;
    Ok(Opened {
        session,
        settings,
        message,
    })
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Auto,
    KeepDevice,
    KeepCloud,
}
pub fn seed(s: &Settings) -> Result<Seed> {
    let mut copy = s.clone();
    catalog::prepare(&mut copy)?;
    Ok(Seed { catalog: catalog::snapshot(&copy), settings: copy, root: profiles::base().map_err(|_| LOCAL)? })
}

/// Copy the explicitly selected local accounts into this user's profile. IDs,
/// rather than names, connect cards; a cloud card with a different ID is kept.
fn install_seed(seed: &Seed, settings: &mut Settings) -> Result<bool> {
    let destination = profiles::base().map_err(|_| LOCAL)?;
    if destination == seed.root { return Ok(false); }
    let mut source = seed.settings.clone();
    source.select_provider(0);
    let original_provider = settings.provider;
    let mut merged = settings.clone();
    merged.select_provider(0);
    let result = (|| {
        let mut changed = false;
        for (is_codex, rows) in [(false, &source.accounts), (true, &source.other_accounts)] {
            for account in rows.iter().filter(|a| !a.draft) {
                profiles::select_workspace(Some(seed.root.clone()));
                let saved = if is_codex { crate::codex::saved(account.slot) } else { profiles::saved(account.slot) };
                profiles::select_workspace(Some(destination.clone()));
                if !saved { continue; }
                let target_rows = if is_codex { &mut merged.other_accounts } else { &mut merged.accounts };
                let existing = target_rows.iter().find(|a| a.sync_id == account.sync_id);
                let slot = if let Some(existing) = existing {
                    existing.slot
                } else {
                    if target_rows.len() >= accounts::MAX_ACCOUNTS { return Err(CONFLICT); }
                    (1..=accounts::MAX_ACCOUNTS).find(|n| !target_rows.iter().any(|a| a.slot == *n)
                        && !(if is_codex { crate::codex::saved(*n) } else { profiles::saved(*n) })).ok_or(CONFLICT)?
                };
                if !(if is_codex { crate::codex::saved(slot) } else { profiles::saved(slot) }) {
                    profiles::select_workspace(Some(seed.root.clone()));
                    if is_codex {
                        let auth = crate::codex::cloud_export(account.slot);
                        profiles::select_workspace(Some(destination.clone()));
                        crate::codex::cloud_install(slot, &auth.map_err(|_| LOCAL)?).map_err(|_| LOCAL)?;
                    } else {
                        let files = profiles::cloud_export(account.slot);
                        profiles::select_workspace(Some(destination.clone()));
                        profiles::cloud_install(slot, &files.map_err(|_| LOCAL)?).map_err(|_| LOCAL)?;
                    }
                    changed = true;
                }
                if existing.is_none() {
                    let mut imported = account.clone();
                    imported.slot = slot;
                    target_rows.push(imported);
                }
            }
        }
        Ok(changed)
    })();
    profiles::select_workspace(Some(destination));
    merged.select_provider(original_provider);
    // Preserve any cards already installed even if a later local copy fails.
    *settings = merged;
    result
}
pub use catalog::{prepare, snapshot};
pub fn new_browser_snapshot() -> Result<String> { crypto::id() }
pub fn browsers_changed(s: &Settings) -> bool { browser::dirty(s) }

fn read_record(session: &Session, row: &Value) -> Result<(u64, Value)> {
    if row.is_null() {
        return Ok((0, Value::Null));
    }
    let fields = &row["fields"];
    let rev = field(&fields["revision"], "integerValue")?
        .parse::<u64>()
        .map_err(|_| INVALID)?;
    if rev == 0 || rev >= i64::MAX as u64 {
        return Err(INVALID);
    }
    let data = decrypt(&session.key, field(&fields["payload"], "stringValue")?)?;
    if data["revision"] != rev || data["uid"] != session.uid || !data["catalog"].is_object() {
        return Err(INVALID);
    }
    Ok((rev, data["catalog"].clone()))
}
fn record(session: &Session, rev: u64, local: &Value) -> Result<Value> {
    let payload = encrypt(
        &session.key,
        &json!({"revision":rev,"uid":session.uid,"catalog":local}),
    )?;
    Ok(
        json!({"fields":{"revision":{"integerValue":rev.to_string()},"payload":{"stringValue":payload}}}),
    )
}
fn sync(session: &mut Session, s: &mut Settings, mode: Mode, full: bool) -> Result<Synced> {
    sync_seeded(session, s, mode, full, None)
}
fn sync_seeded(session: &mut Session, s: &mut Settings, mode: Mode, full: bool, seed: Option<&Seed>) -> Result<Synced> {
    session.renew()?;
    exchange(session, s, mode, |body| {
        http::profile(&session.uid, &session.access, body)
    })?;
    if let Some(seed) = seed {
        if install_seed(seed, s)? {
            exchange(session, s, Mode::Auto, |body| {
                http::profile(&session.uid, &session.access, body)
            })?;
        }
        crate::browser_session::copy_seed(&seed.root, &seed.settings, s).map_err(|_| LOCAL)?;
    }
    let key = session.key;
    let uid = session.uid.clone();
    let token = session.access.clone();
    let mut wire = |part, body| match part {
        sessions::Part::Header => http::session(&uid, &token, body),
        sessions::Part::Chunk(index) => http::session_part(&uid, index, &token, body),
    };
    let mut outcome = Synced::default();
    match sessions::sync(&key, &uid, s, full, &mut wire) {
        Ok(installed) => outcome.installed = installed,
        // The cloud list is already safe; a failed sign-in copy must not block it.
        Err(EXPIRED) => outcome.notice = sessions::RULES,
        Err(e) => outcome.notice = e,
    }
    if let Err(error) = browser::sync(session, s, mode, |provider, id, body| http::browser_session(&uid, provider, id, &token, body)) {
        outcome.notice = error;
    }
    Ok(outcome)
}
fn exchange(
    session: &Session,
    s: &mut Settings,
    mode: Mode,
    mut profile: impl FnMut(Value) -> Result<Value>,
) -> Result<()> {
    prepare(s)?;
    let row = profile(Value::Null)?;
    let (rev, remote) = read_record(session, &row)?;
    let local = snapshot(s);
    match catalog::decision(&s.cloud_base, &local, &remote, mode)? {
        catalog::Change::Pull => {
            catalog::apply(s, &remote)?;
            s.cloud_base = remote;
        }
        catalog::Change::Same => s.cloud_base = local,
        catalog::Change::Push => {
            // Firestore requires exactly the prior revision + 1, so a
            // concurrent writer cannot be silently overwritten.
            let result = profile(record(session, rev + 1, &local)?)?;
            if read_record(session, &result)? != (rev + 1, local.clone()) {
                return Err(RACE);
            }
            s.cloud_base = local;
        }
    }
    Ok(())
}
pub use catalog::apply;
pub use sessions::SIGNINS;
#[derive(Default)]
pub struct Synced {
    pub installed: bool,
    pub notice: &'static str,
}
pub struct Updated {
    pub session: Session,
    pub sent: Value,
    pub result: Result<Settings>,
    pub installed: bool,
    pub notice: &'static str,
}
pub fn update(mut session: Session, mut settings: Settings, mode: Mode, full: bool) -> Updated {
    let sent = snapshot(&settings);
    let (result, installed, notice) =
        match sync(&mut session, &mut settings, mode, full) {
            Ok(outcome) => (Ok(settings), outcome.installed, outcome.notice),
            Err(e) => (Err(e), false, ""),
        };
    Updated {
        session,
        sent,
        result,
        installed,
        notice,
    }
}
