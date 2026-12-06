// SPDX-License-Identifier: CPAL-1.0
// Copyright (c) 2026 Lindsay Harvey VK2AMV
//
// The contents of this file are subject to the Common Public Attribution
// License Version 1.0 (the "License"); you may not use this file except in
// compliance with the License. You may obtain a copy of the License at
// https://opensource.org/license/cpal-1-0 or in the LICENSE file distributed
// with RedDV. The License is based on the Mozilla Public License Version 1.1
// but Sections 14 and 15 have been added to cover use of software over a
// computer network and provide for limited attribution for the Original
// Developer. In addition, Exhibit A has been modified to be consistent with
// Exhibit B.
//
// Software distributed under the License is distributed on an "AS IS" basis,
// WITHOUT WARRANTY OF ANY KIND, either express or implied. See the License
// for the specific language governing rights and limitations under the
// License.
//
// The Original Code is RedDV. The Original Developer is the Initial
// Developer. The Initial Developer of the Original Code is Lindsay Harvey
// VK2AMV. All portions of the code written by Lindsay Harvey VK2AMV are
// Copyright (c) 2026. All Rights Reserved.
// Contributor(s): none.
//
// Attribution (Exhibit B): Based on RedDV by Lindsay Harvey VK2AMV,
// https://reddv.harveylabs.net. It must be shown as the License requires.

//! Security helpers for remote access: random keys, password
//! and PIN hashing, authenticator codes (TOTP) and strength checks.

use ring::{digest, hmac, pbkdf2, rand::SecureRandom};
use std::num::NonZeroU32;

/// Marker that a stored secret is already hashed.
pub const HASH_PREFIX: &str = "pbkdf2-sha256$";
const PBKDF2_ROUNDS: u32 = 100_000;

/// `n` random bytes from the operating system.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    ring::rand::SystemRandom::new().fill(&mut b).expect("system random");
    b
}

/// A random key for tokens, invites and device keys: 32 bytes, URL-safe text.
pub fn random_key() -> String {
    b64url(&random_bytes(32))
}

/// Lower-case hex SHA-256 (keys are stored only as this).
pub fn sha256_hex(data: &[u8]) -> String {
    digest::digest(&digest::SHA256, data).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn b64url(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 3);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// Standard base64 with padding (what Android's `Base64.NO_WRAP` reads and writes).
pub fn b64(data: &[u8]) -> String {
    let mut s = b64url(data).replace('-', "+").replace('_', "/");
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    s
}

/// Base64, standard or URL-safe, padded or not; whitespace ignored.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace() && *c != '=').map(|c| match c {
        '+' => '-',
        '/' => '_',
        c => c,
    }).collect();
    if clean.len() % 4 == 1 {
        return None;
    }
    b64url_decode(&clean)
}

/// Hash a PIN or password for storage.
pub fn hash_secret(secret: &str) -> String {
    let salt = random_bytes(16);
    let mut out = [0u8; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(PBKDF2_ROUNDS).unwrap(), &salt, secret.as_bytes(), &mut out);
    format!("{HASH_PREFIX}{PBKDF2_ROUNDS}${}${}", b64url(&salt), b64url(&out))
}

/// Check a PIN or password against a stored hash.
pub fn verify_secret(secret: &str, stored: &str) -> bool {
    let Some(rest) = stored.strip_prefix(HASH_PREFIX) else { return false };
    let mut it = rest.split('$');
    let (Some(rounds), Some(salt), Some(hash)) = (it.next(), it.next(), it.next()) else { return false };
    let (Some(rounds), Some(salt), Some(hash)) = (rounds.parse::<u32>().ok().and_then(NonZeroU32::new), b64url_decode(salt), b64url_decode(hash)) else {
        return false;
    };
    pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, secret.as_bytes(), &hash).is_ok()
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let v = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32)
    };
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for c in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, &b) in c.iter().enumerate() {
            n |= v(b)? << (18 - 6 * i);
        }
        for i in 0..c.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

/// A stored secret is set (and hashed).
pub fn is_hashed(s: &str) -> bool {
    s.starts_with(HASH_PREFIX)
}

// ------------------------------------------------------------------ TOTP

