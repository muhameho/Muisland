//! Switches the terminal Claude Code (the `claude` CLI) together with Desktop.
//!
//! The CLI signs in through two files:
//! * `<config>/.credentials.json` → `claudeAiOauth` (access and refresh token),
//! * `.claude.json` → `oauthAccount` (account and organization ids, email).
//!
//! Muisland keeps a DPAPI-encrypted copy of both per saved account, matched by
//! the account UUID that Desktop also uses, and writes only those two keys
//! back; every other setting in those files (MCP sign-ins, projects…) is kept.
//! Claude Code rotates refresh tokens, so the leaving account's sign-in is
//! captured again right before every switch: the copy restored later is
//! always the newest one.
use crate::profiles;
use serde_json::{Map, Value};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

const TOKEN_KEY: &str = "claudeAiOauth";
const ACCOUNT_KEY: &str = "oauthAccount";
const SNAPSHOT: &str = "cli.bin";

pub struct Paths {
    pub credentials: PathBuf,
    pub config: PathBuf,
}
/// Where the CLI keeps its sign-in, honouring `CLAUDE_CONFIG_DIR`.
pub fn paths() -> io::Result<Paths> {
    if let Some(dir) = env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        let dir = PathBuf::from(dir);
        return Ok(Paths {
            credentials: dir.join(".credentials.json"),
            config: dir.join(".claude.json"),
        });
    }
    let home = PathBuf::from(
        env::var_os("USERPROFILE").ok_or_else(|| io::Error::other("USERPROFILE missing"))?,
    );
    Ok(Paths {
        credentials: home.join(".claude").join(".credentials.json"),
        config: home.join(".claude.json"),
    })
}
fn read_object(path: &Path) -> io::Result<Option<Map<String, Value>>> {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => Ok(Some(map)),
            _ => Err(io::Error::other(format!(
                "{} is not valid JSON",
                path.display()
            ))),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
/// The CLI's current sign-in: its account UUID and the two keys to keep.
pub fn current(p: &Paths) -> io::Result<Option<(String, Value)>> {
    let Some(credentials) = read_object(&p.credentials)? else {
        return Ok(None);
    };
    let Some(token) = credentials.get(TOKEN_KEY).filter(|t| t.is_object()) else {
        return Ok(None);
    };
    let Some(config) = read_object(&p.config)? else {
        return Ok(None);
    };
    let Some(account) = config.get(ACCOUNT_KEY).filter(|a| a.is_object()) else {
        return Ok(None);
    };
    let Some(uuid) = account["accountUuid"].as_str().filter(|u| !u.is_empty()) else {
        return Ok(None);
    };
    Ok(Some((
        uuid.to_string(),
        serde_json::json!({ TOKEN_KEY: token, ACCOUNT_KEY: account }),
    )))
}
fn snapshot_path(store: &Path) -> PathBuf {
    store.join(SNAPSHOT)
}
pub fn saved_in(store: &Path) -> bool {
    snapshot_path(store).is_file()
}
/// Stores the CLI's current sign-in in `store` (an account's Muisland folder).
pub fn save_to(store: &Path, snapshot: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(snapshot).map_err(io::Error::other)?;
    profiles::write_atomic(&snapshot_path(store), &profiles::dpapi(&bytes, true)?)
}
/// Writes the sign-in stored in `store` into the CLI's files. Returns false
/// when this account has no saved terminal sign-in yet.
pub fn apply_from(p: &Paths, store: &Path) -> io::Result<bool> {
    let Ok(encrypted) = fs::read(snapshot_path(store)) else {
        return Ok(false);
    };
    let snapshot: Value =
        serde_json::from_slice(&profiles::dpapi(&encrypted, false)?).map_err(io::Error::other)?;
    let (Some(token), Some(account)) = (
        snapshot.get(TOKEN_KEY).filter(|v| v.is_object()),
        snapshot.get(ACCOUNT_KEY).filter(|v| v.is_object()),
    ) else {
        return Err(io::Error::other("Saved terminal sign-in is damaged"));
    };
    // Read both files before writing either, so a parse error changes nothing.
    let mut credentials = read_object(&p.credentials)?.unwrap_or_default();
    let mut config = read_object(&p.config)?.unwrap_or_default();
    credentials.insert(TOKEN_KEY.into(), token.clone());
    config.insert(ACCOUNT_KEY.into(), account.clone());
    let pretty = |m: Map<String, Value>| serde_json::to_vec_pretty(&Value::Object(m));
    profiles::write_atomic(
        &p.credentials,
        &pretty(credentials).map_err(io::Error::other)?,
    )?;
    profiles::write_atomic(&p.config, &pretty(config).map_err(io::Error::other)?)?;
    Ok(true)
}

/// What a switch did for the terminal.
#[derive(Debug, PartialEq)]
pub enum Terminal {
    /// The new account's saved sign-in is now active in the terminal.
    Switched,
    /// This account has no terminal sign-in saved yet.
    NotSaved,
}
/// Captures the CLI's current sign-in into whichever saved account it
/// belongs to (by account UUID).
pub fn capture() -> io::Result<()> {
    let p = paths()?;
    if let Some((uuid, snapshot)) = current(&p)? {
        if let Some(slot) = profiles::slot_holding(&uuid, 0) {
            save_to(&profiles::account_dir(slot)?, &snapshot)?;
        }
    }
    Ok(())
}
/// Called during a Claude switch (Claude closed): keep the leaving account's
/// newest terminal sign-in, then activate the arriving account's one.
pub fn switch_to(slot: usize) -> io::Result<Terminal> {
    let p = paths()?;
    let _ = capture();
    Ok(if apply_from(&p, &profiles::account_dir(slot)?)? {
        Terminal::Switched
    } else {
        Terminal::NotSaved
    })
}
pub fn current_identity() -> io::Result<Option<String>> {
    Ok(current(&paths()?)?.map(|(id, _)| id))
}
pub fn is_current(slot: usize) -> bool {
    profiles::account_identity(slot)
        .ok()
        .zip(current_identity().ok().flatten())
        .is_some_and(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "muisland-cli-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn files(dir: &Path) -> Paths {
        Paths {
            credentials: dir.join(".claude").join(".credentials.json"),
            config: dir.join(".claude.json"),
        }
    }
    fn signed_in(p: &Paths, uuid: &str, token: &str) {
        fs::create_dir_all(p.credentials.parent().unwrap()).unwrap();
        let mut creds = read_object(&p.credentials).unwrap().unwrap_or_default();
        creds.insert(
            TOKEN_KEY.into(),
            serde_json::json!({"accessToken": token, "refreshToken": format!("r-{token}")}),
        );
        fs::write(
            &p.credentials,
            serde_json::to_vec(&Value::Object(creds)).unwrap(),
        )
        .unwrap();
        let mut config = read_object(&p.config).unwrap().unwrap_or_default();
        config.insert(
            ACCOUNT_KEY.into(),
            serde_json::json!({"accountUuid": uuid, "emailAddress": format!("{uuid}@x")}),
        );
        fs::write(
            &p.config,
            serde_json::to_vec(&Value::Object(config)).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn switching_restores_each_account_and_keeps_other_settings() {
        let home = temp("home");
        let p = files(&home);
        // Other settings that must survive every switch.
        fs::create_dir_all(p.credentials.parent().unwrap()).unwrap();
        fs::write(&p.credentials, br#"{"mcpOAuth":{"server":"keep"}}"#).unwrap();
        fs::write(
            &p.config,
            br#"{"projects":{"D:/x":{"allowedTools":[]}},"theme":"dark"}"#,
        )
        .unwrap();
        let (a, b) = (temp("slot-a"), temp("slot-b"));

        signed_in(&p, "uuid-a", "token-a");
        let (uuid, snap) = current(&p).unwrap().unwrap();
        assert_eq!(uuid, "uuid-a");
        save_to(&a, &snap).unwrap();
        signed_in(&p, "uuid-b", "token-b");
        save_to(&b, &current(&p).unwrap().unwrap().1).unwrap();

        assert!(apply_from(&p, &a).unwrap());
        let (uuid, snap) = current(&p).unwrap().unwrap();
        assert_eq!(uuid, "uuid-a");
        assert_eq!(snap[TOKEN_KEY]["accessToken"], "token-a");
        let creds = read_object(&p.credentials).unwrap().unwrap();
        let config = read_object(&p.config).unwrap().unwrap();
        assert_eq!(creds["mcpOAuth"]["server"], "keep");
        assert_eq!(config["theme"], "dark");
        assert!(config["projects"]["D:/x"].is_object());
        // Stored copies are encrypted.
        assert!(!String::from_utf8_lossy(&fs::read(a.join(SNAPSHOT)).unwrap()).contains("token-a"));
        // An account without a saved terminal sign-in leaves the files alone.
        let empty = temp("slot-empty");
        assert!(!apply_from(&p, &empty).unwrap());
        assert_eq!(current(&p).unwrap().unwrap().0, "uuid-a");
        for d in [home, a, b, empty] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_signed_out_or_missing_cli_has_no_current_sign_in() {
        let home = temp("none");
        let p = files(&home);
        assert!(current(&p).unwrap().is_none());
        fs::create_dir_all(p.credentials.parent().unwrap()).unwrap();
        fs::write(&p.credentials, br#"{"mcpOAuth":{}}"#).unwrap();
        fs::write(&p.config, br#"{"oauthAccount":{"accountUuid":"u"}}"#).unwrap();
        assert!(
            current(&p).unwrap().is_none(),
            "no token means not signed in"
        );
        let _ = fs::remove_dir_all(home);
    }
}
