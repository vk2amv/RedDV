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

//! Vocoder plugins (docs/PLUGIN-PROTOCOL.md): framing, manifests, the
//! process link and the per-plugin client.
//!
//! A plugin is a separate program that speaks the protocol on its stdin and
//! stdout. [`Plugin`] drives one plugin: handshake, channels, pipelined
//! encode/decode requests, timeouts and restarts. [`PluginManager`] holds
//! every installed plugin and answers "who can vocode codec X".

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

pub const PROTOCOL_VERSION: u16 = 1;
pub const MANIFEST_FILE: &str = "reddv-plugin.json";
/// Largest payload accepted in either direction.
pub const MAX_PAYLOAD: usize = 65_536;
const HEADER_LEN: usize = 8;

pub const HANDSHAKE_TIMEOUT_MS: u64 = 5_000;
pub const REPLY_TIMEOUT_MS: u64 = 1_000;
pub const MAX_TIMEOUTS: u32 = 3;
pub const PING_INTERVAL_MS: u64 = 5_000;
/// Most requests outstanding on one channel.
pub const PIPELINE_DEPTH: usize = 8;
const LOG_LINES: usize = 100;

// Message types.
pub const HELLO: u8 = 0x01;
pub const HELLO_ACK: u8 = 0x81;
pub const OPEN: u8 = 0x02;
pub const OPENED: u8 = 0x82;
pub const CLOSE: u8 = 0x03;
pub const CLOSED: u8 = 0x83;
pub const RESET: u8 = 0x04;
pub const RESET_DONE: u8 = 0x84;
pub const ENCODE: u8 = 0x10;
pub const ENCODED: u8 = 0x90;
pub const DECODE: u8 = 0x11;
pub const DECODED: u8 = 0x91;
pub const PING: u8 = 0x20;
pub const PONG: u8 = 0xA0;
pub const SHUTDOWN: u8 = 0x0F;
pub const LOG: u8 = 0x30;
pub const ERROR: u8 = 0x7F;

// ------------------------------------------------------------------ codecs

/// A codec RedDV knows how to use (docs/PLUGIN-PROTOCOL.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub modes: &'static str,
    pub frame_bytes: usize,
    pub frame_ms: u32,
}

pub const CODECS: [CodecInfo; 6] = [
    CodecInfo { id: "ambe-dstar", label: "AMBE (D-STAR)", modes: "D-STAR", frame_bytes: 9, frame_ms: 20 },
    CodecInfo { id: "ambe2-dmr", label: "AMBE+2 with FEC (DMR)", modes: "DMR", frame_bytes: 9, frame_ms: 20 },
    CodecInfo { id: "ambe2-2450", label: "AMBE+2 2450 (Fusion, NXDN)", modes: "Fusion, NXDN", frame_bytes: 7, frame_ms: 20 },
    CodecInfo { id: "imbe-p25", label: "IMBE (P25, Fusion VW)", modes: "P25, Fusion VW", frame_bytes: 11, frame_ms: 20 },
    CodecInfo { id: "codec2-3200", label: "Codec2 3200 (M17)", modes: "M17", frame_bytes: 8, frame_ms: 20 },
    CodecInfo { id: "codec2-1600", label: "Codec2 1600 (M17 voice+data)", modes: "M17", frame_bytes: 8, frame_ms: 40 },
];

/// The codec family a station panel shows: "AMBE", "AMBE+2", "IMBE" or "Codec2".
pub fn codec_family(id: &str) -> &'static str {
    match id {
        "ambe-dstar" => "AMBE",
        "ambe2-dmr" | "ambe2-2450" => "AMBE+2",
        "imbe-p25" => "IMBE",
        _ if id.starts_with("codec2") => "Codec2",
        _ => "",
    }
}

pub fn codec_info(id: &str) -> Option<&'static CodecInfo> {
    CODECS.iter().find(|c| c.id == id)
}

/// Codec used by a RedDV mode.
pub fn codec_for_mode(mode: crate::model::Mode) -> &'static str {
    use crate::model::Mode::*;
    match mode {
        DStar => "ambe-dstar",
        Dmr => "ambe2-dmr",
        Fusion | Nxdn => "ambe2-2450",
        P25 => "imbe-p25",
        M17 => "codec2-3200",
        // No vocoder: no plugin offers this name.
        Analog => "pcm",
    }
}

// ------------------------------------------------------------------ framing

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub flags: u8,
    pub channel: u16,
    pub seq: u32,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(kind: u8, channel: u16, seq: u32, payload: Vec<u8>) -> Frame {
        Frame { kind, flags: 0, channel, seq, payload }
    }
    pub fn json(kind: u8, channel: u16, seq: u32, v: &Value) -> Frame {
        Frame::new(kind, channel, seq, v.to_string().into_bytes())
    }
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + HEADER_LEN + self.payload.len());
        out.extend_from_slice(&((HEADER_LEN + self.payload.len()) as u32).to_le_bytes());
        out.push(self.kind);
        out.push(self.flags);
        out.extend_from_slice(&self.channel.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }
    pub fn json_payload(&self) -> Option<Value> {
        serde_json::from_slice(&self.payload).ok()
    }
}

