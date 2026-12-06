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

//! Who may connect to the monitor: networks as `address/prefix`, IPv4 and
//! IPv6 alike. This PC (loopback) is always allowed.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// An IPv4 or IPv6 network, e.g. `192.168.1.0/24` or `fd00::/8`. A plain
/// address is a single host (`/32` or `/128`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    /// The network `addr/prefix` (host bits cleared).
    pub fn new(addr: IpAddr, prefix: u8) -> IpNet {
        let addr = canonical(addr);
        match addr {
            IpAddr::V4(a) => {
                let prefix = prefix.min(32);
                let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
                IpNet { addr: IpAddr::V4((u32::from(a) & mask).into()), prefix }
            }
            IpAddr::V6(a) => {
                let prefix = prefix.min(128);
                let mask = if prefix == 0 { 0 } else { u128::MAX << (128 - prefix) };
                IpNet { addr: IpAddr::V6((u128::from(a) & mask).into()), prefix }
            }
        }
    }

    /// The network an interface address with this netmask belongs to.
    pub fn from_netmask(addr: IpAddr, mask: IpAddr) -> IpNet {
        let bits = match mask {
            IpAddr::V4(m) => u32::from(m).count_ones() as u8,
            IpAddr::V6(m) => u128::from(m).count_ones() as u8,
        };
        IpNet::new(addr, bits)
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, canonical(ip)) {
            (IpAddr::V4(n), IpAddr::V4(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - self.prefix) };
                u32::from(n) & mask == u32::from(a) & mask
            }
            (IpAddr::V6(n), IpAddr::V6(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - self.prefix) };
                u128::from(n) & mask == u128::from(a) & mask
            }
            _ => false,
        }
    }

    /// The private (non-internet) ranges: RFC 1918, carrier-grade NAT (used
    /// by VPNs such as Tailscale), link-local, IPv6 unique-local and link-local.
    pub fn private_ranges() -> Vec<IpNet> {
        ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10", "169.254.0.0/16", "fc00::/7", "fe80::/10"]
            .iter()
            .map(|s| s.parse().expect("built-in range"))
            .collect()
    }
}

impl FromStr for IpNet {
    type Err = String;
    fn from_str(s: &str) -> Result<IpNet, String> {
        let s = s.trim();
        let bad = || format!("{s} is not an IP address or network (e.g. 192.168.1.20, 192.168.1.0/24 or fd00::/8)");
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.trim().trim_start_matches('[').trim_end_matches(']').parse().map_err(|_| bad())?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            Some(p) => p.trim().parse::<u8>().ok().filter(|p| *p <= max).ok_or_else(bad)?,
            None => max,
        };
        Ok(IpNet::new(addr, prefix))
    }
}

impl fmt::Display for IpNet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// An IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) as the IPv4 address it is.
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

/// Parse a list of addresses and networks separated by commas, spaces or new lines.
pub fn parse_list(text: &str) -> Result<Vec<IpNet>, String> {
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()).map(str::parse).collect()
}

/// The connection rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Listen on loopback only.
    ThisPc,
    /// Listen everywhere; accept loopback and these networks.
    Networks(Vec<IpNet>),
    /// Listen everywhere; accept anyone.
    Anywhere,
}

impl Access {
    pub fn allows(&self, ip: IpAddr) -> bool {
        let ip = canonical(ip);
        ip.is_loopback()
            || match self {
                Access::ThisPc => false,
                Access::Networks(nets) => nets.iter().any(|n| n.contains(ip)),
                Access::Anywhere => true,
            }
    }

    /// Listening on loopback only.
    pub fn local_only(&self) -> bool {
        matches!(self, Access::ThisPc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn networks_match_v4_v6_and_mapped_addresses() {
        let n: IpNet = "192.168.1.0/24".parse().unwrap();
        assert!(n.contains(ip("192.168.1.77")) && !n.contains(ip("192.168.2.1")));
        assert!(n.contains(ip("::ffff:192.168.1.5")), "IPv4-mapped IPv6");
        let n6: IpNet = "2001:db8:1::/48".parse().unwrap();
        assert!(n6.contains(ip("2001:db8:1:ff::9")) && !n6.contains(ip("2001:db8:2::1")));
        assert!(!n6.contains(ip("192.168.1.1")));
        let host: IpNet = "10.1.2.3".parse().unwrap();
        assert_eq!(host.to_string(), "10.1.2.3/32");
        assert!(host.contains(ip("10.1.2.3")) && !host.contains(ip("10.1.2.4")));
        assert!("[fe80::1]/64".parse::<IpNet>().is_ok());
        assert!("10.0.0.0/33".parse::<IpNet>().is_err() && "nonsense".parse::<IpNet>().is_err());
        assert_eq!(IpNet::from_netmask(ip("192.168.1.20"), ip("255.255.255.0")), "192.168.1.0/24".parse().unwrap());
        assert_eq!(parse_list("10.0.0.1, 192.168.0.0/16\nfd00::/8").unwrap().len(), 3);
        assert!(parse_list("10.0.0.1, bad").is_err());
    }

    #[test]
    fn rules() {
        let private = Access::Networks(IpNet::private_ranges());
        for a in ["10.9.8.7", "172.20.1.1", "192.168.50.2", "100.101.1.1", "fd12::1", "fe80::1", "127.0.0.1", "::1"] {
            assert!(private.allows(ip(a)), "{a}");
        }
        for a in ["8.8.8.8", "172.32.0.1", "2001:4860::8888"] {
            assert!(!private.allows(ip(a)), "{a}");
        }
        assert!(Access::ThisPc.allows(ip("::1")) && !Access::ThisPc.allows(ip("192.168.1.2")));
        assert!(Access::Anywhere.allows(ip("8.8.8.8")));
    }
}
