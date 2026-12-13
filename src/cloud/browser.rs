//! Per-account browser snapshots share the existing owner-only encrypted chunk schema.
use super::*;
use crate::browser_session as local;

fn accounts(s: &Settings) -> Vec<(usize, String)> {
    s.accounts.iter().filter(|a| !a.draft).map(|a| (s.provider, a.sync_id.clone()))
        .chain(s.other_accounts.iter().filter(|a| !a.draft).map(|a| (1 - s.provider, a.sync_id.clone())))
        .filter(|(_, id)| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).collect()
}
pub fn dirty(s: &Settings) -> bool {
    s.cloud_browser_sessions && accounts(s).into_iter().any(|(p, id)| local::read(p, &id).ok().flatten().is_some_and(|v| v["snapshot"] != v["base"]))
}
pub fn sync(session: &Session, s: &Settings, mode: Mode, mut wire: impl FnMut(&str, &str, Value) -> Result<Value>) -> Result<()> {
    if !s.cloud_browser_sessions { return Ok(()); }
    for (provider, id) in accounts(s) {
        local::capture_open(provider, &id);
        let saved = local::read(provider, &id).map_err(|_| local::ERROR)?;
        let label = if provider == 0 { "claude" } else { "codex" };
        let document = wire(label, &id, Value::Null)?;
        let remote = if document.is_null() { None } else {
            let encoded = document["fields"]["data"]["stringValue"].as_str().filter(|s| s.len() <= 120000).ok_or(INVALID)?;
            let value: Value = serde_json::from_slice(&crypto::unseal(&session.key, &crypto::unbase64(encoded)?)?).map_err(|_| INVALID)?;
            if value["version"] != 1 || value["uid"] != session.uid || value["id"] != id || value["provider"] != label
                || !value["snapshot"].as_str().is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())) { return Err(INVALID); }
            local::normalize(provider, &value["cookies"]).map_err(|_| INVALID)?;
            Some(value)
        };
        let dirty = saved.as_ref().is_some_and(|v| v["snapshot"] != v["base"]);
        if let (Some(saved), Some(remote)) = (&saved, &remote) {
            if saved["snapshot"] == remote["snapshot"] {
                local::acknowledge(provider, &id, &remote["snapshot"]).map_err(|_| LOCAL)?;
                continue;
            }
        }
        if let Some(remote) = &remote {
            if saved.is_none() || mode == Mode::KeepCloud || !dirty && saved.as_ref().is_some_and(|v| v["base"] != remote["snapshot"]) {
                local::stage(provider, &id, remote, mode == Mode::KeepCloud).map_err(|e| if e.to_string() == local::CONFLICT { local::CONFLICT } else { local::ERROR })?;
                continue;
            }
        }
        if !dirty { continue; }
        let saved = saved.unwrap();
        if remote.as_ref().is_some_and(|v| saved["base"] != v["snapshot"]) && mode != Mode::KeepDevice { return Err(local::CONFLICT); }
        let body = json!({"version":1,"uid":session.uid,"provider":label,"id":id,"snapshot":saved["snapshot"],"cookies":saved["cookies"]});
        let encoded = crypto::base64(&crypto::seal(&session.key, body.to_string().as_bytes())?);
        if encoded.len() > 120000 { return Err("Browser session is too large to sync safely."); }
        wire(label, &id, json!({"_updateTime":document["updateTime"],"fields":{"index":{"integerValue":"0"},"data":{"stringValue":encoded}}}))?;
        local::acknowledge(provider, &id, &saved["snapshot"]).map_err(|_| LOCAL)?;
    }
    Ok(())
}
