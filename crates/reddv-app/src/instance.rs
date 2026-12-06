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

//! One RedDV per data folder, unless the operator asks for another.
//!
//! The running RedDV holds an exclusive lock on `reddv.lock` in the data
//! folder (the operating system releases it when the process ends, however
//! it ends) and listens on a loopback TCP port, written with its process ID
//! to `reddv.instance`. A second start finds the lock taken and asks the
//! operator: switch to the running RedDV (it is asked over that port to show
//! its window), start another one anyway, or cancel. `--data` (the Data
//! manager on its own) and `--install-cert` are not checked: they are meant
//! to run beside the station.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const LOCK: &str = "reddv.lock";
const INFO: &str = "reddv.instance";
/// What a second start sends to ask for the window.
const SHOW: &str = "reddv-show";

/// This RedDV is the one running for its data folder.
pub struct Claim {
    _lock: File,
    listener: TcpListener,
}

/// The RedDV already running for the data folder.
pub struct Running {
    pid: u32,
    port: Option<u16>,
}

pub enum Check {
    First(Claim),
    Running(Running),
    /// The lock could not be made (read-only folder and the like): run without it.
    Unknown,
}

pub fn check(dir: &Path) -> Check {
    let _ = std::fs::create_dir_all(dir);
    let Ok(lock) = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(LOCK)) else { return Check::Unknown };
    match lock.try_lock() {
        Ok(()) => {
            let Ok(listener) = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))) else { return Check::Unknown };
            let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
            let _ = std::fs::write(dir.join(INFO), format!("{} {port}\n", std::process::id()));
            Check::First(Claim { _lock: lock, listener })
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let info = std::fs::read_to_string(dir.join(INFO)).unwrap_or_default();
            let mut it = info.split_whitespace();
            let pid = it.next().and_then(|p| p.parse().ok()).unwrap_or(0);
            let port = it.next().and_then(|p| p.parse().ok()).filter(|&p| p != 0);
            Check::Running(Running { pid, port })
        }
        Err(_) => Check::Unknown,
    }
}

impl Claim {
    /// Answer later starts: show and focus the main window when asked.
    pub fn serve(self, handle: AppHandle) {
        let _ = std::thread::Builder::new().name("reddv-instance".into()).spawn(move || {
            let _lock = self._lock;
            for stream in self.listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_ok() && line.trim() == SHOW {
                    if let Some(w) = handle.get_webview_window("main") {
                        let _ = w.unminimize();
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
            }
        });
    }
}

impl Running {
    /// Ask the running RedDV to bring its window to the front. False when it
    /// could not be reached.
    pub fn show(&self) -> bool {
        allow_foreground(self.pid);
        let Some(port) = self.port else { return false };
        match TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(2)) {
            Ok(mut s) => s.write_all(format!("{SHOW}\n").as_bytes()).is_ok(),
            Err(_) => false,
        }
    }
}

/// Windows lets only the process the operator just used bring a window to
/// the front: hand that right to the running RedDV.
fn allow_foreground(pid: u32) {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn AllowSetForegroundWindow(process_id: u32) -> i32;
        }
        if pid != 0 {
            unsafe {
                AllowSetForegroundWindow(pid);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = pid;
}

pub enum Choice {
    Switch,
    Another,
    Cancel,
}

/// The argument that makes RedDV only ask the question and exit with the answer.
pub const ASK_ARG: &str = "--reddv-ask-instance";

/// Ask what to do about the RedDV already running. On Windows the question is
/// a native task dialog asked here (this process keeps the right to bring the
/// other window forward). Elsewhere the GTK dialog would keep GTK's main
/// context, which RedDV's own window then cannot have, so a short-lived copy
/// of RedDV asks it ([`ASK_ARG`]) and answers with its exit code.
pub fn ask() -> Choice {
    if cfg!(windows) {
        return ask_here();
    }
    let status = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(ASK_ARG).status());
    match status.ok().and_then(|s| s.code()) {
        Some(0) => Choice::Switch,
        Some(1) => Choice::Another,
        _ => Choice::Cancel,
    }
}

/// [`ASK_ARG`]: ask, and exit with 0 (switch), 1 (start another) or 2 (cancel).
pub fn ask_and_exit() -> ! {
    std::process::exit(match ask_here() {
        Choice::Switch => 0,
        Choice::Another => 1,
        Choice::Cancel => 2,
    })
}

fn ask_here() -> Choice {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    const SWITCH: &str = "Switch to RedDV";
    const ANOTHER: &str = "Start another";
    let r = MessageDialog::new()
        .set_level(MessageLevel::Info)
        .set_title("RedDV is already running")
        .set_description(
            "RedDV is already running on this PC (it may be minimised).\n\n\
             Switch to it, or start a second RedDV only if you really need one: both use the same \
             settings, lists and call log, and a second one cannot use the network ports, the \
             remote access port or a serial device the first one already has.",
        )
        .set_buttons(MessageButtons::YesNoCancelCustom(SWITCH.into(), ANOTHER.into(), "Cancel".into()))
        .show();
    match r {
        MessageDialogResult::Custom(s) if s == SWITCH => Choice::Switch,
        MessageDialogResult::Custom(s) if s == ANOTHER => Choice::Another,
        MessageDialogResult::Yes => Choice::Switch,
        MessageDialogResult::No => Choice::Another,
        _ => Choice::Cancel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_check_finds_the_first_and_reaches_it() {
        let dir = std::env::temp_dir().join(format!("reddv-instance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Check::First(claim) = check(&dir) else { panic!("first") };
        let Check::Running(r) = check(&dir) else { panic!("second should find the first") };
        assert_eq!(r.pid, std::process::id());
        // The running one receives the request.
        let listener = claim.listener.try_clone().unwrap();
        let t = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line).unwrap();
            line
        });
        assert!(r.show());
        assert_eq!(t.join().unwrap().trim(), SHOW);
        // When it ends, the lock is free again.
        drop(claim);
        assert!(matches!(check(&dir), Check::First(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
