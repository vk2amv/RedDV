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

//! Real network transports: non-blocking UDP sockets behind the session's
//! transport traits.
//!
//! Host names are resolved on a worker thread so a slow resolver never
//! stalls the session tick. Packets sent before the address is known are
//! queued (a few seconds' worth) and flushed once the socket is ready;
//! protocol timers handle a host that never resolves.

use crate::transport::{DatagramPort, DevicePort};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};

const MAX_QUEUED: usize = 64;

/// Resolve `host:port`, preferring IPv4. Blocking.
/// `host` with an IPv4 address to use when its name does not resolve
/// (the RedDV lists give both; list format, *Every list*). [`Udp::open`]
/// reads the pair; a plain host or IP is returned unchanged.
pub fn with_fallback(host: &str, ipv4: Option<&str>) -> String {
    match ipv4.map(str::trim) {
        Some(ip) if !ip.is_empty() && ip != host && host.parse::<IpAddr>().is_err() => format!("{host}|{ip}"),
        _ => host.to_owned(),
    }
}

pub fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("Cannot resolve {host}: {e}"))?
        .collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or(addrs.first())
        .copied()
        .ok_or_else(|| format!("No address for {host}"))
}

fn bind(peer: SocketAddr) -> Result<UdpSocket, String> {
    let local: SocketAddr = if peer.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }.parse().unwrap();
    let s = UdpSocket::bind(local).map_err(|e| format!("Cannot open a UDP socket: {e}"))?;
    s.connect(peer).map_err(|e| format!("Cannot reach {peer}: {e}"))?;
    s.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(s)
}

enum State {
    Resolving(Vec<Vec<u8>>),
    Ready { socket: UdpSocket, peer: SocketAddr },
    Failed(String),
}

/// A connected, non-blocking UDP socket.
pub struct Udp {
    state: Arc<Mutex<State>>,
    label: String,
}

impl Udp {
    /// Open a socket to `host:port`. IP literals connect immediately; names
    /// resolve in the background. `name|ip` (see [`with_fallback`]) uses the
    /// IP when the name does not resolve.
    pub fn open(host: &str, port: u16) -> Result<Udp, String> {
        let (host, fallback) = match host.split_once('|') {
            Some((h, ip)) => (h, ip.trim().parse::<IpAddr>().ok()),
            None => (host, None),
        };
        let label = format!("udp://{host}:{port}");
        if let Ok(ip) = host.parse::<IpAddr>() {
            let peer = SocketAddr::new(ip, port);
            let socket = bind(peer)?;
            return Ok(Udp { state: Arc::new(Mutex::new(State::Ready { socket, peer })), label });
        }
        let state = Arc::new(Mutex::new(State::Resolving(Vec::new())));
        let shared = state.clone();
        let host = host.to_owned();
        std::thread::Builder::new()
            .name("reddv-resolve".into())
            .spawn(move || {
                let peer = resolve(&host, port).or_else(|e| fallback.map(|ip| SocketAddr::new(ip, port)).ok_or(e));
                let next = match peer.and_then(|peer| Ok((bind(peer)?, peer))) {
                    Ok((socket, peer)) => State::Ready { socket, peer },
                    Err(e) => State::Failed(e),
                };
                let mut st = shared.lock().unwrap();
                if let (State::Resolving(queue), State::Ready { socket, .. }) = (&*st, &next) {
                    for p in queue {
                        let _ = socket.send(p);
                    }
                }
                *st = next;
            })
            .map_err(|e| e.to_string())?;
        Ok(Udp { state, label })
    }

    pub fn send(&self, data: &[u8]) {
        match &mut *self.state.lock().unwrap() {
            // UDP send errors (e.g. ICMP unreachable reported late) are transient;
            // liveness timers in the protocol layer handle a dead peer.
            State::Ready { socket, .. } => {
                let _ = socket.send(data);
            }
            State::Resolving(q) if q.len() < MAX_QUEUED => q.push(data.to_vec()),
            _ => {}
        }
    }

    pub fn recv_all(&self) -> Vec<Vec<u8>> {
        let st = self.state.lock().unwrap();
        let State::Ready { socket, .. } = &*st else { return Vec::new() };
        let mut out = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            match socket.recv(&mut buf) {
                Ok(n) => out.push(buf[..n].to_vec()),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // ConnectionRefused etc.: keep polling; the peer may come back.
                Err(_) => break,
            }
        }
        out
    }

    pub fn reopen(&mut self) {
        let mut st = self.state.lock().unwrap();
        if let State::Ready { socket, peer } = &mut *st {
            if let Ok(s) = bind(*peer) {
                *socket = s;
            }
        }
    }

    /// Resolution or socket error, if the host could not be reached.
    pub fn error(&self) -> Option<String> {
        match &*self.state.lock().unwrap() {
            State::Failed(e) => Some(e.clone()),
            _ => None,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

/// AMBEserver (UDP) presented as a byte-stream device.
pub struct AmbeServerPort(pub Udp);

impl DevicePort for AmbeServerPort {
    fn write(&mut self, _now: u64, data: &[u8]) {
        self.0.send(data);
    }
    fn read(&mut self, _now: u64) -> Vec<u8> {
        self.0.recv_all().concat()
    }
    fn endpoint(&self) -> String {
        self.0.label().to_owned()
    }
}

/// UDP datagram port to a network master or reflector.
pub struct UdpPort(pub Udp);

impl DatagramPort for UdpPort {
    fn send(&mut self, _now: u64, data: &[u8]) {
        self.0.send(data);
    }
    fn recv(&mut self, _now: u64) -> Vec<Vec<u8>> {
        self.0.recv_all()
    }
    fn reopen(&mut self, _now: u64) {
        self.0.reopen();
    }
    fn endpoint(&self) -> String {
        match self.0.error() {
            Some(e) => format!("{} ({e})", self.0.label()),
            None => self.0.label().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn loopback_round_trip() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let mut p = UdpPort(Udp::open("127.0.0.1", port).unwrap());
        p.send(0, b"RPTL0012D687");
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"RPTL0012D687");
        server.send_to(b"MSTACK", from).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(p.recv(0), vec![b"MSTACK".to_vec()]);
        assert!(p.recv(0).is_empty());
    }

    #[test]
    fn names_resolve_in_the_background_and_flush_the_queue() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let port = server.local_addr().unwrap().port();
        let u = Udp::open("localhost", port).unwrap();
        u.send(b"queued");
        let mut buf = [0u8; 16];
        let (n, _) = server.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"queued");
    }

    #[test]
    fn unresolvable_host_reports_an_error() {
        let u = Udp::open("no-such-host.invalid", 9).unwrap();
        for _ in 0..100 {
            if u.error().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no resolution error reported");
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;

    #[test]
    fn a_name_that_does_not_resolve_uses_its_ipv4_address() {
        assert_eq!(with_fallback("ysf.example", Some("192.0.2.1")), "ysf.example|192.0.2.1");
        assert_eq!(with_fallback("192.0.2.1", Some("192.0.2.1")), "192.0.2.1");
        assert_eq!(with_fallback("ysf.example", None), "ysf.example");
        // `.invalid` never resolves (RFC 6761): the fallback address is used.
        let u = Udp::open("nothing.invalid|127.0.0.1", 9).unwrap();
        let ready = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            matches!(&*u.state.lock().unwrap(), State::Ready { peer, .. } if peer.ip().is_loopback())
        });
        assert!(ready);
        assert_eq!(u.label, "udp://nothing.invalid:9");
    }
}
