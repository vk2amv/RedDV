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

//! Microphone chain: device-rate audio to 8 kHz blocks for the vocoders, with
//! RNNoise noise reduction (the `nnnoiseless` port, BSD-3-Clause) run at its
//! native 48 kHz before the rate drops to 8 kHz. Every vocoder (hardware
//! chip, plugin) receives the same cleaned audio.
//!
//! Path: device rate -> 48 kHz (linear) -> RNNoise (10 ms frames) -> mix with
//! the original by level -> low-pass FIR -> every 6th sample = 8 kHz.

use nnnoiseless::DenoiseState;

/// How much noise is removed. The level sets the share of the cleaned signal
/// mixed with the (time-aligned) original, which caps the noise reduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseLevel {
    Off,
    Low,
    Medium,
    High,
}

impl NoiseLevel {
    pub fn parse(s: &str) -> NoiseLevel {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => NoiseLevel::Off,
            "low" => NoiseLevel::Low,
            "high" => NoiseLevel::High,
            _ => NoiseLevel::Medium,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NoiseLevel::Off => "off",
            NoiseLevel::Low => "low",
            NoiseLevel::Medium => "medium",
            NoiseLevel::High => "high",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            NoiseLevel::Off => "Off",
            NoiseLevel::Low => "Low",
            NoiseLevel::Medium => "Medium",
            NoiseLevel::High => "High",
        }
    }

    /// One step stronger (F2); High stays High.
    pub fn up(self) -> NoiseLevel {
        match self {
            NoiseLevel::Off => NoiseLevel::Low,
            NoiseLevel::Low => NoiseLevel::Medium,
            _ => NoiseLevel::High,
        }
    }

    /// One step weaker (F3); Off stays Off.
    pub fn down(self) -> NoiseLevel {
        match self {
            NoiseLevel::High => NoiseLevel::Medium,
            NoiseLevel::Medium => NoiseLevel::Low,
            _ => NoiseLevel::Off,
        }
    }

    /// Share of the cleaned signal: residual noise is at most (1 - wet) of
    /// the original, so Low takes off about 6 dB, Medium about 14 dB and High
    /// everything RNNoise removes.
    pub fn wet(self) -> f32 {
        match self {
            NoiseLevel::Off => 0.0,
            NoiseLevel::Low => 0.5,
            NoiseLevel::Medium => 0.8,
            NoiseLevel::High => 1.0,
        }
    }
}

const RNN_RATE: f64 = 48_000.0;
const FRAME: usize = DenoiseState::FRAME_SIZE; // 480 = 10 ms
/// RNNoise output lags its input by one frame (overlap-add synthesis);
/// the original is delayed by the same amount before mixing.
pub const RNN_DELAY: usize = FRAME;
const DECIMATE: usize = 6; // 48 kHz -> 8 kHz
const TAPS: usize = 121;

/// Low-pass for 48 -> 8 kHz: windowed sinc (Blackman), cut-off 3.6 kHz,
/// unity gain at DC.
fn lowpass() -> [f32; TAPS] {
    let fc = 3_600.0 / RNN_RATE;
    let m = (TAPS - 1) as f64;
    let mut h = [0f32; TAPS];
    let mut sum = 0.0;
    for (n, v) in h.iter_mut().enumerate() {
        let x = n as f64 - m / 2.0;
        let sinc = if x == 0.0 { 2.0 * fc } else { (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x) };
        let w = 0.42 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / m).cos() + 0.08 * (4.0 * std::f64::consts::PI * n as f64 / m).cos();
        *v = (sinc * w) as f32;
        sum += sinc * w;
    }
    for v in &mut h {
        *v /= sum as f32;
    }
    h
}

/// FIR decimator 48 kHz -> 8 kHz.
struct Decimator {
    h: [f32; TAPS],
    hist: [f32; TAPS],
    pos: usize,
    phase: usize,
}

impl Decimator {
    fn new() -> Decimator {
        Decimator { h: lowpass(), hist: [0.0; TAPS], pos: 0, phase: 0 }
    }

    /// Feed one 48 kHz sample; every 6th returns an 8 kHz sample.
    fn push(&mut self, x: f32) -> Option<f32> {
        self.hist[self.pos] = x;
        self.pos = (self.pos + 1) % TAPS;
        self.phase += 1;
        if self.phase < DECIMATE {
            return None;
        }
        self.phase = 0;
        // hist[pos] is now the oldest sample.
        let mut acc = 0.0;
        for (k, h) in self.h.iter().enumerate() {
            acc += h * self.hist[(self.pos + k) % TAPS];
        }
        Some(acc)
    }
}

/// The original and cleaned microphone audio of a short test, at 8 kHz, held
/// in memory only for playing back.
#[derive(Debug, Clone, PartialEq)]
pub struct NoiseTest {
    pub original: Vec<i16>,
    pub cleaned: Vec<i16>,
    pub level: NoiseLevel,
}