/// Reassembles frames from a byte stream.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    /// Append bytes and return every complete frame. An impossible length is
    /// a protocol error: the stream can't be resynchronised.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<Frame>, String> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if self.buf.len() < 4 {
                break;
            }
            let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
            if !(HEADER_LEN..=HEADER_LEN + MAX_PAYLOAD).contains(&len) {
                return Err(format!("bad frame length {len}"));
            }
            if self.buf.len() < 4 + len {
                break;
            }
            let b = &self.buf[4..4 + len];
            out.push(Frame {
                kind: b[0],
                flags: b[1],
                channel: u16::from_le_bytes([b[2], b[3]]),
                seq: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                payload: b[HEADER_LEN..].to_vec(),
            });
            self.buf.drain(..4 + len);
        }
        Ok(out)
    }
}

pub fn pcm_to_bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// PCM of one or more 20 ms blocks (a 40 ms codec decodes to two).
pub fn bytes_to_pcm_blocks(b: &[u8]) -> Option<Vec<[i16; 160]>> {
    if b.is_empty() || !b.len().is_multiple_of(320) {
        return None;
    }
    b.chunks_exact(320).map(bytes_to_pcm).collect()
}

pub fn bytes_to_pcm(b: &[u8]) -> Option<[i16; 160]> {
    if b.len() != 320 {
        return None;
    }
    let mut out = [0i16; 160];
    for (i, c) in b.chunks_exact(2).enumerate() {
        out[i] = i16::from_le_bytes([c[0], c[1]]);
    }
    Some(out)
}

// ------------------------------------------------------------------ manifest

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    pub manifest: u32,
    pub id: String,
    pub name: String,
    pub exec: String,
    #[serde(default)]
    pub exec_windows: Option<String>,
    #[serde(default)]
    pub exec_linux: Option<String>,
    #[serde(default)]
    pub exec_macos: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let m: Manifest = serde_json::from_str(text).map_err(|e| format!("invalid manifest: {e}"))?;
        if m.manifest != 1 {
            return Err(format!("manifest version {} is not supported", m.manifest));
        }
        let id_ok = !m.id.is_empty()
            && m.id.len() <= 32
            && m.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return Err(format!("invalid plugin id {:?}", m.id));
        }
        Ok(m)
    }

    /// Executable for this platform.
    pub fn exec_for_platform(&self) -> &str {
        let o = if cfg!(windows) {
            &self.exec_windows
        } else if cfg!(target_os = "macos") {
            &self.exec_macos
        } else {
            &self.exec_linux
        };
        o.as_deref().unwrap_or(&self.exec)
    }
}

/// A manifest found on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub manifest: Manifest,
    pub dir: PathBuf,
}

impl Installed {
    pub fn exec_path(&self) -> PathBuf {
        let e = Path::new(self.manifest.exec_for_platform());
        if e.is_absolute() {
            e.to_path_buf()
        } else {
            self.dir.join(e)
        }
    }
}

pub fn load_manifest(path: &Path) -> Result<Installed, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let manifest = Manifest::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Installed { manifest, dir: path.parent().unwrap_or(Path::new(".")).to_path_buf() })
}

/// Every `plugins/*/reddv-plugin.json`, plus extra manifest paths. Returns
/// the plugins and the problems found (bad manifests, duplicate ids).
fn manifests_in(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path().join(MANIFEST_FILE)).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

/// Find plugins in the user's folder, then the system-wide folder beside the
/// executable, then manifests added by path. A plugin id in the user's folder
/// overrides the same id in the system folder, so one user can run their own
/// build. Any other repeated id is reported and ignored.
pub fn discover(plugins_dir: &Path, system_dir: Option<&Path>, extra: &[PathBuf]) -> (Vec<Installed>, Vec<String>) {
    let user = manifests_in(plugins_dir);
    let user_count = user.len();
    let mut paths = user;
    if let Some(sys) = system_dir.filter(|s| *s != plugins_dir) {
        paths.extend(manifests_in(sys));
    }
    let system_end = paths.len();
    paths.extend(extra.iter().cloned());
    let mut found: Vec<Installed> = Vec::new();
    let mut from_user: Vec<String> = Vec::new();
    let mut problems = Vec::new();
    for (n, p) in paths.into_iter().enumerate() {
        match load_manifest(&p) {
            Ok(i) if found.iter().any(|f| f.manifest.id == i.manifest.id) => {
                let overridden = n >= user_count && n < system_end && from_user.contains(&i.manifest.id);
                if !overridden {
                    problems.push(format!("{}: duplicate plugin id {}; ignored", p.display(), i.manifest.id))
                }
            }
            Ok(i) => {
                if n < user_count {
                    from_user.push(i.manifest.id.clone());
                }
                found.push(i)
            }
            Err(e) => problems.push(e),
        }
    }
    (found, problems)
}

// ------------------------------------------------------------------ link