/// RFC 4648 base32 without padding (authenticator apps' format).
pub fn base32(data: &[u8]) -> String {
    const A: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0);
    for &b in data {
        buf = buf << 8 | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(A[(buf >> (bits - 5) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(A[(buf << (5 - bits) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let (mut buf, mut bits, mut out) = (0u32, 0, Vec::new());
    for c in s.trim().trim_end_matches('=').chars().filter(|c| !c.is_whitespace()) {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        buf = buf << 5 | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

/// A new authenticator secret (20 bytes, base32).
pub fn totp_secret() -> String {
    base32(&random_bytes(20))
}

/// The 30-second step of a Unix time in seconds.
pub fn totp_step(unix_s: u64) -> u64 {
    unix_s / 30
}

/// The 6-digit code for a step (RFC 6238, HMAC-SHA1).
pub fn totp_code(secret_b32: &str, step: u64) -> Option<String> {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &base32_decode(secret_b32)?);
    let mac = hmac::sign(&key, &step.to_be_bytes());
    let h = mac.as_ref();
    let o = (h[19] & 0x0f) as usize;
    let n = (u32::from_be_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]) & 0x7fff_ffff) % 1_000_000;
    Some(format!("{n:06}"))
}

/// Check a code: the previous, current or next step is accepted (a 90 s
/// window), and only steps after `last_used` (each code once). Returns the
/// step it matched, to record as used.
pub fn totp_verify(secret_b32: &str, code: &str, unix_s: u64, last_used: Option<u64>) -> Option<u64> {
    let code = code.trim().replace(' ', "");
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let now = totp_step(unix_s);
    [now.saturating_sub(1), now, now + 1]
        .into_iter()
        .filter(|s| last_used.is_none_or(|u| *s > u))
        .find(|&s| totp_code(secret_b32, s).as_deref() == Some(code.as_str()))
}

/// The `otpauth://` URI an authenticator app scans.
pub fn totp_uri(secret_b32: &str, label: &str) -> String {
    let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    format!("otpauth://totp/{}?secret={secret_b32}&issuer=RedDV&algorithm=SHA1&digits=6&period=30", enc(label))
}

// -------------------------------------------------------------- strength

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Strength {
    Weak,
    Ok,
    Strong,
}

const COMMON: &[&str] = &[
    "password", "password1", "passw0rd", "123456", "12345678", "123456789", "1234567890", "qwerty", "qwertyuiop",
    "letmein", "welcome", "admin", "administrator", "iloveyou", "monkey", "dragon", "football", "baseball", "sunshine",
    "princess", "abc123", "111111", "000000", "trustno1", "master", "superman", "changeme", "secret", "hamradio",
];

/// How strong a password is, and why not, for the meter and Save's warning.
pub fn password_strength(pw: &str, callsign: &str, instance_id: &str) -> (Strength, Vec<String>) {
    let mut why = Vec::new();
    let lower = pw.to_lowercase();
    let n = pw.chars().count();
    let classes = [pw.chars().any(|c| c.is_lowercase()), pw.chars().any(|c| c.is_uppercase()), pw.chars().any(|c| c.is_ascii_digit()), pw.chars().any(|c| !c.is_alphanumeric())]
        .iter()
        .filter(|x| **x)
        .count();
    let call = callsign.trim().to_lowercase();
    if !call.is_empty() && lower.contains(&call) {
        why.push("it contains your callsign".to_owned());
    }
    if !instance_id.is_empty() && pw.contains(instance_id) {
        why.push("it contains the Instance ID".to_owned());
    }
    if lower.contains("reddv") {
        why.push("it contains \"RedDV\"".to_owned());
    }
    if COMMON.iter().any(|c| lower == *c || lower.trim_end_matches(|c: char| c.is_ascii_digit() || c == '!') == *c) {
        why.push("it is a commonly used password".to_owned());
    }
    let chars: Vec<char> = lower.chars().collect();
    let repeats = chars.windows(2).filter(|w| w[0] == w[1]).count();
    let runs = chars.windows(2).filter(|w| (w[1] as i32 - w[0] as i32).abs() == 1).count();
    if n > 0 && (repeats * 2 >= n || runs * 3 >= n * 2 || ["qwerty", "asdf", "zxcv", "1234"].iter().any(|k| lower.contains(k))) {
        why.push("it is a simple pattern".to_owned());
    }
    let strong_shape = (n >= 12 && classes >= 3) || n >= 20;
    if !strong_shape {
        why.push(if n < 12 { format!("it has {n} characters (12 or more with 3 kinds of character, or 20 or more)") } else { "it uses fewer than 3 kinds of character (lower case, upper case, digits, symbols)".to_owned() });
    }
    let strength = if !why.is_empty() && (why.len() > 1 || strong_shape || n < 8) {
        Strength::Weak
    } else if !why.is_empty() {
        Strength::Ok
    } else {
        Strength::Strong
    };
    // Anything with a disqualifier is weak whatever its length.
    let strength = if why.iter().any(|w| !w.starts_with("it has") && !w.starts_with("it uses")) { Strength::Weak } else { strength };
    (strength, why)
}

/// A warning for a short PIN (`min` digits), if any.
pub fn pin_warning(pin: &str, min: usize, what: &str) -> Option<String> {
    let n = pin.trim().chars().count();
    if !pin.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("The {what} PIN should be digits only."));
    }
    (n < min).then(|| format!("The {what} PIN has {n} digits; {min} or more is recommended."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_both_alphabets() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", &[0xfb, 0xff, 0xfe, 0x01]] {
            assert_eq!(b64_decode(&b64(data)).as_deref(), Some(data));
            assert_eq!(b64_decode(&b64url(data)).as_deref(), Some(data));
        }
        assert_eq!(b64(b"foob"), "Zm9vYg==");
        assert_eq!(b64(&[0xfb, 0xff]), "+/8=");
        assert!(b64_decode("a").is_none() && b64_decode("ab$d").is_none());
    }

    #[test]
    fn secrets_hash_and_verify() {
        let h = hash_secret("correct horse");
        assert!(is_hashed(&h));
        assert!(verify_secret("correct horse", &h));
        assert!(!verify_secret("wrong", &h));
        assert_ne!(h, hash_secret("correct horse"), "salted");
        assert!(!verify_secret("x", "plain"));
        assert_eq!(b64url_decode(&b64url(b"hello world!")).unwrap(), b"hello world!");
        assert_eq!(random_key().len(), 43);
    }

    #[test]
    fn totp_matches_rfc_6238_and_allows_drift_once() {
        // RFC 6238 SHA-1 test secret "12345678901234567890".
        let secret = base32(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(totp_code(&secret, totp_step(59)).unwrap(), "287082");
        assert_eq!(totp_code(&secret, totp_step(1_111_111_109)).unwrap(), "081804");
        let t = 1_111_111_109;
        let now = totp_step(t);
        let code = |s| totp_code(&secret, s).unwrap();
        assert_eq!(totp_verify(&secret, &code(now), t, None), Some(now));
        assert_eq!(totp_verify(&secret, &code(now - 1), t, None), Some(now - 1), "previous");
        assert_eq!(totp_verify(&secret, &code(now + 1), t, None), Some(now + 1), "next");
        assert_eq!(totp_verify(&secret, &code(now - 2), t, None), None, "outside the 90 s window");
        assert_eq!(totp_verify(&secret, &code(now), t, Some(now)), None, "each code once");
        assert_eq!(base32_decode(&secret).unwrap(), b"12345678901234567890");
        assert!(totp_uri(&secret, "RedDV VK2ABC (48213907)").starts_with("otpauth://totp/RedDV%20VK2ABC%20%2848213907%29?secret="));
    }

    #[test]
    fn strength() {
        let s = |p| password_strength(p, "VK2ABC", "48213907").0;
        assert_eq!(s("Tr0ub4dor&3-horse"), Strength::Strong);
        assert_eq!(s("four random words here ok"), Strength::Strong);
        assert_eq!(s("Password123!"), Strength::Weak, "common");
        assert_eq!(s("vk2abc-Rocks-2026"), Strength::Weak, "callsign");
        assert_eq!(s("aaaaaaaaaaaaaaaaaaaaaa"), Strength::Weak, "pattern");
        assert_eq!(s("Short1!x"), Strength::Ok);
        assert_eq!(s("abc"), Strength::Weak);
        assert!(pin_warning("1234", 6, "control").is_some() && pin_warning("123456", 6, "control").is_none());
        assert!(pin_warning("12a4", 4, "listen").is_some());
    }
}
