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

//! Spoken link announcements ("Linked to D C S 0 0 1 B"), built from
//! prerecorded prompts. They are played locally only and never sent to a
//! reflector.
//!
//! Two banks hold the same clips:
//! - `voice/en_gb.pcm`: 8 kHz PCM, played on the speaker in every mode with
//!   no vocoder. Made once from the AMBE bank by the `voice_to_pcm` example.
//! - `voice/en_gb.ambe`: D-STAR AMBE frames, sent to a D-STAR modem so the
//!   radio itself says it.

/// One 20 ms D-STAR AMBE 3600×2400 frame.
pub type Frame = [u8; 9];

/// File name of the AMBE bank, in a `voice` folder.
pub const BANK_FILE: &str = "en_gb.ambe";
/// File name of the PCM bank, in a `voice` folder.
pub const PCM_FILE: &str = "en_gb.pcm";
/// Marker at the start of the PCM bank; the clips follow in `CLIPS` order,
/// 160 signed 16-bit little-endian samples per 20 ms frame.
pub const PCM_MARKER: &[u8; 4] = b"RPCM";
/// One 20 ms block of 8 kHz audio.
pub type Block = [i16; 160];
/// A name with more spoken characters than this is not read out: the
/// announcement says only "linked" (long YSF and VAFM names).
pub const MAX_SPOKEN_NAME: usize = 8;
/// The announcement starts this long after the link is acknowledged.
pub const LINKED_DELAY_MS: u64 = 750;
/// Frame cadence.
pub const FRAME_MS: u64 = 20;
/// Pause after "linked to" / "linking to", before the reflector name.
pub const LEAD_PAUSE_FRAMES: usize = 15; // 300 ms
/// Pause between the reflector and its module (`DCS001` … `B`).
pub const MODULE_PAUSE_FRAMES: usize = 12; // 240 ms
/// The D-STAR AMBE silence frame.
pub const SILENCE: Frame = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

/// Clip ranges in the bank: key, start frame, frame count. These are the
/// bank's own index (`assets/voice/en_GB.indx`). The bank has no clean
/// "to": the recordings after "linked"/"linking" run straight into "fred",
/// so `phrase` says "to" with the digit "2" clip instead.
/// `!` "linked to", `@` "not linked", `#` "linking to", `$` "is busy".
const CLIPS: [(char, usize, usize); 40] = [
    ('!', 2124, 19), ('@', 2194, 44), ('#', 2258, 31), ('$', 2350, 33), ('0', 85, 41),
    ('1', 144, 24), ('2', 186, 25), ('3', 229, 30), ('4', 278, 35), ('5', 331, 35),
    ('6', 384, 39), ('7', 441, 34), ('8', 494, 29), ('9', 541, 35), ('A', 804, 24),
    ('B', 850, 33), ('C', 898, 23), ('D', 933, 33), ('E', 990, 34), ('F', 1041, 34),
    ('G', 1093, 34), ('H', 1145, 40), ('I', 1204, 30), ('J', 1253, 35), ('K', 1307, 33),
    ('L', 1358, 30), ('M', 1406, 28), ('N', 1452, 30), ('O', 1500, 23), ('P', 1541, 32),
    ('Q', 1592, 39), ('R', 1648, 23), ('S', 1689, 33), ('T', 1742, 32), ('U', 1791, 35),
    ('V', 1845, 33), ('W', 1896, 38), ('X', 1953, 35), ('Y', 2007, 28), ('Z', 2060, 37),
];

#[derive(Debug, Clone)]
pub struct VoiceBank {
    frames: Vec<Frame>,
}

impl VoiceBank {
    /// Parse a bank: ASCII `AMBE` then nine-byte frames.
    pub fn parse(data: &[u8]) -> Option<VoiceBank> {
        let body = data.strip_prefix(b"AMBE")?;
        let frames: Vec<Frame> = body.chunks_exact(9).map(|c| c.try_into().unwrap()).collect();
        let needed = CLIPS.iter().map(|(_, s, n)| s + n).max().unwrap_or(0);
        (frames.len() >= needed).then_some(VoiceBank { frames })
    }

