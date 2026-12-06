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

//! APRS-IS chat and D-STAR GPS forwarding.
//!
//! [`AprsClient`] is sans-IO: feed it bytes read from the TCP stream and it
//! returns lines to write plus chat events. [`AprsConnection`] is a small
//! blocking `std::net::TcpStream` wrapper around it.
//!
//! Framing follows APRS101 chapter 14. The addressee field is exactly nine
//! characters, space padded, between two colons. An optional message number
//! follows `{`. An acknowledgement is a message whose text is `ack` plus that
//! number. Every line ends with a single LF.
//!
//! RedDV strips line endings before parsing a message number, so an
//! automatic `ack` line ends with exactly one LF (`…:ack42\n`).

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const DEFAULT_HOST: &str = "euro.aprs2.net";
pub const DEFAULT_PORT: u16 = 14_580;
/// GPS forwarding needs more than this much time since the last forward.
pub const GPS_FORWARD_INTERVAL_MS: u64 = 15_000;
/// Path written on outgoing messages.
pub const PATH: &str = "APRS,TCPIP*,qAC,SIXTH";
/// APRS101: message text is at most 67 characters.
pub const MAX_TEXT: usize = 67;
pub const ADDRESSEE_LEN: usize = 9;

/// Uppercase callsign without its `-SSID` suffix.
pub fn base_call(call: &str) -> String {
    call.trim().split('-').next().unwrap_or("").to_ascii_uppercase()
}

/// APRS-IS passcode: start with `0x73E2`, XOR character pairs (first
/// character in the high byte), and keep the low 15 bits.
pub fn passcode(call: &str) -> u16 {
    let base = base_call(call);
    let mut hash: u16 = 0x73E2;
    for pair in base.as_bytes().chunks(2) {
        hash ^= (pair[0] as u16) << 8;
        if let Some(&lo) = pair.get(1) {
            hash ^= lo as u16;
        }
    }
    hash & 0x7FFF
}

/// The `-G` login identity derived from the station call.
pub fn gateway_call(call: &str) -> String {
    format!("{}-G", base_call(call))
}

/// `user CALL-G pass NUMBER vers RedDV <version>` plus LF.
pub fn login_line(login: &str, pass: u16) -> String {
    format!("user {login} pass {pass} vers RedDV {}\n", env!("CARGO_PKG_VERSION"))
}

/// Pad or cut an addressee to the nine-character field.
pub fn addressee(to: &str) -> String {
    let to: String = to.trim().chars().take(ADDRESSEE_LEN).collect();
    format!("{to:<ADDRESSEE_LEN$}")
}

/// Remove the characters APRS101 forbids in message text (`|`, `~`, `{`)
/// and line breaks, and cut the text to 67 characters.
pub fn clean_text(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '|' | '~' | '{' | '\r' | '\n')).take(MAX_TEXT).collect()
}

/// One outgoing message line, ending in a single LF.
pub fn message_line(from: &str, to: &str, text: &str, msgid: Option<&str>) -> String {
    let id = msgid.map(|i| format!("{{{i}")).unwrap_or_default();
    format!("{from}>{PATH}::{}:{}{id}\n", addressee(to), clean_text(text))
}

/// Acknowledgement for a received message number.
pub fn ack_line(from: &str, to: &str, msgid: &str) -> String {
    format!("{from}>{PATH}::{}:ack{msgid}\n", addressee(to))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub from: String,
    /// Addressee with padding removed.
    pub to: String,
    pub text: String,
    pub msgid: Option<String>,
}

impl ChatMessage {
    /// `ack`/`rej` replies carry the message number they refer to.
    pub fn reply(&self) -> Option<(bool, &str)> {
        if self.msgid.is_some() {
            return None;
        }
        let (accepted, rest) = if let Some(r) = self.text.strip_prefix("ack") {
            (true, r)
        } else {
            (false, self.text.strip_prefix("rej")?)
        };
        let id = rest.trim();
        (!id.is_empty() && id.len() <= 5 && id.chars().all(|c| c.is_ascii_alphanumeric())).then_some((accepted, id))
    }
}