/// Byte pipe to a running plugin.
pub trait PluginLink: Send {
    fn send(&mut self, data: &[u8]) -> Result<(), String>;
    /// Bytes received since the last call.
    fn recv(&mut self) -> Vec<u8>;
    /// Lines the plugin wrote to stderr since the last call.
    fn stderr_lines(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Exit description once the plugin has stopped.
    fn exited(&mut self) -> Option<String>;
    /// Stop the plugin (after SHUTDOWN, or at once).
    fn kill(&mut self);
}

/// Starts plugin processes; tests replace it with in-process fakes.
pub type Spawner = Box<dyn Fn(&Installed) -> Result<Box<dyn PluginLink>, String> + Send>;

pub fn process_spawner() -> Spawner {
    Box::new(|i: &Installed| ProcessLink::spawn(i).map(|l| Box::new(l) as Box<dyn PluginLink>))
}

/// A plugin running as a child process.
pub struct ProcessLink {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    out_rx: std::sync::mpsc::Receiver<Vec<u8>>,
    err_rx: std::sync::mpsc::Receiver<String>,
}

impl ProcessLink {
    pub fn spawn(i: &Installed) -> Result<ProcessLink, String> {
        use std::io::{BufRead, Read};
        use std::process::{Command, Stdio};
        let exe = i.exec_path();
        let mut cmd = Command::new(&exe);
        cmd.arg("--reddv-plugin")
            .args(&i.manifest.args)
            .current_dir(&i.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
        let mut stdout = child.stdout.take().ok_or("no stdout")?;
        let stderr = child.stderr.take().ok_or("no stderr")?;
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let (err_tx, err_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name(format!("plugin-{}-out", i.manifest.id))
            .spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n) = stdout.read(&mut buf) {
                    if n == 0 || out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name(format!("plugin-{}-err", i.manifest.id))
            .spawn(move || {
                for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                    if err_tx.send(line).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take();
        Ok(ProcessLink { child, stdin, out_rx, err_rx })
    }
}

impl PluginLink for ProcessLink {
    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let w = self.stdin.as_mut().ok_or("plugin input closed")?;
        w.write_all(data).and_then(|_| w.flush()).map_err(|e| format!("write to plugin failed: {e}"))
    }
    fn recv(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(chunk) = self.out_rx.try_recv() {
            out.extend(chunk);
        }
        out
    }
    fn stderr_lines(&mut self) -> Vec<String> {
        self.err_rx.try_iter().collect()
    }
    fn exited(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(st)) => Some(format!("exited ({st})")),
            Ok(None) => None,
            Err(e) => Some(format!("lost ({e})")),
        }
    }
    fn kill(&mut self) {
        self.stdin = None; // end of input asks the plugin to exit
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1000);
        while std::time::Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ProcessLink {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

// ------------------------------------------------------------------ client

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecCap {
    pub id: String,
    #[serde(default)]
    pub encode: bool,
    #[serde(default)]
    pub decode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HelloAck {
    pub protocol: u16,
    pub name: String,
    pub version: String,
    pub vendor: String,
    pub license: String,
    pub source: String,
    pub max_channels: u16,
    pub codecs: Vec<CodecCap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginState {
    /// Turned off by the operator.
    Disabled,
    /// Process started, waiting for HELLO_ACK.
    Starting,
    Ready,
    /// Stopped after a failure; restarts after a backoff.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    Encode,
    Decode,
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Direction::Encode => "encode",
            Direction::Decode => "decode",
        }
    }
}

/// Audio coming back from a plugin. Short-lived (one per 20 ms frame), so
/// the inline PCM block is cheaper than boxing it.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum PluginOutput {
    Pcm { codec: String, pcm: [i16; 160] },
    Frame { codec: String, frame: Vec<u8> },
}

#[derive(Debug)]
struct Pending {
    seq: u32,
    channel: u16,
    kind: u8,
    sent: u64,
}

#[derive(Debug, Clone)]
struct Channel {
    codec: String,
    dir: Direction,
    /// Requests sent and not yet answered.
    in_flight: usize,
    failed: bool,
}

/// One installed plugin and its process.
pub struct Plugin {
    pub installed: Installed,
    pub state: PluginState,
    /// Reason for the last failure, or a manifest problem.
    pub detail: String,
    pub info: Option<HelloAck>,
    link: Option<Box<dyn PluginLink>>,
    reader: FrameReader,
    seq: u32,
    started: u64,
    pending: VecDeque<Pending>,
    channels: BTreeMap<u16, Channel>,
    next_channel: u16,
    timeouts: u32,
    restarts: u32,
    next_start: u64,
    last_traffic: u64,
    /// Average reply time of voice requests, in tenths of a millisecond.
    latency_tenths: u32,
    pub log: VecDeque<String>,
    outputs: Vec<PluginOutput>,
    /// Frames dropped because a channel's pipeline was full.
    pub dropped: u64,
}

impl Plugin {
    pub fn new(installed: Installed) -> Plugin {
        Plugin {
            installed,
            state: PluginState::Failed,
            detail: String::new(),
            info: None,
            link: None,
            reader: FrameReader::default(),
            seq: 0,
            started: 0,
            pending: VecDeque::new(),
            channels: BTreeMap::new(),
            next_channel: 1,
            timeouts: 0,
            restarts: 0,
            next_start: 0,
            last_traffic: 0,
            latency_tenths: 0,
            log: VecDeque::new(),
            outputs: Vec::new(),
            dropped: 0,
        }
    }

    pub fn id(&self) -> &str {
        &self.installed.manifest.id
    }

    pub fn name(&self) -> &str {
        self.info.as_ref().map(|i| i.name.as_str()).filter(|n| !n.is_empty()).unwrap_or(&self.installed.manifest.name)
    }

    pub fn latency_ms(&self) -> f32 {
        self.latency_tenths as f32 / 10.0
    }

    /// Codecs offered in a direction (only while running).
    pub fn offers(&self, codec: &str, dir: Direction) -> bool {
        self.state == PluginState::Ready
            && self.info.as_ref().is_some_and(|i| {
                i.codecs.iter().any(|c| c.id == codec && if dir == Direction::Encode { c.encode } else { c.decode })
            })
    }

    fn note(&mut self, line: impl Into<String>) {
        if self.log.len() >= LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line.into());
    }

    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1).max(1);
        self.seq
    }

