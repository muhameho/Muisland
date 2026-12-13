use super::*;
use crate::codex;
use catalog::Change;
#[test]
fn two_devices_can_sync_and_reconcile_offline_edits_without_real_accounts() {
    profiles::select_workspace(Some(std::env::temp_dir().join(crypto::id().unwrap())));
    let mut row = Value::Null;
    let mut server = |body: Value| {
        if !body.is_null() {
            row = body;
        }
        Ok(row.clone())
    };
    let session = example();
    let mut first = Settings::default();
    first.accounts[0].name = "أحمد".into();
    first.theme = 4;
    let mut second = Settings::default();
    second.accounts.clear();
    exchange(&session, &mut first, Mode::Auto, &mut server).unwrap();
    exchange(&session, &mut second, Mode::Auto, &mut server).unwrap();
    assert_eq!(second.accounts[0].name, "أحمد");
    assert_eq!(second.theme, 4);
    second.accounts[0].name = "Work".into();
    exchange(&session, &mut second, Mode::Auto, &mut server).unwrap();
    first.accounts[0].name = "Home".into();
    assert_eq!(
        exchange(&session, &mut first, Mode::Auto, &mut server),
        Err(CONFLICT)
    );
    assert_eq!(first.accounts[0].name, "Home");
    exchange(&session, &mut first, Mode::KeepCloud, &mut server).unwrap();
    assert_eq!(first.accounts[0].name, "Work");
    profiles::select_workspace(None);
}
fn example() -> Session {
    Session {
        uid: "example-user-0001".into(),
        key: [41; 32],
        path: PathBuf::new(),
        access: "access-secret".into(),
        refresh: "refresh-secret".into(),
        email: "test@example.com".into(),
        expires: 0,
    }
}