    /// Load `voice/en_gb.ambe` from the first folder that has a valid bank.
    pub fn load(dirs: &[std::path::PathBuf]) -> Option<VoiceBank> {
        dirs.iter().find_map(|d| std::fs::read(d.join(BANK_FILE)).ok().and_then(|b| Self::parse(&b)))
    }

    /// Frames for a prompt key (see `pieces`).
    pub fn phrase(&self, key: &str) -> Vec<Frame> {
        let mut out = Vec::new();
        for p in pieces(key) {
            match p {
                Piece::Clip(i) => {
                    let (_, start, count) = CLIPS[i];
                    out.extend_from_slice(&self.frames[start..start + count]);
                }
                Piece::Pause(n) => out.extend(std::iter::repeat_n(SILENCE, n)),
            }
        }
        out
    }
}

/// The PCM bank: each clip's decoded audio.
#[derive(Debug, Clone)]
pub struct PcmBank {
    clips: Vec<Vec<Block>>,
}

impl PcmBank {
    /// Parse `RPCM` then every clip in `CLIPS` order.
    pub fn parse(data: &[u8]) -> Option<PcmBank> {
        let body = data.strip_prefix(PCM_MARKER)?;
        let total: usize = CLIPS.iter().map(|(_, _, n)| n).sum();
        if body.len() != total * 320 {
            return None;
        }
        let mut blocks = body.chunks_exact(320).map(|c| {
            let mut b = [0i16; 160];
            for (i, s) in c.chunks_exact(2).enumerate() {
                b[i] = i16::from_le_bytes([s[0], s[1]]);
            }
            b
        });
        Some(PcmBank { clips: CLIPS.iter().map(|(_, _, n)| blocks.by_ref().take(*n).collect()).collect() })
    }

    /// Load `voice/en_gb.pcm` from the first folder that has a valid bank.
    pub fn load(dirs: &[std::path::PathBuf]) -> Option<PcmBank> {
        dirs.iter().find_map(|d| std::fs::read(d.join(PCM_FILE)).ok().and_then(|b| Self::parse(&b)))
    }

    /// Audio for a prompt key (see `pieces`).
    pub fn phrase(&self, key: &str) -> Vec<Block> {
        let mut out = Vec::new();
        for p in pieces(key) {
            match p {
                Piece::Clip(i) => out.extend_from_slice(&self.clips[i]),
                Piece::Pause(n) => out.extend(std::iter::repeat_n([0i16; 160], n)),
            }
        }
        out
    }
}

/// Build the PCM bank from the whole AMBE bank decoded in order (160 samples
/// per frame): keep only the clips (used by the `voice_to_pcm` example).
pub fn pcm_bank_from_decoded(pcm: &[i16]) -> Vec<u8> {
    let mut out = PCM_MARKER.to_vec();
    for (_, start, count) in CLIPS {
        for s in &pcm[start * 160..(start + count) * 160] {
            out.extend_from_slice(&s.to_le_bytes());
        }
    }
    out
}

/// A clip (index into `CLIPS`) or a pause in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Clip(usize),
    Pause(usize),
}

fn clip(k: char) -> Option<usize> {
    CLIPS.iter().position(|(c, _, _)| *c == k)
}

/// A prompt key as clips and pauses; characters with no clip are skipped.
/// `_` is the pause before a module. "linked" (`!`) and "linking" (`#`) are
/// followed by "two" (for "to") and a short pause; `%` is "linked" alone.
fn pieces(key: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    for c in key.chars() {
        match c {
            '_' => out.push(Piece::Pause(MODULE_PAUSE_FRAMES)),
            '%' => out.extend(clip('!').map(Piece::Clip)),
            _ => {
                let k = c.to_ascii_uppercase();
                let Some(i) = clip(k) else { continue };
                out.push(Piece::Clip(i));
                if matches!(k, '!' | '#') {
                    out.extend(clip('2').map(Piece::Clip));
                    out.push(Piece::Pause(LEAD_PAUSE_FRAMES));
                }
            }
        }
    }
    out
}

