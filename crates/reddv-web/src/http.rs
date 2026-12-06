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

//! HTTP basics: request heads, bodies and responses.

use std::io::{self, Read, Write};

/// Largest request head accepted, in bytes.
const MAX_HEAD: usize = 16 * 1024;
/// Largest request body read (logins, client messages, microphone chunks).
pub(crate) const MAX_BODY: usize = 256 * 1024;

/// A parsed request line and headers, plus any bytes read past the head.
#[derive(Debug, Clone, Default)]
pub(crate) struct Head {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub rest: Vec<u8>,
}

impl Head {
    /// The first header named `name` (case-insensitive), trimmed.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The target's path, without the query.
    pub fn path(&self) -> &str {
        self.target.split(['?', '#']).next().unwrap_or("")
    }

    /// A query-string value.
    pub fn query(&self, key: &str) -> Option<String> {
        let q = self.target.split_once('?')?.1;
        q.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (k == key).then(|| url_decode(v))
        })
    }

    /// A cookie value.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("Cookie"))
            .flat_map(|(_, v)| v.split(';'))
            .find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('=').map(str::to_owned))
    }

    pub fn is_upgrade(&self) -> bool {
        self.header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
    }
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Reads up to the blank line that ends a request head.
pub(crate) fn read_head<R: Read>(r: &mut R) -> io::Result<Head> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let mut scanned = 0;
    loop {
        if let Some(pos) = buf[scanned..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = scanned + pos;
            let rest = buf.split_off(end + 4);
            buf.truncate(end);
            return parse_head(&buf, rest);
        }
        scanned = buf.len().saturating_sub(3);
        if buf.len() > MAX_HEAD {
            return Err(invalid("request head too large"));
        }
        let n = r.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn parse_head(raw: &[u8], rest: Vec<u8>) -> io::Result<Head> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split_ascii_whitespace();
    let (Some(method), Some(target)) = (first.next(), first.next()) else {
        return Err(invalid("malformed request line"));
    };
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    Ok(Head { method: method.to_string(), target: target.to_string(), headers, rest })
}

/// The request body (`Content-Length`, at most [`MAX_BODY`]).
pub(crate) fn read_body<R: Read>(r: &mut R, head: &Head) -> io::Result<Vec<u8>> {
    let want: usize = head.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if want > MAX_BODY {
        return Err(invalid("request body too large"));
    }
    let mut body = head.rest.clone();
    body.truncate(want);
    while body.len() < want {
        let mut chunk = vec![0u8; want - body.len()];
        let n = r.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok(body)
}

pub(crate) fn url_decode(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%' && i + 2 < b.len())
            .then(|| std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()))
            .flatten();
        match (b[i], hex) {
            (_, Some(x)) => {
                out.push(x);
                i += 3;
                continue;
            }
            (b'+', _) => out.push(b' '),
            (c, _) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) const HTML: &str = "text/html; charset=utf-8";
pub(crate) const JS: &str = "text/javascript; charset=utf-8";
pub(crate) const CSS: &str = "text/css; charset=utf-8";
pub(crate) const JSON: &str = "application/json; charset=utf-8";
pub(crate) const TEXT: &str = "text/plain; charset=utf-8";

/// A complete response.
#[derive(Debug, Clone)]
pub(crate) struct Response {
    pub status: &'static str,
    pub content_type: &'static str,
    pub headers: String,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: &'static str, content_type: &'static str, body: impl Into<Vec<u8>>) -> Response {
        Response { status, content_type, headers: String::new(), body: body.into() }
    }
    pub fn ok(content_type: &'static str, body: impl Into<Vec<u8>>) -> Response {
        Response::new("200 OK", content_type, body)
    }
    pub fn json(status: &'static str, v: &serde_json::Value) -> Response {
        Response::new(status, JSON, v.to_string())
    }
    /// `{"error": code, "message": text}` (plus `retryAfterS` when given).
    pub fn error(status: &'static str, code: &str, message: &str, retry_after_s: Option<u64>) -> Response {
        let mut v = serde_json::json!({ "error": code, "message": message });
        if let Some(s) = retry_after_s {
            v["retryAfterS"] = s.into();
        }
        Response::json(status, &v)
    }
    pub fn redirect(to: &str) -> Response {
        Response::new("302 Found", TEXT, "").with(&format!("Location: {to}"))
    }
    /// Add a field to a JSON object body (other bodies are left as they are).
    pub fn with_json_field(mut self, key: &str, value: serde_json::Value) -> Response {
        if let Ok(serde_json::Value::Object(mut m)) = serde_json::from_slice::<serde_json::Value>(&self.body) {
            m.insert(key.to_owned(), value);
            self.body = serde_json::Value::Object(m).to_string().into_bytes();
        }
        self
    }
    /// Add a header line (without CRLF).
    pub fn with(mut self, header: &str) -> Response {
        self.headers.push_str(header);
        self.headers.push_str("\r\n");
        self
    }
}

pub(crate) fn write_response<W: Write>(w: &mut W, r: &Response, head_only: bool) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n{}Connection: close\r\n\r\n",
        r.status,
        r.content_type,
        r.body.len(),
        r.headers
    );
    let mut out = Vec::with_capacity(head.len() + r.body.len());
    out.extend_from_slice(head.as_bytes());
    if !head_only {
        out.extend_from_slice(&r.body);
    }
    w.write_all(&out)?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_parsing() {
        let raw = b"GET /listen/ws?token=a%2Bb&x HTTP/1.1\r\nHost: a\r\nCookie: x=1; reddv_listen=tok\r\nUpgrade: websocket\r\n\r\nBODY";
        let h = read_head(&mut &raw[..]).unwrap();
        assert_eq!((h.method.as_str(), h.path()), ("GET", "/listen/ws"));
        assert_eq!(h.query("token").as_deref(), Some("a+b"));
        assert_eq!(h.cookie("reddv_listen").as_deref(), Some("tok"));
        assert!(h.is_upgrade());
        assert_eq!(h.rest, b"BODY");
        assert!(read_head(&mut &b"\r\n\r\n"[..]).is_err());
    }
}