    fn send(&mut self, now: u64, f: Frame, expect_reply: bool) {
        let Some(link) = self.link.as_mut() else { return };
        if let Err(e) = link.send(&f.to_bytes()) {
            self.fail(now, e);
            return;
        }
        if expect_reply {
            if let Some(c) = self.channels.get_mut(&f.channel) {
                c.in_flight += 1;
            }
            self.pending.push_back(Pending { seq: f.seq, channel: f.channel, kind: f.kind, sent: now });
        }
    }

    /// Start the process and send HELLO.
    pub fn start(&mut self, now: u64, spawner: &Spawner) {
        self.stop(now);
        match spawner(&self.installed) {
            Ok(link) => {
                self.link = Some(link);
                self.state = PluginState::Starting;
                self.detail = String::new();
                self.started = now;
                self.last_traffic = now;
                let seq = self.next_seq();
                let hello = json!({ "protocol": [PROTOCOL_VERSION, PROTOCOL_VERSION], "host": "RedDV", "hostVersion": crate::session::VERSION });
                self.send(now, Frame::json(HELLO, 0, seq, &hello), true);
            }
            Err(e) => self.fail(now, e),
        }
    }

    /// Ask the plugin to exit and drop all state.
    pub fn stop(&mut self, now: u64) {
        if let Some(mut link) = self.link.take() {
            let seq = self.next_seq();
            let _ = link.send(&Frame::new(SHUTDOWN, 0, seq, Vec::new()).to_bytes());
            link.kill();
        }
        self.reader = FrameReader::default();
        self.pending.clear();
        self.channels.clear();
        self.next_channel = 1;
        self.timeouts = 0;
        self.last_traffic = now;
    }

    pub fn disable(&mut self, now: u64) {
        self.stop(now);
        self.state = PluginState::Disabled;
        self.detail = String::new();
    }

    fn fail(&mut self, now: u64, why: impl Into<String>) {
        let why = why.into();
        self.note(format!("[RedDV] {why}"));
        self.stop(now);
        self.state = PluginState::Failed;
        self.detail = why;
        let backoff = (2_000u64 << self.restarts.min(5)).min(60_000);
        self.restarts += 1;
        self.next_start = now + backoff;
    }

    /// Restart now, clearing the backoff (operator action).
    pub fn restart(&mut self, now: u64, spawner: &Spawner) {
        self.restarts = 0;
        self.start(now, spawner);
    }

    /// Open (or find) the channel for a codec and direction.
    fn channel_for(&mut self, now: u64, codec: &str, dir: Direction) -> Option<u16> {
        if let Some((&n, _)) = self.channels.iter().find(|(_, c)| c.codec == codec && c.dir == dir) {
            return (!self.channels[&n].failed).then_some(n);
        }
        let n = self.next_channel;
        self.next_channel = self.next_channel.wrapping_add(1).max(1);
        self.channels.insert(n, Channel { codec: codec.to_owned(), dir, in_flight: 0, failed: false });
        let seq = self.next_seq();
        let open = json!({ "codec": codec, "direction": dir.as_str(), "options": {} });
        self.send(now, Frame::json(OPEN, n, seq, &open), true);
        Some(n)
    }

    fn voice_request(&mut self, now: u64, codec: &str, dir: Direction, kind: u8, payload: Vec<u8>) {
        if self.state != PluginState::Ready {
            return;
        }
        let Some(ch) = self.channel_for(now, codec, dir) else { return };
        if self.channels.get(&ch).is_some_and(|c| c.in_flight >= PIPELINE_DEPTH) {
            self.dropped += 1;
            return;
        }
        let seq = self.next_seq();
        self.send(now, Frame::new(kind, ch, seq, payload), true);
    }

    pub fn encode(&mut self, now: u64, codec: &str, pcm: &[i16; 160]) {
        self.voice_request(now, codec, Direction::Encode, ENCODE, pcm_to_bytes(pcm));
    }

    pub fn decode(&mut self, now: u64, codec: &str, frame: &[u8], erased: bool) {
        let mut p = Vec::with_capacity(frame.len() + 1);
        p.push(u8::from(erased));
        p.extend_from_slice(frame);
        self.voice_request(now, codec, Direction::Decode, DECODE, p);
    }

    /// Reset the codec state for a new call (if the channel is open).
    pub fn reset(&mut self, now: u64, codec: &str, dir: Direction) {
        if self.state != PluginState::Ready {
            return;
        }
        if let Some((&n, _)) = self.channels.iter().find(|(_, c)| c.codec == codec && c.dir == dir && !c.failed) {
            let seq = self.next_seq();
            self.send(now, Frame::new(RESET, n, seq, Vec::new()), true);
        }
    }

    pub fn take_outputs(&mut self) -> Vec<PluginOutput> {
        std::mem::take(&mut self.outputs)
    }