/// "Linked to …": `!` plus the reflector and module, a short pause (`_`)
/// between them (`DCS001 B` → `!DCS001_B`). A name with more than
/// `MAX_SPOKEN_NAME` letters and digits is only "linked" (`%`).
pub fn linked_key(target: &str) -> String {
    let spoken = target.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    if spoken > MAX_SPOKEN_NAME {
        return "%".into();
    }
    format!("!{}", target.split_whitespace().collect::<Vec<_>>().join("_"))
}

/// "Not linked".
pub const UNLINKED_KEY: &str = "@";

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> VoiceBank {
        // Frame i holds i in its first two bytes, so ranges can be checked.
        let mut d = b"AMBE".to_vec();
        for i in 0..2444u16 {
            let mut f = [0u8; 9];
            f[..2].copy_from_slice(&i.to_le_bytes());
            d.extend_from_slice(&f);
        }
        VoiceBank::parse(&d).unwrap()
    }

    #[test]
    fn linked_to_dcs001_b_plays_its_clips_in_key_order() {
        let p = bank().phrase(&linked_key("DCS001 B"));
        // "linked" 19, "two" 25, pause 15, D 33, C 23, S 33, 0 0 41 each, 1 24, pause 12, B 33.
        assert_eq!(p.len(), 19 + 25 + 15 + 33 + 23 + 33 + 41 * 2 + 24 + 12 + 33);
        let b = p.len() - 33;
        assert!(p[b - 12..b].iter().all(|f| *f == SILENCE), "the pause sits before the module");
        assert!(p[44..59].iter().all(|f| *f == SILENCE));
        let first = |f: &Frame| u16::from_le_bytes([f[0], f[1]]);
        assert_eq!(first(&p[0]), 2124); // "linked"
        assert_eq!(first(&p[19]), 186); // "two" standing in for "to"
        assert_eq!(first(&p[59]), 933); // D
        assert_eq!(first(&p[59 + 33 + 23 + 33]), 85); // first 0
        assert_eq!(first(&p[59 + 33 + 23 + 33 + 41]), 85); // second 0
        assert_eq!(first(p.last().unwrap()), 850 + 32); // end of B
    }

    #[test]
    fn long_names_only_say_linked() {
        assert_eq!(linked_key("M17-M17 C"), "!M17-M17_C");
        assert_eq!(linked_key("FCS00290"), "!FCS00290");
        assert_eq!(linked_key("AMERICA-LINK"), "%");
        let p = bank().phrase(&linked_key("EUROPELINK"));
        assert_eq!(p.len(), 19, "\"linked\" only, no \"to\" and no pause");
        assert_eq!(u16::from_le_bytes([p[0][0], p[0][1]]), 2124);
    }

    #[test]
    fn pcm_bank_holds_the_same_clips() {
        // Sample value = frame number, so clips can be checked.
        let decoded: Vec<i16> = (0..2444 * 160).map(|i| (i / 160) as i16).collect();
        let pcm = PcmBank::parse(&pcm_bank_from_decoded(&decoded)).unwrap();
        let p = pcm.phrase(&linked_key("DCS001 B"));
        let a = bank().phrase(&linked_key("DCS001 B"));
        assert_eq!(p.len(), a.len());
        assert_eq!(p[0][0], 2124);
        assert_eq!(p[19][0], 186);
        assert!(p[44..59].iter().all(|b| b.iter().all(|&x| x == 0)), "pauses are silence");
        assert_eq!(p.last().unwrap()[0], 850 + 32);
        assert!(PcmBank::parse(b"RPCM").is_none());
    }

    #[test]
    fn rejects_short_or_unmarked_banks() {
        assert!(VoiceBank::parse(b"AMBE").is_none());
        assert!(VoiceBank::parse(&[0u8; 26_734]).is_none());
    }

    #[test]
    fn the_shipped_bank_parses() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/voice").join(BANK_FILE);
        let b = VoiceBank::parse(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(b.frames.len(), 2444);
        assert_eq!(b.phrase(&linked_key("XLX001 E")).len(), 19 + 25 + 15 + 35 + 30 + 35 + 41 * 2 + 24 + 12 + 34);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/voice").join(PCM_FILE);
        let p = PcmBank::parse(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(p.phrase(&linked_key("XLX001 E")).len(), b.phrase(&linked_key("XLX001 E")).len());
    }
}