pub struct MicChain {
    level: NoiseLevel,
    // device rate -> 48 kHz
    step: f64,
    pos: f64,
    prev: f32,
    // RNNoise
    rnn: Box<DenoiseState<'static>>,
    frame: Vec<f32>,
    out: Vec<f32>,
    dry_delay: std::collections::VecDeque<f32>,
    first_frame: bool,
    // 48 kHz -> 8 kHz
    mixed: Decimator,
    dry: Decimator,
    wet: Decimator,
    block: Vec<i16>,
    blocks: Vec<[i16; 160]>,
    // noise test
    test: Option<(usize, NoiseTest)>,
    test_done: Option<NoiseTest>,
}

fn to_i16(v: f32) -> i16 {
    v.round().clamp(-32768.0, 32767.0) as i16
}

impl MicChain {
    /// `device_rate`: the capture rate in Hz.
    pub fn new(device_rate: f64) -> MicChain {
        MicChain {
            level: NoiseLevel::Medium,
            step: device_rate / RNN_RATE,
            pos: 0.0,
            prev: 0.0,
            rnn: DenoiseState::new(),
            frame: Vec::with_capacity(FRAME),
            out: vec![0.0; FRAME],
            dry_delay: std::iter::repeat_n(0.0, RNN_DELAY).collect(),
            first_frame: true,
            mixed: Decimator::new(),
            dry: Decimator::new(),
            wet: Decimator::new(),
            block: Vec::with_capacity(160),
            blocks: Vec::new(),
            test: None,
            test_done: None,
        }
    }

    pub fn set_level(&mut self, level: NoiseLevel) {
        self.level = level;
    }

    pub fn level(&self) -> NoiseLevel {
        self.level
    }

    /// Record `ms` of original and cleaned audio. The cleaned copy uses the
    /// current level, or Medium while noise reduction is off.
    pub fn start_test(&mut self, ms: u32) {
        let level = if self.level == NoiseLevel::Off { NoiseLevel::Medium } else { self.level };
        let n = ms as usize * 8;
        self.test = Some((n, NoiseTest { original: Vec::with_capacity(n), cleaned: Vec::with_capacity(n), level }));
        self.test_done = None;
    }

    /// Change the length of the test being recorded; at or past it, the test
    /// ends now with what was recorded (0 ends it at once).
    pub fn limit_test(&mut self, ms: u32) {
        let Some((n, t)) = self.test.as_mut() else { return };
        *n = ms as usize * 8;
        if t.original.len() >= *n {
            self.test_done = self.test.take().map(|(_, t)| t);
        }
    }

    pub fn testing(&self) -> bool {
        self.test.is_some()
    }

    pub fn take_test(&mut self) -> Option<NoiseTest> {
        self.test_done.take()
    }

    /// Feed mono samples in -1.0..1.0 at the device rate.
    pub fn push(&mut self, samples: impl IntoIterator<Item = f32>) {
        for x in samples {
            let x = x * 32768.0;
            // Linear interpolation onto the 48 kHz grid between prev and x.
            while self.pos <= 1.0 {
                let v = self.prev + (x - self.prev) * self.pos as f32;
                self.push48(v);
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = x;
        }
    }

    fn push48(&mut self, v: f32) {
        self.frame.push(v);
        if self.frame.len() < FRAME {
            return;
        }
        self.rnn.process_frame(&mut self.out, &self.frame);
        if self.first_frame {
            // The first output fades in; send silence instead.
            self.first_frame = false;
            self.out.iter_mut().for_each(|o| *o = 0.0);
        }
        let wet_share = self.level.wet();
        let test_level = self.test.as_ref().map(|(_, t)| t.level.wet());
        for i in 0..FRAME {
            self.dry_delay.push_back(self.frame[i]);
            let dry = self.dry_delay.pop_front().unwrap_or(0.0);
            let wet = self.out[i];
            if let Some(y) = self.mixed.push(dry + (wet - dry) * wet_share) {
                self.block.push(to_i16(y));
                if self.block.len() == 160 {
                    let mut b = [0i16; 160];
                    b.copy_from_slice(&self.block);
                    self.block.clear();
                    self.blocks.push(b);
                }
            }
            if let Some(share) = test_level {
                let d = self.dry.push(dry);
                let w = self.wet.push(dry + (wet - dry) * share);
                if let (Some(d), Some(w), Some((n, t))) = (d, w, self.test.as_mut()) {
                    t.original.push(to_i16(d));
                    t.cleaned.push(to_i16(w));
                    if t.original.len() >= *n {
                        self.test_done = self.test.take().map(|(_, t)| t);
                    }
                }
            }
        }
        self.frame.clear();
    }

    /// Drop the oldest blocks beyond `max` (the reader has stalled).
    pub fn trim_blocks(&mut self, max: usize) {
        if self.blocks.len() > max {
            let extra = self.blocks.len() - max;
            self.blocks.drain(..extra);
        }
    }

    /// 8 kHz 20 ms blocks ready for the session.
    pub fn take_blocks(&mut self) -> Vec<[i16; 160]> {
        std::mem::take(&mut self.blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: f64, hz: f64, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * hz * i as f64 / rate).sin() as f32).collect()
    }

