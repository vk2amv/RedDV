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

//! COM-port transport for AMBE vocoders and radio modems.

use crate::transport::DevicePort;
use std::io::{Read, Write};
use std::time::Duration;

/// Control-line setup applied before the port is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineSetup {
    /// Ordinary AMBE branch: DTR on, RTS off.
    Ambe,
    /// Radio modem: RTS cleared; DTR as configured (inverted when `invert_dtr`).
    Radio { invert_dtr: bool },
}

pub struct Serial {
    port: Box<dyn serialport::SerialPort>,
    label: String,
}

impl Serial {
    /// Open `name` at `baud`, 8N1, no flow control.
    pub fn open(name: &str, baud: u32, lines: LineSetup) -> Result<Serial, String> {
        let mut port = serialport::new(name, baud)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(Duration::from_millis(1))
            .open()
            .map_err(|e| format!("Cannot open {name}: {e}"))?;
        let (dtr, rts) = match lines {
            LineSetup::Ambe => (true, false),
            LineSetup::Radio { invert_dtr } => (invert_dtr, false),
        };
        // Some USB-serial adapters and pseudo-terminals reject line control; that is not fatal.
        let _ = port.write_data_terminal_ready(dtr);
        let _ = port.write_request_to_send(rts);
        Ok(Serial { port, label: format!("{name} @ {baud}") })
    }

    /// Available port names on this system.
    pub fn list() -> Vec<String> {
        Self::ports().into_iter().map(|p| p.name).collect()
    }

    /// Available ports with a description where the system gives one
    /// (USB adapters report their product and maker), sorted by number.
    pub fn ports() -> Vec<PortInfo> {
        let mut v: Vec<PortInfo> = serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let description = match p.port_type {
                    serialport::SerialPortType::UsbPort(u) => {
                        [u.product, u.manufacturer].into_iter().flatten().collect::<Vec<_>>().join(" · ")
                    }
                    serialport::SerialPortType::BluetoothPort => "Bluetooth".into(),
                    _ => String::new(),
                };
                PortInfo { name: p.port_name, description }
            })
            .collect();
        // COM2 before COM10.
        v.sort_by_key(|p| {
            let digits: String = p.name.chars().filter(char::is_ascii_digit).collect();
            (p.name.trim_end_matches(|c: char| c.is_ascii_digit()).to_owned(), digits.parse::<u32>().unwrap_or(0))
        });
        v
    }
}

/// A serial port the system reports.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PortInfo {
    pub name: String,
    pub description: String,
}

impl DevicePort for Serial {
    fn write(&mut self, _now: u64, data: &[u8]) {
        let _ = self.port.write_all(data);
        let _ = self.port.flush();
    }
    fn read(&mut self, _now: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let waiting = self.port.bytes_to_read().unwrap_or(0);
            if waiting == 0 {
                break;
            }
            match self.port.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        out
    }
    fn endpoint(&self) -> String {
        self.label.clone()
    }
}
