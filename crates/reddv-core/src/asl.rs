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

//! AllStarLink: App Authentication (standard ASL002), the node lists and
//! the IAX2 call parameters.
//!
//! Two ways in, both over [`crate::iax2`]:
//! - **AppAuth** (any node that accepts apps): RedDV posts the callsign,
//!   AllStarLink portal password and its install ID to
//!   `api.allstarlink.org/v1/appauth/request` and receives a one-time token
//!   (`auth-token`). The IAX2 call then goes to the node as the documented
//!   `allstar-public` user, with the token and callsign in the caller name
//!   (`TOKEN/CALLSIGN`) and the node number as the caller number, which is
//!   where the node's `[allstar-public]` dialplan reads them. A token is
//!   used for one call attempt only.
//! - **IAX Direct** (a node whose owner gave you a user name and secret):
//!   the user name and secret, the node number as the called number and
//!   caller number `0`, as AllStarLink's IAXRpt instructions describe.
//!
//! Node addresses come from AllStarLink's node list (`gennodes.php`,
//! `extnodes` format: `2000=radio@18.224.69.177:4569/2000,18.224.69.177`),
//! with DNS (`<node>.nodes.allstarlink.org`) as the fallback; callsigns,
//! descriptions and locations from `allmondb.php` (`2002|WB6NIL|AllStarLink
//! Parrot|AWS US-EAST-1`). Both are downloaded by Update, never more often
//! than AllStarLink's cache allows.

use crate::iax2::CallParams;
use serde_json::Value;
use std::collections::HashMap;

pub const APPAUTH_URL: &str = "https://api.allstarlink.org/v1/appauth/request";
/// The node list (Update › AllStarLink nodes).
pub const NODES_URL: &str = "https://snodes.allstarlink.org/gennodes.php";
pub const NODES_FILE: &str = "ASL_Nodes.txt";
/// Callsign, description and location per node.
pub const INFO_URL: &str = "https://allmondb.allstarlink.org/allmondb.php";
pub const INFO_FILE: &str = "ASL_NodeInfo.txt";
/// DNS zone with an A record per registered node.
pub const DNS_ZONE: &str = "nodes.allstarlink.org";

/// The IAX user AllStarLink nodes route app connections through, and its
/// published default secret (AllStarLink manual, `iax.conf`).
pub const PUBLIC_USER: &str = "allstar-public";
pub const PUBLIC_SECRET: &str = "allstar";

/// A node's IAX address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAddr {
    pub node: u32,
    pub host: String,
    pub port: u16,
}

/// What `allmondb` says about a node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeInfo {
    pub callsign: String,
    pub description: String,
    pub location: String,
}

impl NodeInfo {
    /// One line for the picker and the tile, e.g. `WB6NIL AllStarLink Parrot, AWS US-EAST-1`.
    pub fn summary(&self) -> String {
        let rest: Vec<&str> = [self.description.as_str(), self.location.as_str()].into_iter().filter(|p| !p.is_empty()).collect();
        [self.callsign.clone(), rest.join(", ")].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

/// Parse `gennodes.php` (`[extnodes]` then `node=radio@host:port/node,ip`).
pub fn parse_nodes(text: &str) -> HashMap<u32, NodeAddr> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((node, rest)) = line.split_once('=') else { continue };
        let Ok(node) = node.trim().parse::<u32>() else { continue };
        let Some(at) = rest.split_once('@').map(|(_, a)| a) else { continue };
        let hostport = at.split('/').next().unwrap_or("");
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().unwrap_or(crate::iax2::DEFAULT_PORT)),
            None => (hostport, crate::iax2::DEFAULT_PORT),
        };
        if host.is_empty() {
            continue;
        }
        out.insert(node, NodeAddr { node, host: host.to_owned(), port });
    }
    out
}