    /// Read replies, check health, restart after a backoff.
    pub fn tick(&mut self, now: u64, spawner: &Spawner) {
        match self.state {
            PluginState::Disabled => return,
            PluginState::Failed => {
                if now >= self.next_start {
                    self.start(now, spawner);
                }
                return;
            }
            _ => {}
        }
        let Some(link) = self.link.as_mut() else { return };
        let bytes = link.recv();
        let lines = link.stderr_lines();
        let exited = link.exited();
        for l in lines {
            self.note(l);
        }
        match self.reader.push(&bytes) {
            Ok(frames) => {
                for f in frames {
                    self.on_frame(now, f);
                }
            }
            Err(e) => return self.fail(now, format!("protocol error: {e}")),
        }
        if let Some(how) = exited {
            return self.fail(now, format!("plugin {how}"));
        }
        if self.state == PluginState::Starting && now.saturating_sub(self.started) > HANDSHAKE_TIMEOUT_MS {
            return self.fail(now, "no handshake reply within 5 s");
        }
        if let Some(p) = self.pending.front() {
            if now.saturating_sub(p.sent) > REPLY_TIMEOUT_MS {
                let p = self.pending.pop_front().unwrap();
                if let Some(c) = self.channels.get_mut(&p.channel) {
                    c.in_flight = c.in_flight.saturating_sub(1);
                }
                self.timeouts += 1;
                self.note(format!("[RedDV] no reply to request {} (type {:02X})", p.seq, p.kind));
                if self.timeouts >= MAX_TIMEOUTS {
                    return self.fail(now, "stopped answering (3 timeouts)");
                }
            }
        }
        if self.state == PluginState::Ready && self.pending.is_empty() && now.saturating_sub(self.last_traffic) >= PING_INTERVAL_MS {
            self.last_traffic = now;
            let seq = self.next_seq();
            self.send(now, Frame::json(PING, 0, seq, &json!({})), true);
        }
    }

    fn on_frame(&mut self, now: u64, f: Frame) {
        self.last_traffic = now;
        if f.kind == LOG {
            let v = f.json_payload().unwrap_or_default();
            let level = v.get("level").and_then(Value::as_str).unwrap_or("info");
            let msg = v.get("message").and_then(Value::as_str).unwrap_or("");
            self.note(format!("[{level}] {msg}"));
            return;
        }
        // Replies come back in order per channel; find the matching request.
        let Some(pos) = self.pending.iter().position(|p| p.seq == f.seq && p.channel == f.channel) else {
            self.note(format!("[RedDV] unexpected reply type {:02X} seq {}", f.kind, f.seq));
            return;
        };
        let req = self.pending.remove(pos).unwrap();
        if let Some(c) = self.channels.get_mut(&f.channel) {
            c.in_flight = c.in_flight.saturating_sub(1);
        }
        self.timeouts = 0;
        let codec = self.channels.get(&f.channel).map(|c| c.codec.clone()).unwrap_or_default();
        match f.kind {
            HELLO_ACK => {
                let ack: HelloAck = serde_json::from_slice(&f.payload).unwrap_or_default();
                if ack.protocol != PROTOCOL_VERSION {
                    return self.fail(now, format!("plugin speaks protocol {}, RedDV needs {PROTOCOL_VERSION}", ack.protocol));
                }
                self.restarts = 0;
                self.note(format!("[RedDV] {} {} ready: {}", ack.name, ack.version, ack.codecs.iter().map(|c| c.id.as_str()).collect::<Vec<_>>().join(", ")));
                self.info = Some(ack);
                self.state = PluginState::Ready;
            }
            ENCODED => self.outputs.push(PluginOutput::Frame { codec, frame: f.payload }),
            // 20 ms codecs return 320 bytes; 40 ms codecs (codec2-1600) 640, two blocks.
            DECODED => match bytes_to_pcm_blocks(&f.payload) {
                Some(blocks) => {
                    for pcm in blocks {
                        self.outputs.push(PluginOutput::Pcm { codec: codec.clone(), pcm });
                    }
                }
                None => self.note(format!("[RedDV] DECODED with {} bytes, expected a multiple of 320", f.payload.len())),
            },
            ERROR => {
                let v = f.json_payload().unwrap_or_default();
                let code = v.get("code").and_then(Value::as_str).unwrap_or("?").to_owned();
                let msg = v.get("message").and_then(Value::as_str).unwrap_or("").to_owned();
                self.note(format!("[error] {code}: {msg}"));
                match req.kind {
                    HELLO => return self.fail(now, format!("handshake refused: {code} {msg}")),
                    OPEN => {
                        if let Some(c) = self.channels.get_mut(&f.channel) {
                            c.failed = true;
                        }
                    }
                    _ => {}
                }
            }
            OPENED | CLOSED | RESET_DONE | PONG => {}
            other => self.note(format!("[RedDV] unknown reply type {other:02X}")),
        }
        let sent = req.sent;
        if matches!(req.kind, ENCODE | DECODE) {
            let tenths = (now.saturating_sub(sent) * 10).min(100_000) as u32;
            self.latency_tenths = if self.latency_tenths == 0 { tenths } else { (self.latency_tenths * 7 + tenths) / 8 };
        }
    }
}

// ------------------------------------------------------------------ manager

/// Every installed plugin.
pub struct PluginManager {
    /// The user's plugins folder (in the data folder).
    pub dir: PathBuf,
    /// System-wide plugins folder for every user: `plugins` beside the executable.
    pub system_dir: Option<PathBuf>,
    pub extra: Vec<PathBuf>,
    pub plugins: Vec<Plugin>,
    pub problems: Vec<String>,
    spawner: Spawner,
}

impl PluginManager {
    pub fn new(dir: PathBuf, spawner: Spawner) -> PluginManager {
        PluginManager { dir, system_dir: None, extra: Vec::new(), plugins: Vec::new(), problems: Vec::new(), spawner }
    }

    pub fn set_spawner(&mut self, spawner: Spawner) {
        self.spawner = spawner;
    }

