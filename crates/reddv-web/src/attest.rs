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

//! App devices (docs/REMOTE-API.md section 3a): their EC P-256 keys, the
//! signatures they make over sign-in challenges, and Android key attestation.
//!
//! Attestation proves at enrolment that the app's key was made inside the
//! phone's secure hardware (TEE or StrongBox) and, for *unlock to control*,
//! that the hardware only uses it after the phone's fingerprint, face or
//! screen lock. The certificate chain must end at one of Google's
//! attestation roots (matched by public key, so a root's reissued
//! certificates all count); the leaf carries the key and Android's key
//! description extension.

use x509_parser::prelude::*;

/// Android's key description extension.
const KEY_DESCRIPTION_OID: &str = "1.3.6.1.4.1.11129.2.1.17";
const EC_PUBLIC_KEY_OID: &str = "1.2.840.10045.2.1";
const P256_OID: &str = "1.2.840.10045.3.1.7";

/// Google's attestation roots (public data from android.googleapis.com/attestation/root).
const GOOGLE_ROOTS: [&str; 2] = [include_str!("../assets/android-root-rsa.pem"), include_str!("../assets/android-root-ec.pem")];

/// AuthorizationList tags (Android KeyMint).
const TAG_ALGORITHM: u32 = 2;
const TAG_NO_AUTH_REQUIRED: u32 = 503;
const TAG_USER_AUTH_TYPE: u32 = 504;
const ALGORITHM_EC: u64 = 3;

/// What an attestation showed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Attested {
    /// `tee` or `strongbox`.
    pub security: &'static str,
    /// The hardware uses the key only after the user unlocks.
    pub unlock: bool,
}

/// The public key of every trusted root (SubjectPublicKeyInfo DER): Google's and any `extra`.
pub(crate) fn roots(extra: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = GOOGLE_ROOTS
        .iter()
        .filter_map(|pem| {
            let der = pem_der(pem)?;
            let (_, c) = parse_x509_certificate(&der).ok()?;
            Some(c.public_key().raw.to_vec())
        })
        .collect();
    out.extend(extra.iter().cloned());
    out
}

fn pem_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    reddv_core::security::b64_decode(&body)
}

/// The uncompressed EC point of a P-256 SubjectPublicKeyInfo, or why not.
pub(crate) fn p256_point(spki: &[u8]) -> Result<Vec<u8>, String> {
    let (rest, k) = SubjectPublicKeyInfo::from_der(spki).map_err(|_| "The public key could not be read.".to_string())?;
    let curve = k.algorithm.parameters.as_ref().and_then(|p| p.as_oid().ok()).map(|o| o.to_id_string());
    if !rest.is_empty() || k.algorithm.algorithm.to_id_string() != EC_PUBLIC_KEY_OID || curve.as_deref() != Some(P256_OID) {
        return Err("The key must be an EC P-256 key.".into());
    }
    let point = k.subject_public_key.data.to_vec();
    if point.len() != 65 || point[0] != 4 {
        return Err("The key must be an uncompressed EC P-256 point.".into());
    }
    Ok(point)
}

/// Check an ECDSA P-256 SHA-256 signature (ASN.1 DER, as Android's
/// `SHA256withECDSA` makes) by the key `spki` over `message`.
pub(crate) fn verify_signature(spki: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let Ok(point) = p256_point(spki) else { return false };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_ASN1, point).verify(message, signature).is_ok()
}

/// Verify an attestation chain (leaf first, DER) for `public_key` (SPKI DER)
/// made with `challenge` as its attestation challenge.
pub(crate) fn verify(chain: &[Vec<u8>], public_key: &[u8], challenge: &[u8], trusted: &[Vec<u8>]) -> Result<Attested, String> {
    if chain.is_empty() || chain.len() > 10 {
        return Err("The app sent no attestation (or too long a chain).".into());
    }
    let certs: Vec<X509Certificate> = chain
        .iter()
        .map(|der| parse_x509_certificate(der).map(|(_, c)| c).map_err(|_| "An attestation certificate could not be read.".to_string()))
        .collect::<Result<_, _>>()?;
    for pair in certs.windows(2) {
        pair[0].verify_signature(Some(pair[1].public_key())).map_err(|_| "The attestation chain does not verify.".to_string())?;
    }
    let root = certs.last().expect("not empty");
    if !trusted.iter().any(|k| k.as_slice() == root.public_key().raw) {
        return Err("The attestation does not come from Google's attestation root (a genuine Android device).".into());
    }
    let leaf = &certs[0];
    if leaf.public_key().raw != public_key {
        return Err("The attestation is for a different key.".into());
    }
    let ext = leaf
        .extensions()
        .iter()
        .find(|e| e.oid.to_id_string() == KEY_DESCRIPTION_OID)
        .ok_or("The attestation has no Android key description.")?;
    let d = key_description(ext.value).ok_or("The Android key description could not be read.")?;
    if d.challenge != challenge {
        return Err("The attestation was made for another enrolment (challenge mismatch).".into());
    }
    let security = match d.security_level {
        1 => "tee",
        2 => "strongbox",
        _ => return Err("The key is not in the phone's secure hardware (software attestation).".into()),
    };
    if d.hardware.get(TAG_ALGORITHM).and_then(int) != Some(ALGORITHM_EC) {
        return Err("The attested key is not an EC key.".into());
    }
    let unlock = d.hardware.get(TAG_USER_AUTH_TYPE).and_then(int).is_some_and(|t| t != 0) && d.hardware.get(TAG_NO_AUTH_REQUIRED).is_none();
    Ok(Attested { security, unlock })
}