    /// Deterministic low-passed noise (fan or room rumble), roughly amp RMS.
    fn noise(amp: f32, n: usize) -> Vec<f32> {
        let mut x: u32 = 0x1234_5678;
        let mut lp = 0.0f32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                lp += 0.05 * ((x as f32 / u32::MAX as f32 * 2.0 - 1.0) - lp);
                lp * amp * 8.0
            })
            .collect()
    }

    fn rms(x: &[i16]) -> f64 {
        (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn run(rate: f64, level: NoiseLevel, input: &[f32]) -> Vec<i16> {
        let mut c = MicChain::new(rate);
        c.set_level(level);
        c.push(input.iter().copied());
        c.take_blocks().concat()
    }

    #[test]
    fn rnnoise_delay_is_one_frame() {
        // Voiced, speech-like signal with a gliding pitch (so no lag ambiguity);
        // RNNoise passes it, and the best alignment is RNN_DELAY.
        let n = FRAME * 300;
        let mut ph = 0.0f32;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                let f0 = 100.0 + 150.0 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 0.7 * t).sin());
                ph += 2.0 * std::f32::consts::PI * f0 / 48_000.0;
                let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
                (1..20).map(|h| (ph * h as f32 + h as f32).sin() / h as f32).sum::<f32>() * 6000.0 * env
            })
            .collect();
        let mut rnn = DenoiseState::new();
        let mut y = vec![0.0f32; n];
        for (xi, yo) in x.chunks(FRAME).zip(y.chunks_mut(FRAME)) {
            rnn.process_frame(yo, xi);
        }
        let corr = |lag: usize| (20_000..n - 1_200).map(|i| x[i] as f64 * y[i + lag] as f64).sum::<f64>();
        let best = (0..1_200).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap();
        assert!(best.abs_diff(RNN_DELAY) <= 2, "best lag {best}");
    }

    #[test]
    fn off_passes_speech_band_audio_at_unity_gain() {
        for rate in [48_000.0, 44_100.0, 16_000.0] {
            let out = run(rate, NoiseLevel::Off, &tone(rate, 600.0, 0.3, rate as usize));
            let tail = &out[out.len() / 2..];
            let want = 0.3 * 32768.0 / 2f64.sqrt();
            assert!((rms(tail) / want - 1.0).abs() < 0.05, "{rate} Hz: rms {} want {want}", rms(tail));
            assert!((7_900..=8_000).contains(&out.len()), "{rate} Hz: {} samples for 1 s", out.len());
        }
    }

    #[test]
    fn low_pass_removes_what_8_khz_cannot_carry() {
        // A 6 kHz tone would alias to 2 kHz at 8 kHz; it must be filtered out.
        let out = run(48_000.0, NoiseLevel::Off, &tone(48_000.0, 6_000.0, 0.5, 48_000));
        assert!(rms(&out[4_000..]) < 30.0, "rms {}", rms(&out[4_000..]));
    }

    #[test]
    fn levels_remove_increasing_amounts_of_steady_noise() {
        let input = noise(0.06, 48_000 * 3);
        let tail = |l| {
            let o = run(48_000.0, l, &input);
            rms(&o[o.len() / 2..])
        };
        let (off, low, med, high) = (tail(NoiseLevel::Off), tail(NoiseLevel::Low), tail(NoiseLevel::Medium), tail(NoiseLevel::High));
        assert!(off > low && low > med && med > high, "off {off} low {low} medium {med} high {high}");
        assert!(high < off * 0.1, "High removes at least 20 dB of fan-like noise: {off} -> {high}");
        assert!(low < off * 0.6 && low > off * 0.4, "Low takes off about 6 dB: {off} -> {low}");
    }

    #[test]
    fn noise_test_records_both_versions() {
        let mut c = MicChain::new(48_000.0);
        c.set_level(NoiseLevel::Off);
        c.start_test(500);
        assert!(c.testing());
        c.push(noise(0.05, 48_000));
        let t = c.take_test().expect("finished");
        assert_eq!((t.original.len(), t.cleaned.len(), t.level), (4_000, 4_000, NoiseLevel::Medium));
        assert!(rms(&t.cleaned[2_000..]) < rms(&t.original[2_000..]));
        assert!(!c.testing());
        // A long test cut short: limit_test ends it at once with what is there.
        c.start_test(20_000);
        c.push(noise(0.05, 24_000));
        c.limit_test(5_000);
        assert!(c.testing(), "under 5 s recorded: keeps going");
        c.push(noise(0.05, 48_000 * 5));
        assert_eq!(c.take_test().map(|t| t.original.len()), Some(40_000), "stops at the new 5 s limit");
        c.start_test(20_000);
        c.push(noise(0.05, 48_000));
        c.limit_test(0);
        let t = c.take_test().expect("ended on release");
        assert!((7_000..=8_000).contains(&t.original.len()), "{}", t.original.len());
    }
}