/// Parse `allmondb.php` (`node|callsign|description|location`).
pub fn parse_info(text: &str) -> HashMap<u32, NodeInfo> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut f = line.split('|');
        let Some(node) = f.next().and_then(|n| n.trim().parse::<u32>().ok()) else { continue };
        let callsign = f.next().unwrap_or("").trim().to_owned();
        let description = f.next().unwrap_or("").trim().to_owned();
        // A few rows have an extra field; the location is the rest.
        let location = f.collect::<Vec<_>>().join(" ").trim().to_owned();
        out.insert(node, NodeInfo { callsign, description, location });
    }
    out
}

/// A node number as typed: digits only, 4–7 of them (private 1000–1999,
/// public 2000 and up).
pub fn parse_node(text: &str) -> Option<u32> {
    let t = text.split_whitespace().next()?.trim();
    (t.len() >= 4 && t.len() <= 7 && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse().ok()).flatten()
}

/// A random UUIDv4, RedDV's AppAuth install ID (created once, kept in the settings).
pub fn new_client_id() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut b = [0u8; 16];
    if SystemRandom::new().fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
        b = t.to_le_bytes();
    }
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn is_uuid_v4(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && [8, 13, 18, 23].iter().all(|&i| b[i] == b'-')
        && b.iter().enumerate().all(|(i, c)| [8, 13, 18, 23].contains(&i) || c.is_ascii_hexdigit())
        && b[14] == b'4'
}

/// The request body (ASL002 *Initial Authentication*).
pub fn token_request_body(callsign: &str, password: &str, client_id: &str) -> String {
    serde_json::json!({
        "username": callsign.trim().to_ascii_uppercase(),
        "password": password,
        "client-id": client_id,
    })
    .to_string()
}

/// Read the response: `{"status": true, "auth-token": "…"}`.
pub fn parse_token_response(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "AllStarLink sent an answer RedDV could not read.".to_owned())?;
    match (v.get("status").and_then(Value::as_bool), v.get("auth-token").and_then(Value::as_str)) {
        (Some(true), Some(t)) if !t.trim().is_empty() => Ok(t.trim().to_owned()),
        _ => Err(LOGIN_REFUSED.into()),
    }
}

const LOGIN_REFUSED: &str =
    "AllStarLink refused the sign-in. Check your callsign (Setup › General) and AllStarLink portal password (Setup › Analogue), and that your portal account is validated.";

/// Ask AllStarLink for a one-time token (blocking; run it off the session thread).
pub fn request_token(url: &str, callsign: &str, password: &str, client_id: &str) -> Result<String, String> {
    if password.is_empty() {
        return Err("Enter your AllStarLink portal password in Setup › Analogue to connect to nodes.".into());
    }
    let agent = crate::bm_api::agent();
    let res = agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&token_request_body(callsign, password, client_id));
    match res {
        Ok(r) => parse_token_response(&r.into_string().map_err(|e| e.to_string())?),
        Err(ureq::Error::Status(429, _)) => Err("AllStarLink is limiting sign-in requests. Wait a minute and link again.".into()),
        Err(ureq::Error::Status(code @ (400 | 401 | 403), r)) => {
            // A refusal can still carry the JSON answer.
            let body = r.into_string().unwrap_or_default();
            parse_token_response(&body).map_err(|_| if code == 400 { "AllStarLink did not accept the sign-in request.".to_owned() } else { LOGIN_REFUSED.to_owned() })
        }
        Err(ureq::Error::Status(code, _)) => Err(format!("AllStarLink sign-in failed (HTTP {code}). Try again later.")),
        Err(e) => Err(format!("AllStarLink could not be reached: {e}")),
    }
}

/// How RedDV calls the node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// AppAuth with a one-time token.
    App { token: String },
    /// IAX Direct: the owner's user name and secret.
    Direct { user: String, secret: String },
}

