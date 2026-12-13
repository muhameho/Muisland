//! Saved provider sign-ins, sealed with the MuIsland vault key and split into
//! small Firestore documents. Only the files a saved account already keeps
//! locally are copied, and only into slots that have no saved sign-in yet.
use super::*;
use crate::{
    accounts::{self, Account, Settings},
    codex, profiles,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const SIGNINS: &str = "Saved sign-ins from your other PC were restored.";
pub const RULES: &str = "Sign-in sync needs the updated Firestore rules.";
const TOO_LARGE: &str = "Saved sign-ins are too large to sync.";
const PROTECTED: &str = "This PC uses app-bound cookie protection, so sign-ins stay local.";
/// Firestore caps a document at 1 MiB; stay well inside it.
const CHUNK: usize = 120_000;
const MAX_PARTS: usize = 63;

#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    Header,
    Chunk(usize),
}

fn lists(s: &Settings) -> (&[Account], &[Account]) {
    if s.provider == 0 {
        (&s.accounts, &s.other_accounts)
    } else {
        (&s.other_accounts, &s.accounts)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn chromium_key(state: &[u8]) -> Result<Option<Vec<u8>>> {
    let v: Value = serde_json::from_slice(state).map_err(|_| INVALID)?;
    if v["os_crypt"]["app_bound_encrypted_key"]
        .as_str()
        .is_some_and(|k| !k.is_empty())
    {
        return Err(PROTECTED);
    }
    let Some(encoded) = v["os_crypt"]["encrypted_key"].as_str().filter(|k| !k.is_empty()) else {
        return Ok(None);
    };
    let wrapped = crypto::unbase64(encoded)?;
    if wrapped.len() <= 5 || &wrapped[..5] != b"DPAPI" {
        return Err("Saved sign-ins use unsupported cookie protection.");
    }
    let key = profiles::dpapi(&wrapped[5..], false).map_err(|_| INVALID)?;
    if key.len() != 32 {
        return Err(INVALID);
    }
    Ok(Some(key))
}

fn rewrap(state: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(state).map_err(|_| INVALID)?;
    if !v["os_crypt"].is_object() {
        return Err(INVALID);
    }
    let mut wrapped = b"DPAPI".to_vec();
    wrapped.extend(profiles::dpapi(key, true).map_err(|_| LOCAL)?);
    v["os_crypt"]["encrypted_key"] = json!(crypto::base64(&wrapped));
    serde_json::to_vec(&v).map_err(|_| INVALID)
}

fn payload(s: &Settings) -> Result<Value> {
    let (claude, codex_accounts) = lists(s);
    let mut rows = Vec::new();
    for a in claude.iter().filter(|a| !a.draft && valid_id(&a.sync_id)) {
        if !profiles::saved(a.slot) {
            continue;
        }
        let files = profiles::cloud_export(a.slot).map_err(|_| LOCAL)?;
        let key = match files.get("Local State") {
            Some(state) => chromium_key(state)?,
            None => None,
        };
        let entries: Vec<Value> = files
            .iter()
            .map(|(path, bytes)| json!({"path": path, "data": crypto::base64(bytes)}))
            .collect();
        rows.push(json!({
            "id": a.sync_id,
            "provider": "claude",
            "key": key.map(|k| crypto::base64(&k)),
            "files": entries,
        }));
    }
    for a in codex_accounts
        .iter()
        .filter(|a| !a.draft && valid_id(&a.sync_id))
    {
        if !codex::saved(a.slot) {
            continue;
        }
        let auth = codex::cloud_export(a.slot).map_err(|_| LOCAL)?;
        rows.push(json!({
            "id": a.sync_id,
            "provider": "codex",
            "auth": crypto::base64(&auth),
        }));
    }
    Ok(json!({"version":1,"accounts":rows}))
}

/// A cheap fingerprint of every saved sign-in on this PC.
pub fn stamp(s: &Settings) -> String {
    let (claude, codex_accounts) = lists(s);
    let mut out = String::new();
    for a in claude.iter().filter(|a| !a.draft && valid_id(&a.sync_id)) {
        if profiles::saved(a.slot) {
            out.push_str(&a.sync_id);
            out.push_str(&profiles::cloud_stamp(a.slot).unwrap_or_default());
        }
    }
    for a in codex_accounts
        .iter()
        .filter(|a| !a.draft && valid_id(&a.sync_id))
    {
        if codex::saved(a.slot) {
            out.push_str(&a.sync_id);
            out.push_str(&codex::cloud_stamp(a.slot).unwrap_or_default());
        }
    }
    out
}

fn missing(s: &Settings) -> bool {
    let (claude, codex_accounts) = lists(s);
    claude
        .iter()
        .any(|a| !a.draft && valid_id(&a.sync_id) && !profiles::saved(a.slot))
        || codex_accounts
            .iter()
            .any(|a| !a.draft && valid_id(&a.sync_id) && !codex::saved(a.slot))
}

fn decode_files(row: &Value) -> Result<BTreeMap<String, Vec<u8>>> {
    let rows = row["files"]
        .as_array()
        .filter(|r| r.len() <= 512)
        .ok_or(INVALID)?;
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    for entry in rows {
        let path = entry["path"].as_str().ok_or(INVALID)?;
        if path.len() > 512 || files.contains_key(path) {
            return Err(INVALID);
        }
        let data = crypto::unbase64(entry["data"].as_str().ok_or(INVALID)?)?;
        total += data.len();
        if total > 8 * 1024 * 1024 {
            return Err(TOO_LARGE);
        }
        files.insert(path.into(), data);
    }
    Ok(files)
}

fn download(
    key: &[u8; 32],
    uid: &str,
    s: &mut Settings,
    wire: &mut impl FnMut(Part, Value) -> Result<Value>,
) -> Result<bool> {
    let head = wire(Part::Header, Value::Null)?;
    if head.is_null() {
        return Ok(false);
    }
    let fields = &head["fields"];
    let rev = fields["revision"]["integerValue"]
        .as_str()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|r| *r > 0 && *r < i64::MAX as u64)
        .ok_or(INVALID)?;
    if rev == s.cloud_sessions_rev {
        return Ok(false);
    }
    let parts = fields["parts"]["integerValue"]
        .as_str()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (1..=MAX_PARTS).contains(n))
        .ok_or(INVALID)?;
    let mut encoded = String::new();
    for index in 0..parts {
        let row = wire(Part::Chunk(index), Value::Null)?;
        let data = row["fields"]["data"]["stringValue"]
            .as_str()
            .ok_or(INVALID)?;
        if data.is_empty()
            || data.len() > CHUNK
            || !data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return Err(INVALID);
        }
        encoded.push_str(data);
    }
    let plain = crypto::unseal(key, &crypto::unbase64(&encoded)?)?;
    let payload: Value = serde_json::from_slice(&plain).map_err(|_| INVALID)?;
    if payload["version"] != 1
        || payload["uid"] != uid
        || payload["revision"].as_u64() != Some(rev)
    {
        return Err(INVALID);
    }
    let rows = payload["accounts"]
        .as_array()
        .filter(|r| r.len() <= 128)
        .ok_or(INVALID)?;
    let mut installed = false;
    for row in rows {
        let id = row["id"].as_str().ok_or(INVALID)?;
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        match row["provider"].as_str() {
            Some("claude") => {
                let Some(account) = lists(s)
                    .0
                    .iter()
                    .find(|a| !a.draft && a.sync_id == id)
                    .cloned()
                else {
                    continue;
                };
                if profiles::saved(account.slot) {
                    continue;
                }
                let mut files = decode_files(row)?;
                let stored = match row["key"].as_str().filter(|k| !k.is_empty()) {
                    Some(key) => Some(crypto::unbase64(key)?),
                    None => None,
                };
                if let (Some(state), Some(stored)) = (files.get("Local State").cloned(), stored) {
                    if stored.len() != 32 {
                        return Err(INVALID);
                    }
                    files.insert("Local State".into(), rewrap(&state, &stored)?);
                }
                profiles::cloud_install(account.slot, &files).map_err(|_| LOCAL)?;
                installed = true;
            }
            Some("codex") => {
                let Some(account) = lists(s)
                    .1
                    .iter()
                    .find(|a| !a.draft && a.sync_id == id)
                    .cloned()
                else {
                    continue;
                };
                if codex::saved(account.slot) {
                    continue;
                }
                let auth = crypto::unbase64(row["auth"].as_str().ok_or(INVALID)?)?;
                codex::cloud_install(account.slot, &auth).map_err(|_| LOCAL)?;
                installed = true;
            }
            _ => return Err(INVALID),
        }
    }
    s.cloud_sessions_rev = rev;
    Ok(installed)
}

