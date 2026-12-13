use super::*;
use accounts::{Account, MAX_ACCOUNTS};

pub fn prepare(s: &mut Settings) -> Result<()> {
    for a in s.accounts.iter_mut().chain(&mut s.other_accounts) {
        if a.sync_id.is_empty() {
            a.sync_id = crypto::id()?;
        }
    }
    Ok(())
}
pub fn snapshot(s: &Settings) -> Value {
    let rows = |list: &[Account]| {
        list.iter()
            .filter(|a| !a.draft)
            .map(|a| json!({"name":a.name,"id":a.sync_id}))
            .collect::<Vec<_>>()
    };
    let (claude, codex) = if s.provider == 0 {
        (&s.accounts, &s.other_accounts)
    } else {
        (&s.other_accounts, &s.accounts)
    };
    json!({"version":1,"claude":rows(claude),"codex":rows(codex),"theme":s.theme,"language":s.language,
        "circle":s.circle,"numbers":s.circle_numbers,"metric":s.circle_metric,"reduced_motion":s.reduced_motion})
}
pub enum Change {
    Same,
    Pull,
    Push,
}
pub fn decision(base: &Value, local: &Value, remote: &Value, mode: Mode) -> Result<Change> {
    if local == remote {
        return Ok(Change::Same);
    }
    if mode == Mode::KeepCloud && !remote.is_null() {
        return Ok(Change::Pull);
    }
    if mode == Mode::KeepDevice || base == remote {
        return Ok(Change::Push);
    }
    if !remote.is_null() && (base.is_null() || local == base) {
        return Ok(Change::Pull);
    }
    Err(CONFLICT)
}

fn restore_list(old: &[Account], rows: &Value, codex: bool) -> Result<Vec<Account>> {
    let rows = rows
        .as_array()
        .filter(|v| v.len() <= MAX_ACCOUNTS)
        .ok_or(INVALID)?;
    let mut list: Vec<Account> = Vec::new();
    let saved = |slot: usize| {
        if codex {
            crate::codex::saved(slot)
        } else {
            profiles::saved(slot)
        }
    };
    // Never attach a different remote identity to an occupied local slot.
    for row in rows {
        let id = field(row, "id")?;
        if id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || list.iter().any(|a| a.sync_id == id)
        {
            return Err(INVALID);
        }
        let name = accounts::valid_name(field(row, "name")?).map_err(|_| INVALID)?;
        let mut account = if let Some(a) = old.iter().find(|a| a.sync_id == id) {
            a.clone()
        } else {
            let slot = (1..=MAX_ACCOUNTS)
                .find(|n| {
                    !old.iter()
                        .any(|a| a.slot == *n && rows.iter().any(|r| r["id"] == a.sync_id))
                        && !list.iter().any(|a| a.slot == *n)
                        && !saved(*n)
                })
                .ok_or(CONFLICT)?;
            Account {
                slot,
                draft: false,
                name: String::new(),
                usage: None,
                sync_id: id.into(),
            }
        };
        account.name = name;
        list.push(account);
    }
    if old
        .iter()
        .any(|a| !list.iter().any(|b| b.sync_id == a.sync_id) && saved(a.slot))
    {
        return Err(LINKED);
    }
    Ok(list)
}
pub fn apply(s: &mut Settings, v: &Value) -> Result<()> {
    if v["version"] != 1 {
        return Err(INVALID);
    }
    let mut copy = s.clone();
    copy.select_provider(0);
    copy.accounts = restore_list(&copy.accounts, &v["claude"], false)?;
    copy.other_accounts = restore_list(&copy.other_accounts, &v["codex"], true)?;
    copy.select_provider(s.provider);
    copy.theme = v["theme"]
        .as_u64()
        .filter(|t| *t < (crate::theme::COUNT as u64))
        .ok_or(INVALID)? as usize;
    copy.language = v["language"].as_u64().filter(|l| *l < 2).ok_or(INVALID)? as usize;
    copy.language_unset = false;
    copy.circle_metric = v["metric"].as_u64().filter(|m| *m <= 2).ok_or(INVALID)? as usize;
    copy.circle = v["circle"].as_bool().ok_or(INVALID)?;
    copy.circle_numbers = v["numbers"].as_bool().ok_or(INVALID)?;
    copy.reduced_motion = v["reduced_motion"].as_bool().ok_or(INVALID)?;
    *s = copy;
    Ok(())
}