/// Parse a TNC2 message line: `SRC>DEST,PATH::ADDRESSEE:text{id`.
/// Returns `None` for comments, other packet types and malformed lines.
pub fn parse_message(line: &str) -> Option<ChatMessage> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.starts_with('#') {
        return None;
    }
    let (header, info) = line.split_once(':')?;
    let (from, _path) = header.split_once('>')?;
    let body = info.strip_prefix(':')?;
    // Addressee is nine characters, then `:`. Be lenient with short fields.
    let (to, rest) = match (body.get(..ADDRESSEE_LEN), body.as_bytes().get(ADDRESSEE_LEN)) {
        (Some(to), Some(b':')) => (to, &body[ADDRESSEE_LEN + 1..]),
        _ => body.split_once(':')?,
    };
    let to = to.trim();
    if from.is_empty() || to.is_empty() {
        return None;
    }
    let (text, msgid) = match rest.rfind('{') {
        Some(i) => {
            // `{MM}AA` (reply-ack form) keeps only the number before `}`.
            let raw = &rest[i + 1..];
            let id = raw.split('}').next().unwrap_or("").trim();
            (&rest[..i], (!id.is_empty()).then(|| id.chars().take(5).collect()))
        }
        None => (rest, None),
    };
    Some(ChatMessage { from: from.into(), to: to.into(), text: text.into(), msgid })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AprsEvent {
    /// Write this complete line (it ends with LF).
    Send(String),
    LoggedIn,
    /// The server answered the login with `unverified`, so it will not
    /// accept messages from this client.
    Unverified,
    Message(ChatMessage),
    /// `ack` (true) or `rej` (false) received for one of our message numbers.
    Reply { from: String, msgid: String, accepted: bool },
}

#[derive(Debug)]
pub struct AprsClient {
    login: String,
    pass: u16,
    buf: Vec<u8>,
    login_sent: bool,
    logged_in: bool,
    last_gps: Option<u64>,
    next_msgid: u32,
}

impl AprsClient {
    /// `callsign` is the station call. The login is its `-G` form.
    pub fn new(callsign: &str) -> Self {
        AprsClient {
            login: gateway_call(callsign),
            pass: passcode(callsign),
            buf: Vec::new(),
            login_sent: false,
            logged_in: false,
            last_gps: None,
            next_msgid: 1,
        }
    }

    pub fn login(&self) -> &str {
        &self.login
    }

    pub fn is_logged_in(&self) -> bool {
        self.logged_in
    }

    /// Feed bytes from the socket. Lines may be split across reads, and one
    /// read may hold several lines.
    pub fn on_data(&mut self, data: &[u8]) -> Vec<AprsEvent> {
        self.buf.extend_from_slice(data);
        let mut ev = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw);
            ev.extend(self.on_line(line.trim_end_matches(['\r', '\n'])));
        }
        ev
    }

    fn on_line(&mut self, line: &str) -> Vec<AprsEvent> {
        if let Some(comment) = line.strip_prefix('#') {
            let c = comment.trim();
            if !self.login_sent && c.starts_with("aprsc") {
                self.login_sent = true;
                return vec![AprsEvent::Send(login_line(&self.login, self.pass))];
            }
            if c.starts_with("logresp") {
                let mut words = c.split_whitespace().skip(2);
                match words.next().map(|w| w.trim_end_matches(',')) {
                    Some("verified") => {
                        self.logged_in = true;
                        return vec![AprsEvent::LoggedIn];
                    }
                    Some("unverified") => return vec![AprsEvent::Unverified],
                    _ => {}
                }
            }
            return Vec::new();
        }
        let Some(msg) = parse_message(line) else { return Vec::new() };
        if !msg.to.eq_ignore_ascii_case(&self.login) {
            return Vec::new();
        }
        if let Some((accepted, id)) = msg.reply() {
            return vec![AprsEvent::Reply { from: msg.from.clone(), msgid: id.to_owned(), accepted }];
        }
        let mut ev = Vec::new();
        if let Some(id) = &msg.msgid {
            ev.push(AprsEvent::Send(ack_line(&self.login, &msg.from, id)));
        }
        ev.push(AprsEvent::Message(msg));
        ev
    }

    /// Build a chat line to `to`. With `numbered`, a message number is
    /// added so the recipient acknowledges it. Returns the line and number.
    pub fn send_message(&mut self, to: &str, text: &str, numbered: bool) -> (String, Option<String>) {
        let id = numbered.then(|| {
            let id = self.next_msgid.to_string();
            self.next_msgid = self.next_msgid % 99_999 + 1;
            id
        });
        (message_line(&self.login, to, text, id.as_deref()), id)
    }

    /// Rate gate for D-STAR GPS forwarding. The first packet passes. Later
    /// ones pass only when more than 15 s have elapsed since the last one
    /// forwarded. `packet` is an already validated TNC2 line.
    pub fn forward_gps(&mut self, now: u64, packet: &str) -> Option<String> {
        let packet = packet.trim_end_matches(['\r', '\n']);
        if packet.is_empty() {
            return None;
        }
        if let Some(last) = self.last_gps {
            if now.saturating_sub(last) <= GPS_FORWARD_INTERVAL_MS {
                return None;
            }
        }
        self.last_gps = Some(now);
        Some(format!("{packet}\n"))
    }
}