// ------------------------------------------------------- revocation list

/// Google's list of revoked attestation keys (public; nothing is sent).
const STATUS_URL: &str = "https://android.googleapis.com/attestation/status";
/// The list is fetched again after this long.
const STATUS_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// The revoked serial numbers (lower-case hex), cached.
#[derive(Default)]
pub(crate) struct Revocations(std::sync::Mutex<Option<(std::time::Instant, std::collections::HashSet<String>)>>);

impl Revocations {
    /// Which certificates of `chain` are revoked (their serials), or `None`
    /// when the list could not be had.
    pub fn revoked(&self, chain: &[Vec<u8>]) -> Option<Vec<String>> {
        let mut cache = self.0.lock().ok()?;
        if cache.as_ref().is_none_or(|(t, _)| t.elapsed() > STATUS_TTL) {
            if let Some(list) = fetch_status() {
                *cache = Some((std::time::Instant::now(), list));
            }
        }
        let (_, list) = cache.as_ref()?;
        Some(chain.iter().filter_map(|der| parse_x509_certificate(der).ok().map(|(_, c)| format!("{:x}", c.serial))).filter(|s| list.contains(s)).collect())
    }
}

fn fetch_status() -> Option<std::collections::HashSet<String>> {
    let body = reddv_core::bm_api::agent().get(STATUS_URL).call().ok()?.into_string().ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    Some(v.get("entries")?.as_object()?.keys().map(|k| k.to_ascii_lowercase()).collect())
}

/// Whether the chain ends at one of Google's roots (not a test root).
pub(crate) fn google_rooted(chain: &[Vec<u8>]) -> bool {
    let google = roots(&[]);
    chain.last().and_then(|der| parse_x509_certificate(der).ok()).is_some_and(|(_, c)| google.iter().any(|k| k.as_slice() == c.public_key().raw))
}

// ------------------------------------------------------------------ DER

/// One DER element: (class bits, constructed, tag number, contents).
struct Tlv<'a> {
    class: u8,
    tag: u32,
    value: &'a [u8],
}

fn tlv(input: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let (&first, mut rest) = input.split_first()?;
    let class = first >> 6;
    let mut tag = (first & 0x1f) as u32;
    if tag == 0x1f {
        // High tag number: base 128, high bit continues.
        tag = 0;
        loop {
            let (&b, r) = rest.split_first()?;
            rest = r;
            tag = tag.checked_mul(128)? | (b & 0x7f) as u32;
            if b & 0x80 == 0 {
                break;
            }
        }
    }
    let (&l, r) = rest.split_first()?;
    rest = r;
    let len = if l < 0x80 {
        l as usize
    } else {
        let n = (l & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |a, b| a << 8 | *b as usize);
        rest = &rest[n..];
        len
    };
    if rest.len() < len {
        return None;
    }
    Some((Tlv { class, tag, value: &rest[..len] }, &rest[len..]))
}

fn children(mut input: &[u8]) -> Option<Vec<Tlv<'_>>> {
    let mut out = Vec::new();
    while !input.is_empty() {
        let (t, rest) = tlv(input)?;
        out.push(t);
        input = rest;
    }
    Some(out)
}

/// An unsigned INTEGER or ENUMERATED value (inside an explicit tag, or bare).
fn int(t: &Tlv) -> Option<u64> {
    let v = if t.class == 2 { tlv(t.value)?.0.value } else { t.value };
    if v.is_empty() || v.len() > 8 {
        return None;
    }
    Some(v.iter().fold(0u64, |a, b| a << 8 | *b as u64))
}

struct AuthList<'a>(Vec<Tlv<'a>>);

impl<'a> AuthList<'a> {
    fn get(&self, tag: u32) -> Option<&Tlv<'a>> {
        self.0.iter().find(|t| t.class == 2 && t.tag == tag)
    }
}

struct KeyDescription<'a> {
    security_level: u64,
    challenge: &'a [u8],
    hardware: AuthList<'a>,
}

/// KeyDescription ::= SEQUENCE { attestationVersion, attestationSecurityLevel,
/// keyMintVersion, keyMintSecurityLevel, attestationChallenge OCTET STRING,
/// uniqueId, softwareEnforced AuthorizationList, hardwareEnforced AuthorizationList }
fn key_description(der: &[u8]) -> Option<KeyDescription<'_>> {
    let (seq, _) = tlv(der)?;
    let f = children(seq.value)?;
    if f.len() < 8 {
        return None;
    }
    Some(KeyDescription { security_level: int(&f[1])?, challenge: f[4].value, hardware: AuthList(children(f[7].value)?) })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// DER helpers for building test attestations.
    pub fn der(tag: &[u8], content: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        let n = content.len();
        if n < 128 {
            out.push(n as u8);
        } else if n < 256 {
            out.extend([0x81, n as u8]);
        } else {
            out.extend([0x82, (n >> 8) as u8, n as u8]);
        }
        out.extend_from_slice(content);
        out
    }

    #[test]
    fn reads_high_tags_and_google_roots() {
        // [504] EXPLICIT INTEGER 1: context class, constructed, high tag 504 = 0x83 0x78.
        let t = der(&[0xbf, 0x83, 0x78], &der(&[0x02], &[1]));
        let (x, rest) = tlv(&t).unwrap();
        assert!(rest.is_empty());
        assert_eq!((x.class, x.tag, int(&x)), (2, 504, Some(1)));
        assert_eq!(roots(&[]).len(), 2, "both Google roots load");
    }
}

