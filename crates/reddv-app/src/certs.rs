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

//! Certificates for remote access: RedDV's own certificate,
//! and an installed certificate of the operator's (e.g. Let's Encrypt),
//! which `reddv --install-cert` replaces while RedDV runs.
//!
//! Files in the data folder's `certs`:
//! * `own-cert.pem`, `own-key.pem`, `own-names.txt`: RedDV's own, made with
//!   the names it covers and made again when those change.
//! * `cert.pem`, `key.pem`: the installed certificate (key readable only by the user).

use reddv_web::TlsMaterial;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub fn dir(data: &Path) -> PathBuf {
    data.join("certs")
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)
}

/// The names RedDV's own certificate should cover: this PC, its addresses
/// and the public address's host.
pub fn own_names(public_url: &str) -> Vec<String> {
    let mut names = vec!["localhost".to_owned(), "127.0.0.1".to_owned(), "::1".to_owned()];
    if let Some(h) = std::env::var_os("COMPUTERNAME").or_else(|| std::env::var_os("HOSTNAME")).and_then(|h| h.into_string().ok()) {
        names.push(h.to_lowercase());
    }
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if !i.is_loopback() {
            names.push(i.ip().to_string());
        }
    }
    if let Some(host) = url_host(public_url) {
        names.push(host);
    }
    names.sort();
    names.dedup();
    names
}

/// The host part of `https://host:port/path`.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let hostport = rest.split('/').next()?;
    let host = if let Some(v6) = hostport.strip_prefix('[') { v6.split(']').next()? } else { hostport.rsplit_once(':').map(|(h, _)| h).unwrap_or(hostport) };
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// RedDV's own certificate, made (again) if missing or if the names changed.
pub fn ensure_own(data: &Path, names: &[String], force_new: bool) -> Result<TlsMaterial, String> {
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let (c, k, n) = (d.join("own-cert.pem"), d.join("own-key.pem"), d.join("own-names.txt"));
    let wanted = names.join("\n");
    if !force_new && std::fs::read_to_string(&n).ok().as_deref() == Some(wanted.as_str()) {
        if let (Ok(cert_pem), Ok(key_pem)) = (std::fs::read_to_string(&c), std::fs::read_to_string(&k)) {
            let m = TlsMaterial { cert_pem, key_pem };
            if reddv_web::certified_key(&m).is_ok() && info(&m).is_some_and(|i| !i.expired) {
                return Ok(m);
            }
        }
    }
    let mut params = rcgen::CertificateParams::new(names.to_vec()).map_err(|e| e.to_string())?;
    params.distinguished_name.push(rcgen::DnType::CommonName, "RedDV station");
    params.distinguished_name.push(rcgen::DnType::OrganizationName, "RedDV");
    let now = std::time::SystemTime::now();
    params.not_before = (now - std::time::Duration::from_secs(86_400)).into();
    params.not_after = (now + std::time::Duration::from_secs(10 * 365 * 86_400)).into();
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    let m = TlsMaterial { cert_pem: cert.pem(), key_pem: key.serialize_pem() };
    write_private(&k, &m.key_pem).map_err(|e| e.to_string())?;
    std::fs::write(&c, &m.cert_pem).map_err(|e| e.to_string())?;
    std::fs::write(&n, &wanted).map_err(|e| e.to_string())?;
    Ok(m)
}

/// The installed certificate, if any.
pub fn load_mine(data: &Path) -> Result<TlsMaterial, String> {
    let d = dir(data);
    let cert_pem = std::fs::read_to_string(d.join("cert.pem")).map_err(|_| "No certificate is installed yet (Setup > Remote control > Install certificate).".to_string())?;
    let key_pem = std::fs::read_to_string(d.join("key.pem")).map_err(|_| "The installed certificate has no key.".to_string())?;
    let m = TlsMaterial { cert_pem, key_pem };
    reddv_web::certified_key(&m)?;
    Ok(m)
}

/// When the installed certificate last changed (for watching it).
pub fn mine_stamp(data: &Path) -> Option<std::time::SystemTime> {
    let d = dir(data);
    let a = std::fs::metadata(d.join("cert.pem")).and_then(|m| m.modified()).ok()?;
    let b = std::fs::metadata(d.join("key.pem")).and_then(|m| m.modified()).ok()?;
    Some(a.max(b))
}

/// Facts about a certificate for Setup.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertInfo {
    pub subject: String,
    pub names: Vec<String>,
    pub not_after: String,
    pub days_left: i64,
    pub expired: bool,
    pub self_signed: bool,
    pub fingerprint: String,
}