#[test]
fn browser_sessions_use_shared_encrypted_wire_and_stage_without_overwriting_local_login() {
    let fixture: Value = serde_json::from_str(include_str!("../../tests/fixtures/browser-session-v1.json")).unwrap();
    let root = std::env::temp_dir().join(format!("muisland-browser-wire-{}", crypto::id().unwrap()));
    profiles::select_workspace(Some(root.clone()));
    let mut settings = Settings::default();
    settings.select_provider(1);
    settings.accounts = vec![accounts::Account { slot:1, name:"Browser fixture".into(), draft:false, sync_id:"a".repeat(32), usage:None }];
    settings.other_accounts.clear();
    let mut document = json!({"updateTime":"2026-12-13T00:00:00Z","fields":{"index":{"integerValue":"0"},"data":{"stringValue":fixture["encoded"]}}});
    let mut wire = |_: &str, _: &str, body: Value| {
        if !body.is_null() { document = body; }
        Ok(document.clone())
    };
    browser::sync(&example(), &settings, Mode::Auto, &mut wire).unwrap();
    let cached = crate::browser_session::read(1, &"a".repeat(32)).unwrap().unwrap();
    assert_eq!(cached["pending"], true);
    assert_eq!(cached["cookies"], fixture["body"]["cookies"]);
    let encrypted = fs::read(root.join("browser/codex").join(format!("{}.bin", "a".repeat(32)))).unwrap();
    assert!(!String::from_utf8_lossy(&encrypted).contains("invented-browser-wire-fixture"));
    let mut changed = cached.clone();
    changed["pending"] = json!(false);
    profiles::write_atomic(&root.join("browser/codex").join(format!("{}.bin", "a".repeat(32))), &profiles::dpapi(changed.to_string().as_bytes(), true).unwrap()).unwrap();
    let mut cookies = changed["cookies"].clone();
    cookies[0]["value"] = json!("invented-new-browser-token");
    crate::browser_session::capture(1, &"a".repeat(32), &cookies).unwrap();
    browser::sync(&example(), &settings, Mode::Auto, &mut wire).unwrap();
    assert!(!document.to_string().contains("invented-new-browser-token"));
    let plain = crypto::unseal(&example().key, &crypto::unbase64(document["fields"]["data"]["stringValue"].as_str().unwrap()).unwrap()).unwrap();
    let decoded: Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(decoded["cookies"][0]["value"], "invented-new-browser-token");
    profiles::select_workspace(None);
    assert!(root.file_name().unwrap().to_string_lossy().starts_with("muisland-browser-wire-"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cloud_record_authenticates_the_owner_revision_and_contents() {
    let session = example();
    let data = json!({"label":"private","v":1});
    let mut row = record(&session, 17, &data).unwrap();
    let encoded = row.to_string();
    for excluded in [
        "private",
        "access-secret",
        "refresh-secret",
        "test@example.com",
        "example-user-0001",
    ] {
        assert!(!encoded.contains(excluded));
    }
    assert_ne!(row, record(&session, 17, &data).unwrap());
    assert_eq!(read_record(&session, &row), Ok((17, data)));
    let mut other = example();
    other.uid.push('2');
    assert!(read_record(&other, &row).is_err());
    other = example();
    other.key[0] ^= 1;
    assert!(read_record(&other, &row).is_err());
    row["fields"]["revision"]["integerValue"] = json!("18");
    assert!(read_record(&session, &row).is_err());
    row["fields"]["revision"]["integerValue"] = json!("17");
    let bytes = row["fields"]["payload"]["stringValue"].as_str().unwrap();
    let first = if bytes.starts_with('0') { "1" } else { "0" };
    row["fields"]["payload"]["stringValue"] = json!(format!("{first}{}", &bytes[1..]));
    assert!(read_record(&session, &row).is_err());
}

#[test]
fn validated_password_derivation_and_input_boundaries() {
    assert_eq!(
        hex(&derive(b"password", "salt", 1).unwrap()),
        "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
    );
    let pass = "عبارة مرور طويلة للاختبار"
        .encode_utf16()
        .collect::<Vec<_>>();
    assert!(validate("someone@example.com", &pass).is_ok());
    assert!(validate("someone@@example.com", &pass).is_err());
    assert!(validate("someone@example.com", &pass[..3]).is_err());
    assert!(validate("someone@example.com", &"1234567".encode_utf16().collect::<Vec<_>>()).is_err());
    assert!(validate("someone@example.com", &"12345678".encode_utf16().collect::<Vec<_>>()).is_ok());
    assert!(Session::path("../../other/profile").is_err());
    assert_ne!(
        Session::path("Abcd1234sampleuser").unwrap(),
        Session::path("abcd1234sampleuser").unwrap()
    );
}

#[test]
fn catalog_is_allowlisted_provider_independent_and_merges_by_id() {
    let mut s = Settings::default();
    s.handoff_folder = Some("never-upload".into());
    s.accounts[0].name = "شخصي".into();
    s.accounts[0].slot = 23;
    s.select_provider(1);
    s.add_account();
    s.accounts[0].draft = false;
    s.accounts[0].name = "Dev".into();
    s.add_account();
    prepare(&mut s).unwrap();
    let data = snapshot(&s);
    assert_eq!(data["codex"].as_array().unwrap().len(), 1);
    assert_eq!(data["claude"][0]["name"], "شخصي");
    assert_eq!(data["codex"][0]["name"], "Dev");
    for secret in [
        "slot",
        "never-upload",
        "usage",
        "handoff",
        "draft",
        "auto_switch",
    ] {
        assert!(!data.to_string().contains(secret));
    }
    s.select_provider(0);
    assert_eq!(snapshot(&s), data);
    let mut renamed = data.clone();
    renamed["claude"].as_array_mut().unwrap().reverse();
    renamed["claude"][1]["name"] = json!("Personal");
    profiles::select_workspace(Some(std::env::temp_dir().join(crypto::id().unwrap())));
    apply(&mut s, &renamed).unwrap();
    assert_eq!(s.accounts[1].slot, 23);
    assert_eq!(s.accounts[1].name, "Personal");
    assert_eq!(s.handoff_folder.as_deref(), Some("never-upload"));
    let mut invalid = renamed.clone();
    invalid["codex"][0]["name"] = json!("\n");
    assert!(apply(&mut s, &invalid).is_err());
    assert_eq!(snapshot(&s), renamed);
    invalid = renamed.clone();
    invalid["claude"][0] = invalid["claude"][1].clone();
    assert!(apply(&mut s, &invalid).is_err());
    profiles::select_workspace(None);
}

#[test]
fn concurrent_writers_require_an_explicit_choice() {
    let base = json!(1);
    let local = json!(2);
    let remote = json!(3);
    assert!(matches!(
        catalog::decision(&base, &base, &remote, Mode::Auto),
        Ok(Change::Pull)
    ));
    assert!(matches!(
        catalog::decision(&base, &local, &base, Mode::Auto),
        Ok(Change::Push)
    ));
    assert!(matches!(
        catalog::decision(&base, &local, &remote, Mode::Auto),
        Err(CONFLICT)
    ));
    assert!(matches!(
        catalog::decision(&base, &local, &remote, Mode::KeepCloud),
        Ok(Change::Pull)
    ));
    assert!(matches!(
        catalog::decision(&base, &local, &remote, Mode::KeepDevice),
        Ok(Change::Push)
    ));
    assert!(matches!(
        catalog::decision(&Value::Null, &local, &remote, Mode::Auto),
        Ok(Change::Pull)
    ));
}

#[test]
fn workers_keep_their_original_workspace_across_signout() {
    let (tx, rx) = std::sync::mpsc::channel();
    let original = std::env::temp_dir().join(crypto::id().unwrap());
    profiles::select_workspace(Some(original.clone()));
    profiles::spawn_worker(move || tx.send(profiles::base().unwrap()).unwrap());
    profiles::select_workspace(None);
    assert_eq!(rx.recv().unwrap(), original);
    assert_ne!(profiles::base().unwrap(), original);
}

#[test]
fn base64_and_sealed_payloads_roundtrip_and_reject_damage() {
    for len in [0usize, 1, 2, 3, 4, 5, 17, 300] {
        let bytes: Vec<u8> = (0..len).map(|i| (i * 37 % 251) as u8).collect();
        assert_eq!(crypto::unbase64(&crypto::base64(&bytes)).unwrap(), bytes);
    }
    assert!(crypto::unbase64("AAAAA").is_err());
    assert!(crypto::unbase64("A===").is_err());
    assert!(crypto::unbase64("AA=A").is_err());
    assert!(crypto::unbase64("AA==AAAA").is_err());
    let key = [7u8; 32];
    let sealed = crypto::seal(&key, b"secret").unwrap();
    assert_eq!(crypto::unseal(&key, &sealed).unwrap(), b"secret");
    assert!(!String::from_utf8_lossy(&sealed).contains("secret"));
    let mut other = [7u8; 32];
    other[0] ^= 1;
    assert!(crypto::unseal(&other, &sealed).is_err());
    let mut torn = sealed.clone();
    torn[0] ^= 1;
    assert!(crypto::unseal(&key, &torn).is_err());
}

fn saved_state(key: &[u8]) -> Vec<u8> {
    let mut wrapped = b"DPAPI".to_vec();
    wrapped.extend(profiles::dpapi(key, true).unwrap());
    json!({"os_crypt":{"encrypted_key": crypto::base64(&wrapped)}})
        .to_string()
        .into_bytes()
}

fn claude_files(key: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![
        ("auth.json".into(), br#"{"lastKnownAccountUuid":"uuid-one"}"#.to_vec()),
        ("cli.bin".into(), br#"{"claudeAiOauth":{"accessToken":"terminal-secret"}}"#.to_vec()),
        ("Local State".into(), saved_state(key)),
        ("Network/Cookies".into(), b"cookie-database".to_vec()),
    ]
}

#[derive(Default)]
struct FakeFirestore {
    header: Option<Value>,
    chunks: Vec<Option<Value>>,
}

fn fake_wire(server: &mut FakeFirestore) -> impl FnMut(sessions::Part, Value) -> Result<Value> + '_ {
    move |part, body| match part {
        sessions::Part::Header => {
            if body.is_null() {
                Ok(server.header.clone().unwrap_or(Value::Null))
            } else {
                server.header = Some(body.clone());
                Ok(body)
            }
        }
        sessions::Part::Chunk(index) => {
            if body.is_null() {
                Ok(server
                    .chunks
                    .get(index)
                    .cloned()
                    .flatten()
                    .unwrap_or(Value::Null))
            } else {
                if server.chunks.len() <= index {
                    server.chunks.resize(index + 1, None);
                }
                server.chunks[index] = Some(body.clone());
                Ok(body)
            }
        }
    }
}

#[test]
fn saved_sign_ins_travel_encrypted_and_install_on_a_second_device() {
    let key = [9u8; 32];
    let uid = "example-user-0001";
    let mut server = FakeFirestore::default();

    let first = std::env::temp_dir().join(crypto::id().unwrap());
    profiles::select_workspace(Some(first.clone()));
    let mut files = std::collections::BTreeMap::new();
    for (path, bytes) in claude_files(&key) {
        files.insert(path, bytes);
    }
    profiles::cloud_install(1, &files).unwrap();
    codex::cloud_install(
        2,
        br#"{"tokens":{"account_id":"codex-account-one"}}"#,
    )
    .unwrap();

    let mut a = Settings::default();
    a.accounts = vec![accounts::Account {
        sync_id: "a".repeat(32),
        slot: 1,
        draft: false,
        name: "Work".into(),
        usage: None,
    }];
    a.other_accounts = vec![accounts::Account {
        sync_id: "b".repeat(32),
        slot: 2,
        draft: false,
        name: "Codex".into(),
        usage: None,
    }];
    a.provider = 0;
    a.cloud_sessions = true;
    {
        let mut wire = fake_wire(&mut server);
        assert!(!sessions::sync(&key, uid, &mut a, true, &mut wire).unwrap());
    }
    assert_eq!(a.cloud_sessions_rev, 1);
    assert!(a.cloud_sessions_stamp.len() > 10);
    let stored = serde_json::to_string(&server.header).unwrap();
    assert!(!stored.contains("terminal-secret"));
    assert!(!server.chunks.is_empty());

    // A second PC starts with the same account names and no saved sign-ins.
    let second = std::env::temp_dir().join(crypto::id().unwrap());
    profiles::select_workspace(Some(second.clone()));
    let mut b = a.clone();
    b.cloud_sessions_stamp.clear();
    b.cloud_sessions_rev = 0;
    b.cloud_sessions_at = 0;
    {
        let mut wire = fake_wire(&mut server);
        assert!(sessions::sync(&key, uid, &mut b, true, &mut wire).unwrap());
    }
    assert!(profiles::saved(1));
    assert!(codex::saved(2));
    assert!(profiles::cloud_export(1)
        .unwrap()
        .contains_key("Network/Cookies"));
    // The Chromium key was rewrapped for this Windows user, not copied raw.
    let state = profiles::cloud_export(1).unwrap();
    let local: Value = serde_json::from_slice(&state["Local State"]).unwrap();
    let wrapped = crypto::unbase64(local["os_crypt"]["encrypted_key"].as_str().unwrap()).unwrap();
    assert_eq!(&wrapped[..5], b"DPAPI");
    assert_eq!(profiles::dpapi(&wrapped[5..], false).unwrap(), key);

    // A second pass does not replace a sign-in that is already saved.
    let path = second.join("account-1").join("cli.bin");
    profiles::write_atomic(&path, &profiles::dpapi(b"local", true).unwrap()).unwrap();
    {
        let mut wire = fake_wire(&mut server);
        assert!(!sessions::sync(&key, uid, &mut b, true, &mut wire).unwrap());
    }
    assert_eq!(
        profiles::dpapi(&std::fs::read(&path).unwrap(), false).unwrap(),
        b"local"
    );
    profiles::select_workspace(None);
}

#[test]
fn login_seed_copies_saved_signins_and_leaves_originals_intact() {
    let root = std::env::temp_dir().join(crypto::id().unwrap());
    let source = root.join("local");
    let destination = root.join("member");
    profiles::select_workspace(Some(source.clone()));
    let files = claude_files(&[9u8; 32]).into_iter().collect();
    profiles::cloud_install(1, &files).unwrap();
    codex::cloud_install(2, br#"{"tokens":{"account_id":"local-codex"}}"#).unwrap();
    let mut local = Settings::default();
    local.accounts.truncate(1);
    local.other_accounts = vec![local.accounts[0].clone()];
    local.other_accounts[0].slot = 2;
    prepare(&mut local).unwrap();
    let seed = seed(&local).unwrap();
    profiles::select_workspace(Some(destination.clone()));
    let mut target = local.clone();
    assert!(install_seed(&seed, &mut target).unwrap());
    assert!(profiles::saved(1));
    assert_eq!(codex::account_identity(2).unwrap(), "local-codex");
    assert_eq!(profiles::base().unwrap(), destination);
    codex::cloud_install(3, br#"{"tokens":{"account_id":"unrelated"}}"#).unwrap();
    let before = std::fs::read(destination.join("codex/account-2.bin")).unwrap();
    assert!(!install_seed(&seed, &mut target).unwrap());
    assert_eq!(std::fs::read(destination.join("codex/account-2.bin")).unwrap(), before);
    assert_eq!(target.accounts.len(), 1);
    assert_eq!(target.other_accounts.len(), 1);
    profiles::select_workspace(Some(source));
    assert!(profiles::saved(1));
    assert_eq!(codex::account_identity(2).unwrap(), "local-codex");
    profiles::select_workspace(None);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn muisland_login_does_not_change_the_live_codex_desktop_home() {
    let expected = crate::codex_desktop::home().unwrap();
    let root = std::env::temp_dir().join(crypto::id().unwrap());
    profiles::select_workspace(Some(root));
    assert_eq!(crate::codex_desktop::home().unwrap(), expected);
    profiles::select_workspace(None);
}

#[test]
fn linux_cloud_fixture_restores_on_windows_and_exports_the_same_wire_protocol() {
    let fixture: Value = serde_json::from_str(include_str!("../../tests/fixtures/cloud-linux-v1.json")).unwrap();
    let mut session = example();
    session.uid = fixture["uid"].as_str().unwrap().into();
    session.key = crypto::unbase64(fixture["key"].as_str().unwrap()).unwrap().try_into().unwrap();
    assert_eq!(crypto::hex(&crypto::derive(fixture["password"].as_str().unwrap().as_bytes(),
        &format!("MuIsland auth v1/{}/{}", http::PROJECT, fixture["email"].as_str().unwrap()), 600_000).unwrap()), fixture["auth"]);
    assert_eq!(read_record(&session, &fixture["profile"]).unwrap(), (1, fixture["catalog"].clone()));
    let root = std::env::temp_dir().join(crypto::id().unwrap());
    profiles::select_workspace(Some(root.clone()));
    let mut settings = Settings::default();
    catalog::apply(&mut settings, &fixture["catalog"]).unwrap();
    let mut server = FakeFirestore {
        header: Some(fixture["session_header"].clone()),
        chunks: fixture["session_chunks"].as_array().unwrap().iter().cloned().map(Some).collect(),
    };
    assert!(sessions::sync(&session.key, &session.uid, &mut settings, true, &mut fake_wire(&mut server)).unwrap());
    let slot = settings.accounts[0].slot;
    let files = profiles::cloud_export(slot).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&files["auth.json"]).unwrap()["lastKnownAccountUuid"], "invented-account");
    let state: Value = serde_json::from_slice(&files["Local State"]).unwrap();
    let wrapped = crypto::unbase64(state["os_crypt"]["encrypted_key"].as_str().unwrap()).unwrap();
    let key = profiles::dpapi(&wrapped[5..], false).unwrap();
    let auth: Value = serde_json::from_slice(&files["auth.json"]).unwrap();
    let cache = crypto::unbase64(auth["oauth:tokenCacheV2"].as_str().unwrap()).unwrap();
    let mut sealed = cache[3..15].to_vec();
    sealed.extend_from_slice(&cache[cache.len()-16..]);
    sealed.extend_from_slice(&cache[15..cache.len()-16]);
    let cache: Value = serde_json::from_slice(&crypto::unseal(&key.try_into().unwrap(), &sealed).unwrap()).unwrap();
    assert_eq!(cache["access_token"], "invented-claude-token");
    assert_eq!(crate::codex::account_identity(settings.other_accounts[0].slot).unwrap(), "invented-codex");
    if let Some(output) = std::env::var_os("MUISLAND_WIRE_FIXTURE_OUT") {
        let mut exported = fixture.clone();
        exported["profile"] = record(&session, 1, &fixture["catalog"]).unwrap();
        exported["session_header"] = server.header.unwrap();
        exported["session_chunks"] = json!(server.chunks.into_iter().map(Option::unwrap).collect::<Vec<_>>());
        std::fs::write(output, serde_json::to_vec_pretty(&exported).unwrap()).unwrap();
    }
    profiles::select_workspace(None);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn login_seed_keeps_cloud_identity_with_same_name_and_occupied_slot() {
    let root = std::env::temp_dir().join(crypto::id().unwrap());
    profiles::select_workspace(Some(root.join("local")));
    codex::cloud_install(1, br#"{"tokens":{"account_id":"local-codex"}}"#).unwrap();
    let mut local = Settings::default();
    local.other_accounts = vec![local.accounts[0].clone()];
    local.accounts.clear();
    prepare(&mut local).unwrap();
    let seed = seed(&local).unwrap();
    profiles::select_workspace(Some(root.join("member")));
    let mut target = local.clone();
    target.other_accounts[0].sync_id = crypto::id().unwrap();
    codex::cloud_install(1, br#"{"tokens":{"account_id":"cloud-codex"}}"#).unwrap();
    target.select_provider(1);
    assert!(install_seed(&seed, &mut target).unwrap());
    assert_eq!(target.provider, 1);
    assert_eq!(target.accounts.len(), 2);
    assert_eq!(codex::account_identity(1).unwrap(), "cloud-codex");
    assert_eq!(codex::account_identity(2).unwrap(), "local-codex");
    assert!(!install_seed(&seed, &mut target).unwrap());
    assert_eq!(target.accounts.len(), 2);
    profiles::select_workspace(None);
    std::fs::remove_dir_all(root).unwrap();
}

