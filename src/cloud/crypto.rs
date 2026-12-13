use super::*;
use crate::backup::{random_key, Gcm};
use windows_sys::Win32::Security::Cryptography::*;

pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(2 * b.len());
    for x in b {
        let _ = write!(out, "{x:02x}");
    }
    out
}
fn unhex(s: &str) -> Result<Vec<u8>> {
    if !s.is_ascii() || s.len() % 2 != 0 || s.len() > 131072 {
        return Err(INVALID);
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| INVALID))
        .collect()
}
pub fn id() -> Result<String> {
    Ok(hex(&random_key().map_err(|_| LOCAL)?[..16]))
}

// Each purpose uses a distinct salt. The authentication result sent to Auth
// cannot be used as the encryption key. The password never goes on the wire.
pub fn derive(password: &[u8], salt: &str, iterations: u64) -> Result<[u8; 32]> {
    let mut key = [0; 32];
    let mut alg = std::ptr::null_mut();
    unsafe {
        if BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            std::ptr::null(),
            BCRYPT_ALG_HANDLE_HMAC_FLAG,
        ) < 0
        {
            return Err(LOCAL);
        }
        let status = BCryptDeriveKeyPBKDF2(
            alg,
            password.as_ptr(),
            password.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            iterations,
            key.as_mut_ptr(),
            32,
            0,
        );
        BCryptCloseAlgorithmProvider(alg, 0);
        if status < 0 {
            return Err(LOCAL);
        }
    }
    Ok(key)
}
const BASE64: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Firebase only stores text, so binary payloads travel as base64. A strict
// decoder keeps a damaged or hostile document from producing arbitrary bytes.
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn unbase64(s: &str) -> Result<Vec<u8>> {
    if !s.is_ascii() || s.len() % 4 != 0 || s.len() > 8 * 1024 * 1024 {
        return Err(INVALID);
    }
    let digit = |c: u8| -> Result<u32> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a') as u32 + 26),
            b'0'..=b'9' => Ok((c - b'0') as u32 + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(INVALID),
        }
    };
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let groups = s.len() / 4;
    for (group, chunk) in s.as_bytes().chunks_exact(4).enumerate() {
        let pad = chunk.iter().filter(|c| **c == b'=').count();
        if pad > 0 && group + 1 != groups {
            return Err(INVALID);
        }
        let full = match pad {
            0 => 4,
            1 if chunk[3] == b'=' => 3,
            2 if chunk[2] == b'=' && chunk[3] == b'=' => 2,
            _ => return Err(INVALID),
        };
        let n = digit(chunk[0])? << 18
            | digit(chunk[1])? << 12
            | if full > 2 { digit(chunk[2])? << 6 } else { 0 }
            | if full > 3 { digit(chunk[3])? } else { 0 };
        out.push((n >> 16) as u8);
        if full > 2 {
            out.push((n >> 8) as u8);
        }
        if full > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

pub fn seal(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let nonce: [u8; 12] = random_key().map_err(|_| LOCAL)?[..12].try_into().unwrap();
    let mut tag = [0u8; 16];
    let content = Gcm::new(key)
        .map_err(|_| LOCAL)?
        .run_nonce(nonce, plain, &mut tag, true)
        .map_err(|_| LOCAL)?;
    let mut out = Vec::with_capacity(28 + content.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&tag);
    out.extend_from_slice(&content);
    Ok(out)
}

pub fn unseal(key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() <= 28 || sealed.len() > 16 * 1024 * 1024 {
        return Err(INVALID);
    }
    let nonce: [u8; 12] = sealed[..12].try_into().unwrap();
    let mut tag: [u8; 16] = sealed[12..28].try_into().unwrap();
    Gcm::new(key)
        .map_err(|_| INVALID)?
        .run_nonce(nonce, &sealed[28..], &mut tag, false)
        .map_err(|_| INVALID)
}

pub fn encrypt(key: &[u8; 32], v: &Value) -> Result<String> {
    let nonce: [u8; 12] = random_key().map_err(|_| LOCAL)?[..12].try_into().unwrap();
    let mut tag = [0u8; 16];
    let content = Gcm::new(key)
        .map_err(|_| LOCAL)?
        .run_nonce(nonce, v.to_string().as_bytes(), &mut tag, true)
        .map_err(|_| LOCAL)?;
    Ok(format!("{}{}{}", hex(&nonce), hex(&tag), hex(&content)))
}
pub fn decrypt(key: &[u8; 32], s: &str) -> Result<Value> {
    let buf = unhex(s)?;
    if buf.len() <= 28 {
        return Err(INVALID);
    }
    let mut tag = buf[12..28].try_into().unwrap();
    let bytes = Gcm::new(key)
        .map_err(|_| LOCAL)?
        .run_nonce(buf[..12].try_into().unwrap(), &buf[28..], &mut tag, false)
        .map_err(|_| INVALID)?;
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}