    /// Read the manifests again. New plugins start (unless disabled), removed
    /// ones stop, changed ones restart.
    pub fn rescan(&mut self, now: u64, disabled: &[String]) {
        let (found, problems) = discover(&self.dir, self.system_dir.as_deref(), &self.extra);
        self.problems = problems;
        let mut keep = Vec::new();
        for mut p in std::mem::take(&mut self.plugins) {
            match found.iter().find(|f| f.manifest.id == p.id()) {
                Some(f) if *f == p.installed => keep.push(p),
                _ => p.stop(now),
            }
        }
        self.plugins = keep;
        for f in found {
            if self.plugins.iter().any(|p| p.id() == f.manifest.id) {
                continue;
            }
            let mut p = Plugin::new(f);
            if disabled.iter().any(|d| d == p.id()) {
                p.state = PluginState::Disabled;
            } else {
                p.start(now, &self.spawner);
            }
            self.plugins.push(p);
        }
    }

    pub fn tick(&mut self, now: u64) {
        for p in &mut self.plugins {
            p.tick(now, &self.spawner);
        }
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Plugin> {
        self.plugins.iter_mut().find(|p| p.id() == id)
    }

    pub fn set_enabled(&mut self, id: &str, on: bool, now: u64) -> Result<(), String> {
        let spawner = &self.spawner;
        let p = self.plugins.iter_mut().find(|p| p.id() == id).ok_or_else(|| format!("No plugin {id}"))?;
        if on && p.state == PluginState::Disabled {
            p.restart(now, spawner);
        } else if !on {
            p.disable(now);
        }
        Ok(())
    }

    pub fn restart(&mut self, id: &str, now: u64) -> Result<(), String> {
        let spawner = &self.spawner;
        let p = self.plugins.iter_mut().find(|p| p.id() == id).ok_or_else(|| format!("No plugin {id}"))?;
        p.restart(now, spawner);
        Ok(())
    }

    pub fn stop_all(&mut self, now: u64) {
        for p in &mut self.plugins {
            p.stop(now);
        }
    }

    /// Outputs from every plugin.
    pub fn take_outputs(&mut self) -> Vec<PluginOutput> {
        self.plugins.iter_mut().flat_map(|p| p.take_outputs()).collect()
    }
}

// ------------------------------------------------------------------ testing

/// The protocol's plugin side with a stand-in codec, shared by the tests and
/// the `reddv-testplugin` binary. **Not a vocoder:** "encoding" produces a
/// frame counter and "decoding" produces a 1 kHz test tone.
pub mod testing {
    use super::*;

    pub struct FakeVocoder {
        pub codecs: Vec<String>,
        pub max_channels: u16,
        channels: BTreeMap<u16, (String, u32)>,
        /// Answer HELLO but nothing after (to test timeouts).
        pub mute_after_hello: bool,
    }

    impl FakeVocoder {
        pub fn new(codecs: &[&str]) -> FakeVocoder {
            FakeVocoder { codecs: codecs.iter().map(|c| c.to_string()).collect(), max_channels: 8, channels: BTreeMap::new(), mute_after_hello: false }
        }

        fn frame_bytes(codec: &str) -> usize {
            codec_info(codec).map(|c| c.frame_bytes).unwrap_or(8)
        }

        fn err(f: &Frame, code: &str, msg: &str) -> Frame {
            Frame::json(ERROR, f.channel, f.seq, &json!({ "code": code, "message": msg }))
        }

        /// Answer one request. `None` for SHUTDOWN (the caller exits).
        pub fn handle(&mut self, f: &Frame) -> Option<Vec<Frame>> {
            if self.mute_after_hello && f.kind != HELLO {
                return Some(Vec::new());
            }
            let reply = |kind: u8, payload: Vec<u8>| Frame::new(kind, f.channel, f.seq, payload);
            let out = match f.kind {
                HELLO => {
                    let codecs: Vec<Value> = self.codecs.iter().map(|c| json!({ "id": c, "encode": true, "decode": true })).collect();
                    Frame::json(HELLO_ACK, 0, f.seq, &json!({
                        "protocol": PROTOCOL_VERSION, "name": "RedDV test plugin (not a vocoder)", "version": crate::session::VERSION,
                        "vendor": "RedDV", "license": "RedDV", "source": "", "maxChannels": self.max_channels, "codecs": codecs,
                    }))
                }
                OPEN => {
                    let v = f.json_payload().unwrap_or_default();
                    let codec = v.get("codec").and_then(Value::as_str).unwrap_or("").to_owned();
                    if !self.codecs.contains(&codec) {
                        Self::err(f, "unsupported_codec", "not offered")
                    } else if self.channels.len() >= self.max_channels as usize && !self.channels.contains_key(&f.channel) {
                        Self::err(f, "no_channels", "all channels in use")
                    } else {
                        let n = Self::frame_bytes(&codec);
                        self.channels.insert(f.channel, (codec.clone(), 0));
                        Frame::json(OPENED, f.channel, f.seq, &json!({ "codec": codec, "frameBytes": n, "frameMs": 20 }))
                    }
                }
                CLOSE | RESET => match self.channels.get_mut(&f.channel) {
                    None => Self::err(f, "no_channel", "channel not open"),
                    Some(c) => {
                        c.1 = 0;
                        if f.kind == CLOSE {
                            self.channels.remove(&f.channel);
                            reply(CLOSED, Vec::new())
                        } else {
                            reply(RESET_DONE, Vec::new())
                        }
                    }
                },
                ENCODE => match self.channels.get_mut(&f.channel) {
                    None => Self::err(f, "no_channel", "channel not open"),
                    Some(_) if f.payload.len() != 320 => Self::err(f, "bad_payload", "expected 320 bytes"),
                    Some((codec, count)) => {
                        *count += 1;
                        let mut frame = vec![0u8; Self::frame_bytes(codec)];
                        let k = frame.len().min(4);
                        frame[..k].copy_from_slice(&count.to_be_bytes()[..k]);
                        reply(ENCODED, frame)
                    }
                },
                DECODE => match self.channels.get_mut(&f.channel) {
                    None => Self::err(f, "no_channel", "channel not open"),
                    Some((codec, count)) if f.payload.len() == 1 + Self::frame_bytes(codec) => {
                        let start = *count * 160;
                        *count += 1;
                        let pcm: Vec<i16> = (0..160u32)
                            .map(|i| (((start + i) as f64 * 2.0 * std::f64::consts::PI * 1000.0 / 8000.0).sin() * 4000.0) as i16)
                            .collect();
                        reply(DECODED, pcm_to_bytes(&pcm))
                    }
                    Some(_) => Self::err(f, "bad_payload", "wrong frame size"),
                },
                PING => Frame::json(PONG, 0, f.seq, &json!({ "channels": self.channels.len() })),
                SHUTDOWN => return None,
                _ => Self::err(f, "unsupported", "unknown message type"),
            };
            Some(vec![out])
        }
    }