pub fn info(m: &TlsMaterial) -> Option<CertInfo> {
    use rustls_pki_types::pem::PemObject;
    let der = rustls_pki_types::CertificateDer::pem_slice_iter(m.cert_pem.as_bytes()).next()?.ok()?;
    let (_, x) = x509_parser::parse_x509_certificate(der.as_ref()).ok()?;
    let not_after = x.validity().not_after.timestamp();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let names = x
        .subject_alternative_name()
        .ok()
        .flatten()
        .map(|san| {
            san.value
                .general_names
                .iter()
                .filter_map(|g| match g {
                    x509_parser::extensions::GeneralName::DNSName(d) => Some(d.to_string()),
                    x509_parser::extensions::GeneralName::IPAddress(b) => match b.len() {
                        4 => Some(std::net::Ipv4Addr::new(b[0], b[1], b[2], b[3]).to_string()),
                        16 => <[u8; 16]>::try_from(*b).ok().map(|a| std::net::Ipv6Addr::from(a).to_string()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CertInfo {
        subject: x.subject().to_string(),
        names,
        not_after: chrono::DateTime::from_timestamp(not_after, 0).map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        days_left: (not_after - now) / 86_400,
        expired: not_after <= now,
        self_signed: x.subject() == x.issuer(),
        fingerprint: reddv_web::fingerprint(&m.cert_pem).unwrap_or_default(),
    })
}

/// Whether a certificate covers `host` (exact or `*.` wildcard).
fn covers(names: &[String], host: &str) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(host) || n.strip_prefix("*.").is_some_and(|w| host.split_once('.').is_some_and(|(_, rest)| rest.eq_ignore_ascii_case(w))))
}

/// The outcome of installing a certificate.
pub struct Installed {
    pub message: String,
    pub warning: Option<String>,
}

/// Check a certificate and key, then put them in place atomically. On any
/// problem nothing changes (the installed one is kept).
pub fn install(data: &Path, cert_file: &Path, key_file: &Path, public_url: &str) -> Result<Installed, (i32, String)> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| (1, format!("{}: {e}", p.display())));
    let m = TlsMaterial { cert_pem: read(cert_file)?, key_pem: read(key_file)? };
    reddv_web::certified_key(&m).map_err(|e| (1, e))?;
    let i = info(&m).ok_or((1, "The certificate could not be read.".to_string()))?;
    if i.expired {
        return Err((1, format!("The certificate expired on {}.", i.not_after)));
    }
    let warning = url_host(public_url)
        .filter(|h| !covers(&i.names, h))
        .map(|h| format!("The certificate does not cover the public address's name {h} (it covers {}).", i.names.join(", ")));
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| (2, e.to_string()))?;
    // Key first, then the certificate: the watcher reloads once both are new.
    write_private(&d.join("key.pem.new"), &m.key_pem)
        .and_then(|_| std::fs::write(d.join("cert.pem.new"), &m.cert_pem))
        .and_then(|_| std::fs::rename(d.join("key.pem.new"), d.join("key.pem")))
        .and_then(|_| std::fs::rename(d.join("cert.pem.new"), d.join("cert.pem")))
        .map_err(|e| (2, format!("Could not write the certificate: {e}")))?;
    Ok(Installed { message: format!("Certificate installed: {}, valid until {} ({} days).", i.names.join(", "), i.not_after, i.days_left), warning })
}

/// `reddv --install-cert <fullchain.pem> <privkey.pem>`: exit 0 installed,
/// 1 invalid (old certificate kept), 2 could not write.
pub fn install_cli(data: &Path, args: &[String]) -> i32 {
    let (Some(c), Some(k)) = (args.first(), args.get(1)) else {
        eprintln!("Usage: reddv --install-cert <fullchain.pem> <privkey.pem>");
        return 1;
    };
    let public_url = reddv_core::session::DataStore::new(data, None).load_config().web_public_url;
    let (code, line) = match install(data, Path::new(c), Path::new(k), &public_url) {
        Ok(i) => {
            println!("{}", i.message);
            if let Some(w) = &i.warning {
                eprintln!("Warning: {w}");
            }
            (0, format!("{}{}", i.message, i.warning.map(|w| format!(" Warning: {w}")).unwrap_or_default()))
        }
        Err((code, msg)) => {
            eprintln!("{msg}");
            (code, msg)
        }
    };
    // A trace for unattended renewals.
    let _ = std::fs::create_dir_all(dir(data));
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir(data).join("install.log")) {
        use std::io::Write;
        let _ = writeln!(f, "{} exit {code}: {line}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_certificate_is_kept_until_names_change_and_install_checks_pairs() {
        let d = std::env::temp_dir().join(format!("reddv-certs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let names = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
        let a = ensure_own(&d, &names, false).unwrap();
        assert_eq!(ensure_own(&d, &names, false).unwrap(), a, "kept");
        let i = info(&a).unwrap();
        assert!(i.self_signed && !i.expired && i.days_left > 3000 && i.names.contains(&"127.0.0.1".to_owned()), "{i:?}");
        let b = ensure_own(&d, &["localhost".to_owned()], false).unwrap();
        assert_ne!(a, b, "names changed: made again");
        // Installing: a matching pair goes in; a mismatched one is refused with code 1.
        std::fs::write(d.join("c1.pem"), &a.cert_pem).unwrap();
        std::fs::write(d.join("k1.pem"), &a.key_pem).unwrap();
        std::fs::write(d.join("k2.pem"), &b.key_pem).unwrap();
        let ok = install(&d, &d.join("c1.pem"), &d.join("k1.pem"), "https://radio.example.com").unwrap();
        assert!(ok.warning.unwrap().contains("radio.example.com"));
        assert_eq!(load_mine(&d).unwrap(), a);
        let err = install(&d, &d.join("c1.pem"), &d.join("k2.pem"), "").err().unwrap();
        assert_eq!(err.0, 1);
        assert_eq!(load_mine(&d).unwrap(), a, "old one kept");
        assert_eq!(install_cli(&d, &["/nope".into(), "/nope".into()]), 1);
        assert_eq!(url_host("https://Example.com:8443/reddv").as_deref(), Some("example.com"));
        assert!(covers(&["*.example.com".into()], "radio.example.com"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