fn upload(
    key: &[u8; 32],
    uid: &str,
    s: &mut Settings,
    wire: &mut impl FnMut(Part, Value) -> Result<Value>,
) -> Result<()> {
    let payload = payload(s)?;
    if payload["accounts"].as_array().is_none_or(Vec::is_empty) {
        return Ok(());
    }
    let head = wire(Part::Header, Value::Null)?;
    let next = match head["fields"]["revision"]["integerValue"].as_str() {
        Some(n) => n.parse::<u64>().map_err(|_| INVALID)? + 1,
        None => 1,
    };
    let body = json!({
        "version": 1,
        "revision": next,
        "uid": uid,
        "accounts": payload["accounts"],
    });
    let sealed = crypto::seal(key, body.to_string().as_bytes())?;
    let encoded = crypto::base64(&sealed);
    if encoded.len() > CHUNK * MAX_PARTS {
        return Err(TOO_LARGE);
    }
    let count = encoded.len().div_ceil(CHUNK);
    for (index, chunk) in encoded.as_bytes().chunks(CHUNK).enumerate() {
        let data = std::str::from_utf8(chunk).map_err(|_| INVALID)?;
        wire(
            Part::Chunk(index),
            json!({"fields":{"index":{"integerValue":index.to_string()},"data":{"stringValue":data}}}),
        )?;
    }
    // The header goes last: a reader either sees the old revision or the new one.
    wire(
        Part::Header,
        json!({"fields":{"revision":{"integerValue":next.to_string()},"parts":{"integerValue":count.to_string()}}}),
    )?;
    s.cloud_sessions_rev = next;
    Ok(())
}

/// Downloads missing sign-ins (when `full`) and uploads changed ones.
pub fn sync(
    key: &[u8; 32],
    uid: &str,
    s: &mut Settings,
    full: bool,
    wire: &mut impl FnMut(Part, Value) -> Result<Value>,
) -> Result<bool> {
    if !s.cloud_sessions {
        return Ok(false);
    }
    let installed = if full && missing(s) {
        download(key, uid, s, wire)?
    } else {
        false
    };
    let stamp = stamp(s);
    let due = full || accounts::now().saturating_sub(s.cloud_sessions_at) >= 600;
    if !stamp.is_empty() && stamp != s.cloud_sessions_stamp && due {
        upload(key, uid, s, wire)?;
        s.cloud_sessions_stamp = stamp;
        s.cloud_sessions_at = accounts::now();
    }
    Ok(installed)
}