    /// In-process link to a [`FakeVocoder`]: replies are available on the next `recv`.
    pub struct MemLink {
        pub vocoder: FakeVocoder,
        reader: FrameReader,
        out: Vec<u8>,
        dead: bool,
    }

    impl MemLink {
        pub fn new(vocoder: FakeVocoder) -> MemLink {
            MemLink { vocoder, reader: FrameReader::default(), out: Vec::new(), dead: false }
        }
    }

    impl PluginLink for MemLink {
        fn send(&mut self, data: &[u8]) -> Result<(), String> {
            if self.dead {
                return Err("plugin exited".into());
            }
            for f in self.reader.push(data)? {
                match self.vocoder.handle(&f) {
                    Some(replies) => replies.iter().for_each(|r| self.out.extend(r.to_bytes())),
                    None => self.dead = true,
                }
            }
            Ok(())
        }
        fn recv(&mut self) -> Vec<u8> {
            std::mem::take(&mut self.out)
        }
        fn exited(&mut self) -> Option<String> {
            None
        }
        fn kill(&mut self) {
            self.dead = true;
        }
    }

    /// A spawner that gives every plugin a fake vocoder offering `codecs_by_id[id]`.
    pub fn fake_spawner(codecs_by_id: Vec<(String, Vec<String>)>) -> Spawner {
        Box::new(move |i: &Installed| {
            let codecs = codecs_by_id.iter().find(|(id, _)| *id == i.manifest.id).map(|(_, c)| c.clone()).unwrap_or_default();
            let refs: Vec<&str> = codecs.iter().map(String::as_str).collect();
            Ok(Box::new(MemLink::new(FakeVocoder::new(&refs))) as Box<dyn PluginLink>)
        })
    }