/// Blocking TCP transport around [`AprsClient`]. `poll` writes any lines
/// the client produces and returns the other events.
pub struct AprsConnection {
    stream: TcpStream,
    pub client: AprsClient,
}

impl AprsConnection {
    pub fn connect(addr: impl ToSocketAddrs, client: AprsClient, timeout: Duration) -> io::Result<Self> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
        for a in addr.to_socket_addrs()? {
            match TcpStream::connect_timeout(&a, timeout) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    return Ok(AprsConnection { stream, client });
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Wait up to `wait` for data, then process what arrived.
    pub fn poll(&mut self, wait: Duration) -> io::Result<Vec<AprsEvent>> {
        self.stream.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        let mut buf = [0u8; 2048];
        let n = match self.stream.read(&mut buf) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "APRS server closed the connection")),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for ev in self.client.on_data(&buf[..n]) {
            match ev {
                AprsEvent::Send(line) => self.stream.write_all(line.as_bytes())?,
                other => out.push(other),
            }
        }
        Ok(out)
    }

    pub fn send_message(&mut self, to: &str, text: &str, numbered: bool) -> io::Result<Option<String>> {
        let (line, id) = self.client.send_message(to, text, numbered);
        self.stream.write_all(line.as_bytes())?;
        Ok(id)
    }

    /// Returns whether the packet passed the rate gate and was sent.
    pub fn forward_gps(&mut self, now: u64, packet: &str) -> io::Result<bool> {
        match self.client.forward_gps(now, packet) {
            Some(line) => self.stream.write_all(line.as_bytes()).map(|_| true),
            None => Ok(false),
        }
    }

    pub fn close(self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn passcode_fixture() {
        assert_eq!(passcode("N0CALL"), 13023);
        assert_eq!(passcode("n0call-9"), 13023);
        assert_eq!(gateway_call("n0call-9"), "N0CALL-G");
    }

    #[test]
    fn login_and_framing() {
        assert_eq!(login_line("N0CALL-G", 13023), format!("user N0CALL-G pass 13023 vers RedDV {}\n", env!("CARGO_PKG_VERSION")));
        assert_eq!(message_line("N0CALL-G", "N1TEST", "Hi|there", None), "N0CALL-G>APRS,TCPIP*,qAC,SIXTH::N1TEST   :Hithere\n");
        assert_eq!(message_line("N0CALL-G", "N1TEST-10X", "x", Some("7")), "N0CALL-G>APRS,TCPIP*,qAC,SIXTH::N1TEST-10:x{7\n");
        assert_eq!(clean_text(&"a".repeat(100)).len(), MAX_TEXT);
    }

    #[test]
    fn parse_messages() {
        let m = parse_message("N1TEST>APTEST,TCPIP*::N0CALL-G :Hello{42}\r\n").unwrap();
        assert_eq!(m, ChatMessage { from: "N1TEST".into(), to: "N0CALL-G".into(), text: "Hello".into(), msgid: Some("42".into()) });
        let m = parse_message("N1TEST>APRS::N0CALL-G :Hi{MM}AA").unwrap();
        assert_eq!(m.msgid.as_deref(), Some("MM"));
        let m = parse_message("N1TEST>APRS::N0CALL-G :ack42").unwrap();
        assert_eq!(m.reply(), Some((true, "42")));
        let m = parse_message("N1TEST>APRS::N0CALL:plain: text").unwrap();
        assert_eq!((m.to.as_str(), m.text.as_str(), m.msgid), ("N0CALL", "plain: text", None));
        assert!(parse_message("# aprsc 2.1").is_none());
        assert!(parse_message("N1TEST>APRS:!4903.50N/07201.75W-").is_none());
        assert!(parse_message("garbage").is_none());
    }

    #[test]
    fn auto_ack_fixture() {
        let mut c = AprsClient::new("N0CALL");
        let ev = c.on_data(b"# aprsc 2.1.14-gb0f7a2c\r\n");
        assert_eq!(ev, vec![AprsEvent::Send(login_line("N0CALL-G", 13023))]);
        assert_eq!(c.on_data(b"# logresp N0CALL-G verified, server T2TEST\r\n"), vec![AprsEvent::LoggedIn]);
        assert!(c.is_logged_in());
        let ev = c.on_data(b"N1TEST>APTEST,TCPIP*::N0CALL-G :Hello{42}\n");
        assert_eq!(ev[0], AprsEvent::Send("N0CALL-G>APRS,TCPIP*,qAC,SIXTH::N1TEST   :ack42\n".into()));
        assert!(matches!(&ev[1], AprsEvent::Message(m) if m.text == "Hello"));
    }

    #[test]
    fn reassembly_and_filtering() {
        let mut c = AprsClient::new("N0CALL");
        assert!(c.on_data(b"# aprs").is_empty());
        assert_eq!(c.on_data(b"c 2.1\n").len(), 1);
        // A later comment does not send a second login.
        assert!(c.on_data(b"# aprsc keepalive\n").is_empty());
        assert_eq!(c.on_data(b"# logresp N0CALL-G unverified, server X\n"), vec![AprsEvent::Unverified]);
        // Split message, then two lines in one read, one for another station.
        assert!(c.on_data(b"N1TEST>APRS::N0CALL-G :pa").is_empty());
        let ev = c.on_data(b"rt one\nN1TEST>APRS::OTHER    :x{1}\nN1TEST>APRS::N0CALL-G :rej3\n");
        assert_eq!(
            ev,
            vec![
                AprsEvent::Message(ChatMessage { from: "N1TEST".into(), to: "N0CALL-G".into(), text: "part one".into(), msgid: None }),
                AprsEvent::Reply { from: "N1TEST".into(), msgid: "3".into(), accepted: false },
            ]
        );
        let (line, id) = c.send_message("N1TEST", "hi", true);
        assert_eq!(id.as_deref(), Some("1"));
        assert!(line.ends_with(":hi{1\n"));
    }

    #[test]
    fn gps_rate_gate() {
        let mut c = AprsClient::new("N0CALL");
        assert_eq!(c.forward_gps(1_000, "N0CALL>API:!pos\r\n"), Some("N0CALL>API:!pos\n".into()));
        assert_eq!(c.forward_gps(2_000, "N0CALL>API:!pos"), None);
        assert_eq!(c.forward_gps(16_000, "N0CALL>API:!pos"), None);
        assert!(c.forward_gps(16_001, "N0CALL>API:!pos").is_some());
    }

    #[test]
    fn tcp_wrapper_against_localhost_fixture() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            s.write_all(b"# aprsc 2.1.14\r\n").unwrap();
            let mut login = String::new();
            r.read_line(&mut login).unwrap();
            s.write_all(b"# logresp N0CALL-G verified, server T2TEST\r\nN1TEST>APTEST,TCPIP*::N0CA").unwrap();
            s.flush().unwrap();
            thread::sleep(Duration::from_millis(50));
            s.write_all(b"LL-G :Hello{42}\n").unwrap();
            let mut lines = Vec::new();
            for _ in 0..3 {
                let mut l = String::new();
                r.read_line(&mut l).unwrap();
                lines.push(l);
            }
            (login, lines)
        });

        let mut conn = AprsConnection::connect(addr, AprsClient::new("N0CALL"), Duration::from_secs(2)).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            events.extend(conn.poll(Duration::from_millis(50)).unwrap());
            if events.iter().any(|e| matches!(e, AprsEvent::Message(_))) {
                break;
            }
        }
        assert!(events.contains(&AprsEvent::LoggedIn));
        assert!(events.iter().any(|e| matches!(e, AprsEvent::Message(m) if m.text == "Hello" && m.msgid.as_deref() == Some("42"))));
        conn.send_message("N1TEST", "73", false).unwrap();
        assert!(conn.forward_gps(0, "N0CALL>API:!pos").unwrap());
        assert!(!conn.forward_gps(1, "N0CALL>API:!pos").unwrap());
        let (login, lines) = server.join().unwrap();
        conn.close();
        assert_eq!(login, login_line("N0CALL-G", 13023));
        assert_eq!(
            lines,
            vec![
                "N0CALL-G>APRS,TCPIP*,qAC,SIXTH::N1TEST   :ack42\n".to_string(),
                "N0CALL-G>APRS,TCPIP*,qAC,SIXTH::N1TEST   :73\n".to_string(),
                "N0CALL>API:!pos\n".to_string(),
            ]
        );
    }
}
