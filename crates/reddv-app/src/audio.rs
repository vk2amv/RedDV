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

//! Sound devices for RedDV: 8 kHz mono PCM in and out, resampled to whatever
//! rate the device runs at.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use reddv_core::denoise::{MicChain, NoiseLevel, NoiseTest};
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 8_000;

pub fn input_names() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices().map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default()
}

pub fn output_names() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices().map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default()
}

fn pick(devices: impl Iterator<Item = cpal::Device>, name: Option<&str>, fallback: Option<cpal::Device>) -> Option<cpal::Device> {
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        let mut devices = devices;
        if let Some(d) = devices.find(|d| d.name().map(|x| x == n).unwrap_or(false)) {
            return Some(d);
        }
    }
    fallback
}

/// Playback: push 8 kHz blocks; the stream pulls at the device rate.
pub struct Output {
    _stream: cpal::Stream,
    queue: Arc<Mutex<VecDeque<f32>>>,
    pub device: String,
}

impl Output {
    pub fn open(name: Option<&str>) -> Result<Output, String> {
        let host = cpal::default_host();
        let dev = pick(host.output_devices().map_err(|e| e.to_string())?, name, host.default_output_device())
            .ok_or("No audio output device")?;
        let device = dev.name().unwrap_or_default();
        let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
        let rate = cfg.sample_rate().0;
        let channels = cfg.channels() as usize;
        let queue = Arc::new(Mutex::new(VecDeque::<f32>::new()));
        let q = queue.clone();
        // Linear interpolation from 8 kHz to the device rate.
        let step = RATE as f64 / rate as f64;
        let mut pos = 0.0f64;
        let mut prev = 0.0f32;
        let mut cur = 0.0f32;
        let stream_cfg: cpal::StreamConfig = cfg.clone().into();
        let mut fill = move |out: &mut [f32]| {
            let mut q = q.lock().unwrap();
            for frame in out.chunks_mut(channels) {
                pos += step;
                while pos >= 1.0 {
                    pos -= 1.0;
                    prev = cur;
                    cur = q.pop_front().unwrap_or(0.0);
                }
                let v = prev + (cur - prev) * pos as f32;
                frame.iter_mut().for_each(|s| *s = v);
            }
        };
        let err = |e| eprintln!("audio output error: {e}");
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_output_stream(&stream_cfg, move |o: &mut [f32], _| fill(o), err, None),
            cpal::SampleFormat::I16 => dev.build_output_stream(
                &stream_cfg,
                move |o: &mut [i16], _| {
                    let mut tmp = vec![0f32; o.len()];
                    fill(&mut tmp);
                    for (d, s) in o.iter_mut().zip(tmp) {
                        *d = (s * 32767.0) as i16;
                    }
                },
                err,
                None,
            ),
            other => return Err(format!("Unsupported output format {other:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Output { _stream: stream, queue, device })
    }

    /// Samples (8 kHz) waiting to play.
    pub fn queued(&self) -> usize {
        self.queue.lock().unwrap().len()
    }

    pub fn push(&self, block: &[i16; 160]) {
        let mut q = self.queue.lock().unwrap();
        // Cap latency at ~1 s.
        while q.len() > RATE as usize {
            q.pop_front();
        }
        q.extend(block.iter().map(|&s| s as f32 / 32768.0));
    }
}

/// Capture: device-rate audio through RedDV's microphone chain (RNNoise
/// noise reduction at 48 kHz, low-pass, 8 kHz 160-sample blocks).
pub struct Input {
    _stream: cpal::Stream,
    chain: Arc<Mutex<MicChain>>,
    pub device: String,
}

impl Input {
    pub fn open(name: Option<&str>, level: NoiseLevel) -> Result<Input, String> {
        let host = cpal::default_host();
        let dev = pick(host.input_devices().map_err(|e| e.to_string())?, name, host.default_input_device())
            .ok_or("No audio input device")?;
        let device = dev.name().unwrap_or_default();
        let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
        let channels = cfg.channels() as usize;
        let mut chain = MicChain::new(cfg.sample_rate().0 as f64);
        chain.set_level(level);
        let chain = Arc::new(Mutex::new(chain));
        let c = chain.clone();
        let take = move |frames: &mut dyn Iterator<Item = f32>| {
            let mut c = c.lock().unwrap();
            c.push(frames);
            // Keep at most ~1 s waiting if the session thread stalls.
            c.trim_blocks(50);
        };
        let stream_cfg: cpal::StreamConfig = cfg.clone().into();
        let err = |e| eprintln!("audio input error: {e}");
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_input_stream(
                &stream_cfg,
                move |d: &[f32], _| take(&mut d.chunks(channels).map(|c| c[0])),
                err,
                None,
            ),
            cpal::SampleFormat::I16 => dev.build_input_stream(
                &stream_cfg,
                move |d: &[i16], _| take(&mut d.chunks(channels).map(|c| c[0] as f32 / 32768.0)),
                err,
                None,
            ),
            other => return Err(format!("Unsupported input format {other:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Input { _stream: stream, chain, device })
    }

    pub fn take(&self) -> Vec<[i16; 160]> {
        self.chain.lock().unwrap().take_blocks()
    }

    pub fn set_level(&self, level: NoiseLevel) {
        let mut c = self.chain.lock().unwrap();
        if c.level() != level {
            c.set_level(level);
        }
    }

    pub fn start_test(&self, ms: u32) {
        self.chain.lock().unwrap().start_test(ms);
    }

    pub fn limit_test(&self, ms: u32) {
        self.chain.lock().unwrap().limit_test(ms);
    }

    pub fn take_test(&self) -> Option<NoiseTest> {
        self.chain.lock().unwrap().take_test()
    }
}