    /// Write a manifest for a fake plugin into `plugins_dir/<id>/`.
    pub fn install_fake(plugins_dir: &Path, id: &str) {
        let d = plugins_dir.join(id);
        std::fs::create_dir_all(&d).unwrap();
        let m = json!({ "manifest": 1, "id": id, "name": format!("Fake {id}"), "exec": "fake" });
        std::fs::write(d.join(MANIFEST_FILE), m.to_string()).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn forty_ms_codecs_decode_to_two_blocks() {
        let mut b = pcm_to_bytes(&[7i16; 160]);
        b.extend(pcm_to_bytes(&[9i16; 160]));
        let blocks = bytes_to_pcm_blocks(&b).unwrap();
        assert_eq!((blocks.len(), blocks[0][0], blocks[1][159]), (2, 7, 9));
        assert!(bytes_to_pcm_blocks(&b[..300]).is_none());
        assert_eq!(codec_info("codec2-1600").map(|c| (c.frame_bytes, c.frame_ms)), Some((8, 40)));
    }

    #[test]
    fn frame_bytes_match_the_spec_example() {
        let f = Frame::new(RESET, 1, 3, Vec::new());
        assert_eq!(f.to_bytes(), vec![0x08, 0, 0, 0, 0x04, 0x00, 0x01, 0x00, 0x03, 0, 0, 0]);
        let mut r = FrameReader::default();
        let bytes = f.to_bytes();
        assert!(r.push(&bytes[..5]).unwrap().is_empty());
        assert_eq!(r.push(&bytes[5..]).unwrap(), vec![f]);
        assert!(FrameReader::default().push(&[3, 0, 0, 0]).is_err(), "length below the header");
    }

    #[test]
    fn manifests_are_validated_and_ids_unique() {
        assert!(Manifest::parse(r#"{"manifest":1,"id":"ok-1","name":"x","exec":"x"}"#).is_ok());
        assert!(Manifest::parse(r#"{"manifest":1,"id":"Bad Id","name":"x","exec":"x"}"#).is_err());
        assert!(Manifest::parse(r#"{"manifest":2,"id":"a","name":"x","exec":"x"}"#).is_err());
        let dir = std::env::temp_dir().join(format!("reddv-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        install_fake(&dir, "one");
        install_fake(&dir, "two");
        let dup = dir.join("dup");
        std::fs::create_dir_all(&dup).unwrap();
        std::fs::write(dup.join(MANIFEST_FILE), r#"{"manifest":1,"id":"one","name":"x","exec":"x"}"#).unwrap();
        let (found, problems) = discover(&dir, None, &[]);
        assert_eq!(found.iter().map(|f| f.manifest.id.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_and_system_folders_combine_and_the_user_copy_wins() {
        let root = std::env::temp_dir().join(format!("reddv-plugins-sys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (user, system) = (root.join("user"), root.join("system"));
        install_fake(&user, "imbe");
        install_fake(&system, "imbe");
        install_fake(&system, "codec2");
        let (found, problems) = discover(&user, Some(&system), &[]);
        let got: Vec<(&str, bool)> = found.iter().map(|f| (f.manifest.id.as_str(), f.dir.starts_with(&user))).collect();
        assert_eq!(got, [("imbe", true), ("codec2", false)]);
        assert!(problems.is_empty(), "an override is not a problem: {problems:?}");
        // No user folder at all: the system plugins still load.
        let (found, _) = discover(&root.join("missing"), Some(&system), &[]);
        assert_eq!(found.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn ready_plugin(codecs: &[&str]) -> (Plugin, Spawner) {
        let installed = Installed { manifest: Manifest::parse(r#"{"manifest":1,"id":"t","name":"T","exec":"x"}"#).unwrap(), dir: PathBuf::from(".") };
        let cs: Vec<String> = codecs.iter().map(|s| s.to_string()).collect();
        let spawner = fake_spawner(vec![("t".into(), cs)]);
        let mut p = Plugin::new(installed);
        p.start(0, &spawner);
        p.tick(1, &spawner);
        (p, spawner)
    }

    #[test]
    fn handshake_open_encode_decode() {
        let (mut p, sp) = ready_plugin(&["imbe-p25"]);
        assert_eq!(p.state, PluginState::Ready);
        assert!(p.offers("imbe-p25", Direction::Decode));
        assert!(!p.offers("ambe2-dmr", Direction::Decode));
        p.decode(10, "imbe-p25", &[0; 11], false);
        p.encode(10, "imbe-p25", &[0; 160]);
        p.tick(12, &sp);
        let out = p.take_outputs();
        assert!(matches!(&out[0], PluginOutput::Pcm { codec, .. } if codec == "imbe-p25"));
        assert!(matches!(&out[1], PluginOutput::Frame { frame, .. } if frame.len() == 11));
        assert_eq!(p.channels.len(), 2, "one decode and one encode channel");
    }

    #[test]
    fn unanswered_requests_fail_and_restart_with_backoff() {
        let installed = Installed { manifest: Manifest::parse(r#"{"manifest":1,"id":"m","name":"M","exec":"x"}"#).unwrap(), dir: PathBuf::from(".") };
        let spawner: Spawner = Box::new(|_| {
            let mut v = FakeVocoder::new(&["ambe2-dmr"]);
            v.mute_after_hello = true;
            Ok(Box::new(MemLink::new(v)) as Box<dyn PluginLink>)
        });
        let mut p = Plugin::new(installed);
        p.start(0, &spawner);
        p.tick(1, &spawner);
        assert_eq!(p.state, PluginState::Ready);
        // OPEN plus two DECODEs, none answered: three timeouts.
        p.decode(10, "ambe2-dmr", &[0; 9], false);
        p.decode(10, "ambe2-dmr", &[0; 9], false);
        let mut t = 10 + REPLY_TIMEOUT_MS + 1;
        for _ in 0..2 {
            p.tick(t, &spawner);
            assert_eq!(p.state, PluginState::Ready);
            t += 1;
        }
        p.tick(t, &spawner);
        assert_eq!(p.state, PluginState::Failed);
        assert!(p.detail.contains("stopped answering"), "{}", p.detail);
        p.tick(t + 1_000, &spawner);
        assert_eq!(p.state, PluginState::Failed, "waits for the backoff");
        p.tick(t + 2_001, &spawner);
        p.tick(t + 2_002, &spawner);
        assert_eq!(p.state, PluginState::Ready, "restarted after the backoff");
    }

    #[test]
    fn unknown_codec_open_is_refused_without_killing_the_plugin() {
        let (mut p, sp) = ready_plugin(&["imbe-p25"]);
        p.decode(5, "ambe-dstar", &[0; 9], false);
        p.tick(6, &sp);
        assert_eq!(p.state, PluginState::Ready);
        assert!(p.log.iter().any(|l| l.contains("unsupported_codec")));
        assert!(p.take_outputs().is_empty());
    }

    #[test]
    fn version_mismatch_fails_the_handshake() {
        let installed = Installed { manifest: Manifest::parse(r#"{"manifest":1,"id":"v","name":"V","exec":"x"}"#).unwrap(), dir: PathBuf::from(".") };
        struct V2 {
            out: Vec<u8>,
        }
        impl PluginLink for V2 {
            fn send(&mut self, data: &[u8]) -> Result<(), String> {
                for f in FrameReader::default().push(data)? {
                    self.out.extend(Frame::json(HELLO_ACK, 0, f.seq, &json!({"protocol": 2, "name": "v2", "codecs": []})).to_bytes());
                }
                Ok(())
            }
            fn recv(&mut self) -> Vec<u8> {
                std::mem::take(&mut self.out)
            }
            fn exited(&mut self) -> Option<String> {
                None
            }
            fn kill(&mut self) {}
        }
        let spawner: Spawner = Box::new(|_| Ok(Box::new(V2 { out: Vec::new() }) as Box<dyn PluginLink>));
        let mut p = Plugin::new(installed);
        p.start(0, &spawner);
        p.tick(1, &spawner);
        assert_eq!(p.state, PluginState::Failed);
        assert!(p.detail.contains("protocol 2"));
    }
}
