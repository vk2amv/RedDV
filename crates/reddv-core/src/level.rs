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

//! Audio level meters (RX and TX in the activity panel).
//!
//! Each 20 ms frame's RMS in dBFS (`20·log10(rms / 32768)`, silence
//! [`FLOOR_DB`]): RMS rather than peaks, because speech peaks look much the
//! same in a quiet room and a noisy one while RMS shows the room noise with
//! the voice above it. VU-like ballistics: a louder frame shows at once, and
//! the reading falls back at [`FALL_DB_PER_S`], worked out from the time since
//! the last frame so it also falls when the audio stops. The bar is linear in
//! dB from −60 dBFS (empty) to 0 dBFS (full): speech around −30 dBFS RMS sits
//! about half way. The browser console's meters (console.js) follow the same
//! rules.

/// The reading for digital silence.
pub const FLOOR_DB: f32 = -90.0;
/// How fast the reading falls back.
pub const FALL_DB_PER_S: f32 = 40.0;
/// The bottom of the bar's scale.
pub const RANGE_DB: f32 = 60.0;

/// RMS level of 16-bit samples in dBFS (silence: [`FLOOR_DB`]).
pub fn rms_dbfs(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return FLOOR_DB;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let rms = (sum / samples.len() as f64).sqrt();
    if rms <= 0.0 {
        return FLOOR_DB;
    }
    ((20.0 * (rms / 32768.0).log10()) as f32).max(FLOOR_DB)
}

/// Bar position 0–1 for a level: −60 dBFS and below empty, 0 dBFS full.
pub fn position(db: f32) -> f32 {
    ((db + RANGE_DB) / RANGE_DB).clamp(0.0, 1.0)
}

/// A level with VU-like ballistics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelMeter {
    db: f32,
    at_ms: u64,
}

impl Default for LevelMeter {
    fn default() -> Self {
        LevelMeter { db: FLOOR_DB, at_ms: 0 }
    }
}

impl LevelMeter {
    /// One frame of audio at `now_ms`.
    pub fn push(&mut self, samples: &[i16], now_ms: u64) {
        self.push_db(rms_dbfs(samples), now_ms);
    }

    /// One frame's level at `now_ms`: rises at once, else the fall continues.
    pub fn push_db(&mut self, db: f32, now_ms: u64) {
        self.db = self.db_at(now_ms).max(db);
        self.at_ms = now_ms;
    }

    /// The reading at `now_ms`, fallen back since the last frame.
    pub fn db_at(&self, now_ms: u64) -> f32 {
        let fall = now_ms.saturating_sub(self.at_ms) as f32 / 1000.0 * FALL_DB_PER_S;
        (self.db - fall).max(FLOOR_DB)
    }

    /// The bar position 0–1 at `now_ms`.
    pub fn position_at(&self, now_ms: u64) -> f32 {
        position(self.db_at(now_ms))
    }

    pub fn reset(&mut self) {
        *self = LevelMeter::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: f64) -> Vec<i16> {
        (0..160).map(|i| (amplitude * (i as f64 * 0.3).sin()) as i16).collect()
    }

    #[test]
    fn rms_in_dbfs() {
        assert_eq!(rms_dbfs(&[0; 160]), FLOOR_DB);
        assert_eq!(rms_dbfs(&[]), FLOOR_DB);
        // A full-scale square wave is 0 dBFS; a sine at full scale about −3.
        assert!(rms_dbfs(&[32767; 160]).abs() < 0.01);
        let sine = rms_dbfs(&tone(32767.0));
        assert!((sine + 3.0).abs() < 0.2, "{sine}");
        // Speech-like −30 dBFS RMS sits about half way.
        assert!((position(-30.0) - 0.5).abs() < 1e-6);
        assert_eq!((position(-70.0), position(0.0), position(6.0)), (0.0, 1.0, 1.0));
    }

    #[test]
    fn rises_at_once_and_falls_at_40_db_per_second() {
        let mut m = LevelMeter::default();
        m.push_db(-20.0, 1000);
        assert_eq!(m.db_at(1000), -20.0);
        // Quieter frames do not pull it down faster than the fall.
        m.push_db(-80.0, 1100);
        assert!((m.db_at(1100) + 24.0).abs() < 1e-4);
        // Audio stops: it keeps falling, to the floor.
        assert!((m.db_at(1600) + 44.0).abs() < 1e-4);
        assert_eq!(m.db_at(10_000), FLOOR_DB);
        // A louder frame shows at once.
        m.push_db(-10.0, 1700);
        assert_eq!(m.db_at(1700), -10.0);
        assert!((m.position_at(1700) - 50.0 / 60.0).abs() < 1e-6);
    }
}