/// The IAX2 NEW fields for a call to `node`.
pub fn call_params(node: u32, callsign: &str, access: &Access) -> CallParams {
    let call = callsign.trim().to_ascii_uppercase();
    match access {
        Access::App { token } => CallParams {
            username: PUBLIC_USER.into(),
            secret: PUBLIC_SECRET.into(),
            called_number: String::new(),
            called_context: String::new(),
            calling_number: node.to_string(),
            calling_name: format!("{token}/{call}"),
            display: node.to_string(),
        },
        Access::Direct { user, secret } => CallParams {
            username: user.trim().to_owned(),
            secret: secret.clone(),
            called_number: node.to_string(),
            called_context: String::new(),
            calling_number: "0".into(),
            calling_name: call,
            display: node.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_node_list() {
        let text = "[extnodes]\n\n2000=radio@18.224.69.177:4569/2000,18.224.69.177\n2002=radio@node.example.org/2002,NONE\n;comment\nbad=line\n";
        let n = parse_nodes(text);
        assert_eq!(n[&2000], NodeAddr { node: 2000, host: "18.224.69.177".into(), port: 4569 });
        assert_eq!(n[&2002].port, 4569);
        assert_eq!(n.len(), 2);
    }

    #[test]
    fn parses_node_info() {
        let i = parse_info("2002|WB6NIL|AllStarLink Parrot|AWS US-EAST-1\n2003|KM6RPT|448.280-|San Diego County, CA\n41234|N0CALL||\nx|y\n");
        assert_eq!(i[&2002].summary(), "WB6NIL AllStarLink Parrot, AWS US-EAST-1");
        assert_eq!(i[&41234].summary(), "N0CALL");
        assert_eq!(i.len(), 3);
    }

    #[test]
    fn node_numbers() {
        assert_eq!(parse_node("2002"), Some(2002));
        assert_eq!(parse_node(" 41234 WB6NIL Parrot"), Some(41234));
        assert_eq!(parse_node("123"), None);
        assert_eq!(parse_node("12a4"), None);
    }

    #[test]
    fn client_id_is_a_uuid_v4() {
        let a = new_client_id();
        assert!(is_uuid_v4(&a), "{a}");
        assert_ne!(a, new_client_id());
        assert!(!is_uuid_v4("not-a-uuid"));
    }

    #[test]
    fn token_request_and_response() {
        let body: Value = serde_json::from_str(&token_request_body("vk2amv", "pw", "id")).unwrap();
        assert_eq!(body["username"], "VK2AMV");
        assert_eq!(body["client-id"], "id");
        assert_eq!(parse_token_response(r#"{"status":true,"auth-token":"ab12"}"#), Ok("ab12".into()));
        assert!(parse_token_response(r#"{"status":false,"auth-token":null}"#).is_err());
        assert!(parse_token_response("<html>").is_err());
    }

    #[test]
    fn appauth_and_direct_call_parameters() {
        let p = call_params(2002, "vk2amv", &Access::App { token: "ab12".into() });
        assert_eq!((p.username.as_str(), p.calling_number.as_str(), p.calling_name.as_str()), ("allstar-public", "2002", "ab12/VK2AMV"));
        assert!(p.called_number.is_empty());
        let p = call_params(41234, "vk2amv", &Access::Direct { user: "VK2AMV".into(), secret: "s".into() });
        assert_eq!((p.called_number.as_str(), p.calling_number.as_str(), p.calling_name.as_str()), ("41234", "0", "VK2AMV"));
    }

    /// The token request against a local stand-in for the AllStarLink API.
    #[test]
    fn request_token_over_http() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/appauth/request", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            // Read the headers and the whole body (they may arrive separately).
            let mut got = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len = text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                    if got.len() >= i + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let req = String::from_utf8_lossy(&got).into_owned();
            let body = r#"{"status":true,"auth-token":"f00d"}"#;
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            req
        });
        assert_eq!(request_token(&url, "n0call", "pw", "id-1"), Ok("f00d".into()));
        let req = t.join().unwrap();
        assert!(req.starts_with("POST /v1/appauth/request"));
        assert!(req.contains("\"client-id\":\"id-1\""), "{req}");
        assert!(request_token(&url, "n0call", "", "id").unwrap_err().contains("portal password"));
    }
}
