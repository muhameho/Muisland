//! The only network transport for MuIsland accounts. Fixed HTTPS origin,
//! no redirect following and no server bodies in user-visible errors.
use super::*;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
fn handle(p: *mut c_void) -> Result<Handle> {
    if p.is_null() {
        Err(OFFLINE)
    } else {
        Ok(Handle(p))
    }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub const PROJECT: &str = "muisland-3ddb8";
// Public Firebase application identifier. Authorization is enforced by the
// Firebase ID token and firestore.rules. Never put an admin key here.
const API_KEY: &str = "AIzaSyBsNgRnq_E9QUgLdrMzxOsl_5hVf34Mx00";
pub fn auth(method: &str, body: Value) -> Result<Value> {
    request(
        "identitytoolkit.googleapis.com",
        "POST",
        &format!("/v1/accounts:{method}?key={API_KEY}"),
        "",
        body,
    )
}
pub fn refresh(refresh: &str) -> Result<Value> {
    if refresh.is_empty() || refresh.len() > 16384 {
        return Err(EXPIRED);
    }
    let mut encoded = String::new();
    for b in refresh.bytes() {
        use std::fmt::Write;
        let _ = write!(encoded, "%{b:02X}");
    }
    request(
        "securetoken.googleapis.com",
        "POST",
        &format!("/v1/token?key={API_KEY}"),
        "",
        Value::String(format!("grant_type=refresh_token&refresh_token={encoded}")),
    )
}
pub fn profile(uid: &str, token: &str, body: Value) -> Result<Value> {
    document("profiles", uid, "", token, body)
}
pub fn session(uid: &str, token: &str, body: Value) -> Result<Value> {
    document("sessions", uid, "", token, body)
}
pub fn session_part(uid: &str, index: usize, token: &str, body: Value) -> Result<Value> {
    if index > 63 {
        return Err(INVALID);
    }
    document("sessions", uid, &format!("/chunks/{index}"), token, body)
}
pub fn browser_session(uid: &str, provider: &str, id: &str, token: &str, mut body: Value) -> Result<Value> {
    if !matches!(provider, "claude" | "codex") || id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(INVALID); }
    let mut tail = format!("/chunks/browser_{provider}_{id}");
    if !body.is_null() {
        let update = body.as_object_mut().ok_or(INVALID)?.remove("_updateTime").unwrap_or(Value::Null);
        tail.push_str(&match update.as_str() {
            Some(time) if !time.is_empty() && time.len() < 128 && time.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b':' | b'.' | b'-')) => format!("?currentDocument.updateTime={}", time.replace(':', "%3A")),
            None => "?currentDocument.exists=false".into(),
            _ => return Err(INVALID),
        });
    }
    document("sessions", uid, &tail, token, body)
}
fn document(collection: &str, uid: &str, tail: &str, token: &str, body: Value) -> Result<Value> {
    if !token_safe(token) || token.is_empty() {
        return Err(EXPIRED);
    }
    if !collection
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b == b'_')
        || !uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || uid.is_empty()
    {
        return Err(INVALID);
    }
    let path = format!(
        "/v1/projects/{PROJECT}/databases/(default)/documents/{collection}/{uid}{tail}"
    );
    request(
        "firestore.googleapis.com",
        if body.is_null() { "GET" } else { "PATCH" },
        &path,
        token,
        body,
    )
}
fn request(host: &str, method: &str, path: &str, token: &str, body: Value) -> Result<Value> {
    let content = if body.is_string() {
        "application/x-www-form-urlencoded"
    } else {
        "application/json"
    };
    let data = match body {
        Value::Null => Vec::new(),
        Value::String(s) => s.into_bytes(),
        v => v.to_string().into_bytes(),
    };
    let mut headers = format!("Content-Type: {content}\r\nAccept: application/json\r\n");
    if !token.is_empty() {
        headers.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    let headers = wide(&headers);
    unsafe {
        let session = handle(WinHttpOpen(
            wide("MuIsland/1").as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 5000, 5000, 10000, 10000) == 0 {
            return Err(OFFLINE);
        }
        let conn = handle(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0))?;
        let req = handle(WinHttpOpenRequest(
            conn.0,
            wide(method).as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&policy as *const u32).cast(),
            4,
        ) == 0
            || WinHttpSendRequest(
                req.0,
                headers.as_ptr(),
                (headers.len() - 1) as u32,
                if data.is_empty() {
                    null()
                } else {
                    data.as_ptr().cast()
                },
                data.len() as u32,
                data.len() as u32,
                0,
            ) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            return Err(OFFLINE);
        }
        let mut status = 0u32;
        let mut size = 4;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            null_mut(),
        ) == 0
        {
            return Err(OFFLINE);
        }

        match status {
            200..=299 => {}
            429 => return Err("Too many attempts. Try again later."),
            404 if method == "GET" => return Ok(Value::Null),
            409 => return Err(RACE),
            412 if path.contains("/chunks/browser_") => return Err(BROWSER_CONFLICT),
            400..=499 if host == "identitytoolkit.googleapis.com" => return Err(LOGIN),
            403 if method == "PATCH" => return Err(RACE),
            400..=499 => return Err(EXPIRED),
            _ => return Err(OFFLINE),
        }
        let mut bytes = Vec::new();
        loop {
            let mut buf = [0u8; 8192];
            let mut n = 0;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) == 0 {
                return Err(OFFLINE);
            }
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n as usize]);
            if bytes.len() > 256 * 1024 {
                return Err(INVALID);
            }
        }
        if bytes.is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_slice(&bytes).map_err(|_| INVALID)
        }
    }
}
fn token_safe(s: &str) -> bool {
    s.len() <= 16384
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
