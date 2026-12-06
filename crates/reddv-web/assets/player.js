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

/*
 * RedDV audio player: 20 ms frames with the 4-byte header of
 * docs/REMOTE-API.md (kind, codec, sequence): PCM (8 kHz 16-bit) or Opus,
 * decoded with WebCodecs where the browser has it. Frames are scheduled back
 * to back after a smoothing buffer; a late frame restarts the schedule one
 * buffer ahead, and gaps in the sequence play as silence.
 */
(function (global) {
  'use strict';
  var PCM_RATE = 8000;
  /* Opus is decoded at its native rate; the player follows whatever rate the decoder gives. */
  var OPUS_CONFIG = { codec: 'opus', sampleRate: 48000, numberOfChannels: 1 };

  // Level meters (the station's reddv_core::level, the same rules): each 20 ms
  // frame's RMS in dBFS (silence -90), rising at once and falling back at
  // 40 dB/s from the time since the last frame; the bar is linear in dB from
  // -60 dBFS (empty) to 0 dBFS (full).
  function rmsDb(x) {
    var sum = 0;
    for (var i = 0; i < x.length; i++) sum += x[i] * x[i];
    var rms = x.length ? Math.sqrt(sum / x.length) : 0;
    return rms > 0 ? Math.max(-90, 20 * Math.log10(rms)) : -90;
  }
  function LevelMeter() { this.db = -90; this.at = 0; }
  /* `t` in seconds. */
  LevelMeter.prototype.dbAt = function (t) { return Math.max(-90, this.db - Math.max(0, t - this.at) * 40); };
  LevelMeter.prototype.push = function (db, t) { this.db = Math.max(this.dbAt(t), db); this.at = t; };
  LevelMeter.prototype.position = function (t) { return Math.max(0, Math.min(1, (this.dbAt(t) + 60) / 60)); };
  LevelMeter.prototype.reset = function () { this.db = -90; this.at = 0; };
  LevelMeter.rmsDb = rmsDb;
  global.RedLevelMeter = LevelMeter;

  function RedPlayer() {
    this.ctx = null; this.gain = null; this.next = 0; this.lastSeq = null;
    this.bufferS = 0.15; this.volume = 0.8;
    /* The RX meter: frames waiting to be heard, and the meter itself. */
    this.levels = []; this.meter = new LevelMeter();
    this.decoder = null; this.lastRate = PCM_RATE;
    /* Stutters: the schedule ran dry although the station sent without a pause. */
    this.onstutter = null; this.lastArrival = 0; this.stutters = [];
  }

  /* Whether this browser can decode Opus (WebCodecs). */
  RedPlayer.opusSupported = function () {
    if (!global.AudioDecoder || !global.EncodedAudioChunk) return Promise.resolve(false);
    return global.AudioDecoder.isConfigSupported(OPUS_CONFIG).then(function (r) { return !!r.supported; }, function () { return false; });
  };

  RedPlayer.prototype.enable = function () {
    if (!this.ctx) {
      var Ctx = global.AudioContext || global.webkitAudioContext;
      this.ctx = new Ctx();
      this.gain = this.ctx.createGain();
      this.gain.gain.value = this.volume;
      this.gain.connect(this.ctx.destination);
    }
    if (this.ctx.state === 'suspended') this.ctx.resume();
  };

  RedPlayer.prototype.disable = function () {
    if (this.ctx) { this.ctx.close(); this.ctx = null; this.next = 0; this.lastSeq = null; }
    this.levels = []; this.meter.reset();
    if (this.decoder) { try { this.decoder.close(); } catch (e) { /* closed */ } this.decoder = null; }
  };

  RedPlayer.prototype.setBuffer = function (ms) { this.bufferS = Math.max(0.06, Math.min(0.3, ms / 1000)); };
  RedPlayer.prototype.setVolume = function (v) { this.volume = v; if (this.gain) this.gain.gain.value = v; };

  RedPlayer.prototype.schedule = function (samples, rate) {
    var ctx = this.ctx; if (!ctx) return;
    var now = ctx.currentTime;
    // Late (or the first frame after a pause): start again one buffer ahead.
    if (this.next < now) this.next = now + this.bufferS;
    if (this.next > now + this.bufferS + 0.4) return;             // far ahead (tab was asleep): drop
    var b = ctx.createBuffer(1, samples.length, rate);
    b.getChannelData(0).set(samples);
    var s = ctx.createBufferSource();
    s.buffer = b; s.connect(this.gain); s.start(this.next);
    // The RX meter follows the audio as it plays: the frame's level counts
    // from the moment it is heard.
    this.levels.push({ at: this.next, db: rmsDb(samples) });
    if (this.levels.length > 100) this.levels.shift();
    this.next += samples.length / rate;
  };

  /* RX meter position 0-1: frames that have started playing, with the fall-back. */
  RedPlayer.prototype.meterPosition = function () {
    if (!this.ctx) return 0;
    var t = this.ctx.currentTime;
    while (this.levels.length && this.levels[0].at <= t) {
      var f = this.levels.shift();
      this.meter.push(f.db, f.at);
    }
    return this.meter.position(t);
  };

  RedPlayer.prototype.stutter = function () {
    var t = Date.now();
    this.stutters = this.stutters.filter(function (x) { return t - x < 10000; });
    this.stutters.push(t);
    if (this.stutters.length >= 3 && this.onstutter) { this.stutters = []; this.onstutter(); }
  };

  RedPlayer.prototype.silence = function (frames) {
    var n = Math.round(this.lastRate / 50);
    for (var g = 0; g < frames; g++) this.schedule(new Float32Array(n), this.lastRate);
  };

  RedPlayer.prototype.opus = function () {
    if (this.decoder) return this.decoder;
    var self = this;
    this.decoder = new global.AudioDecoder({
      output: function (data) {
        var out = new Float32Array(data.numberOfFrames);
        data.copyTo(out, { planeIndex: 0, format: 'f32-planar' });
        self.lastRate = data.sampleRate;
        self.schedule(out, data.sampleRate);
        data.close();
      },
      error: function () { self.decoder = null; },
    });
    this.decoder.configure(OPUS_CONFIG);
    return this.decoder;
  };

  /* One binary frame: header + payload. */
  RedPlayer.prototype.push = function (buf) {
    if (!this.ctx || buf.byteLength < 4) return;
    var v = new DataView(buf);
    var kind = v.getUint8(0);
    // Received audio; the station's own transmission (kind 3) unless this
    // device is the one talking (its voice would come straight back: feedback).
    if (kind !== 1 && !(kind === 3 && !this.skipOwnTx)) return;
    var codec = v.getUint8(1), seq = v.getUint16(2);
    var t = Date.now();
    var gap = this.lastSeq === null ? -1 : (seq - this.lastSeq - 1 + 65536) % 65536;
    // A stutter: the station sent this frame straight after the previous one
    // (no gap in the sequence; the station skips ahead after its own pauses,
    // such as between calls), yet it arrived after the schedule ran dry.
    if (gap === 0 && t - this.lastArrival < 600 && this.next > 0 && this.next < this.ctx.currentTime) this.stutter();
    this.lastArrival = t;
    if (gap > 0 && gap < 10) this.silence(gap);
    this.lastSeq = seq;
    if (codec === 1) {
      if (!global.AudioDecoder) return;
      var dec = this.opus();
      if (dec.state !== 'configured') return;
      dec.decode(new global.EncodedAudioChunk({ type: 'key', timestamp: seq * 20000, data: new Uint8Array(buf, 4) }));
      return;
    }
    if (codec !== 0) return;
    var n = (buf.byteLength - 4) >> 1, out = new Float32Array(n);
    for (var i = 0; i < n; i++) out[i] = v.getInt16(4 + i * 2, true) / 32768;
    this.lastRate = PCM_RATE;
    this.schedule(out, PCM_RATE);
  };

  global.RedPlayer = RedPlayer;
})(window);
