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

//! DMR coding test vectors: voice link control, embedded link control and
//! colour-code handling, from captured network traffic.

use reddv_core::dmr::{ambe_blocks, BurstKind};
use reddv_core::dmr_coding::*;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Splits a 34-byte modem payload into its status byte and the burst.
fn fixture(s: &str) -> (u8, Burst) {
    let v = hex(s);
    assert_eq!(v.len(), 34);
    (v[0], v[1..].try_into().unwrap())
}

const GROUP_HEADER: &str = "410222096C13E40E98500077C0447D5D7F77FD757E334C1530121008805401968289";
const PRIVATE_HEADER: &str = "41424609E712460FA854707E80447D5D7F77FD757E336C140817800A805211B082AC";
const GROUP_TERM: &str = "42024D09B813540EE050707760447D5D7F77FD757E32581608157004C05C018F82BA";
const PRIVATE_TERM: &str = "424229093312F60FD054007E20447D5D7F77FD757E3278173010E006C05A11A9829F";

fn reference_tx(private: bool) -> VoiceTx {
    let mut tx = VoiceTx::new(1234567, 91, private, 1);
    tx.slot_type_style = SlotTypeStyle::Captured;
    tx
}

#[test]
fn header_and_terminator_reproduce_captured_vectors() {
    for (private, header, term) in [
        (false, GROUP_HEADER, GROUP_TERM),
        (true, PRIVATE_HEADER, PRIVATE_TERM),
    ] {
        let tx = reference_tx(private);
        let (status, burst) = fixture(header);
        assert_eq!(status, 0x41);
        assert_eq!(tx.header(), burst, "header private={private}");
        let (status, burst) = fixture(term);
        assert_eq!(status, 0x42);
        assert_eq!(tx.terminator(), burst, "terminator private={private}");
    }
}

#[test]
fn etsi_style_differs_only_in_slot_type() {
    for (private, s, kind) in [
        (false, GROUP_HEADER, LcKind::Header),
        (true, PRIVATE_HEADER, LcKind::Header),
        (false, GROUP_TERM, LcKind::Terminator),
        (true, PRIVATE_TERM, LcKind::Terminator),
    ] {
        let (_, captured) = fixture(s);
        let tx = VoiceTx::new(1234567, 91, private, 1);
        let ours = match kind {
            LcKind::Header => tx.header(),
            LcKind::Terminator => tx.terminator(),
        };
        let diff: Vec<usize> = (0..264)
            .filter(|&i| ((ours[i / 8] ^ captured[i / 8]) >> (7 - i % 8)) & 1 == 1)
            .collect();
        assert!(
            diff.iter()
                .all(|&i| (98..108).contains(&i) || (156..166).contains(&i)),
            "{diff:?}"
        );
        let slot = SlotType::read(&ours).unwrap();
        assert_eq!(slot.data_type, kind.data_type());
        assert_eq!(slot.color_code, 1);
    }
}

#[test]
fn fixtures_decode_with_fec_validation() {
    for (s, kind, private) in [
        (GROUP_HEADER, LcKind::Header, false),
        (PRIVATE_HEADER, LcKind::Header, true),
        (GROUP_TERM, LcKind::Terminator, false),
        (PRIVATE_TERM, LcKind::Terminator, true),
    ] {
        let (_, burst) = fixture(s);
        assert_eq!(detect_sync(&burst, 0), Some(Sync::MsData));
        let d = decode_lc_burst(&burst).unwrap();
        assert_eq!(d.kind, kind);
        assert_eq!(d.color_code, 1);
        assert_eq!(d.lc, Lc::new(1234567, 91, private));

        let mut rx = VoiceRx::new();
        rx.color_code = Some(1);
        let bk = match kind {
            LcKind::Header => BurstKind::Header,
            LcKind::Terminator => BurstKind::Terminator,
        };
        let ev = rx.push(bk, &burst);
        match (kind, ev) {
            (LcKind::Header, RxEvent::Header(d)) | (LcKind::Terminator, RxEvent::Terminator(d)) => {
                assert_eq!(d.lc.src, 1234567)
            }
            (_, ev) => panic!("unexpected {ev:?}"),
        }
        rx.color_code = Some(2);
        assert_eq!(rx.push(bk, &burst), RxEvent::Invalid);
    }
}

#[test]
fn damaged_fixture_is_repaired_or_rejected() {
    let (_, burst) = fixture(GROUP_HEADER);
    let mut one = burst;
    one[4] ^= 0x08;
    assert_eq!(
        decode_lc_burst(&one).unwrap().lc,
        Lc::new(1234567, 91, false)
    );
    // Wipe a whole info byte range: BPTC cannot repair it.
    let mut wiped = burst;
    for b in &mut wiped[0..6] {
        *b ^= 0xFF;
    }
    assert_eq!(decode_lc_burst(&wiped), None);
}

const EMB_LC: [u8; 9] = [0x03, 0x00, 0x00, 0x00, 0x00, 0x5B, 0x12, 0xD6, 0x87];
const EMB_FRAGS: [[u8; 4]; 4] = [
    [0x03, 0x09, 0x0F, 0x00],
    [0x0C, 0x0C, 0x81, 0x87],
    [0x03, 0x1E, 0x36, 0x8D],
    [0x96, 0xA0, 0x39, 0xAA],
];

#[test]
fn embedded_lc_fixture() {
    assert_eq!(embedded_checksum(&EMB_LC), 27);
    assert_eq!(embedded_lc_encode(&EMB_LC), EMB_FRAGS);
    assert_eq!(embedded_lc_decode(&EMB_FRAGS), Some(EMB_LC));

    // First wire bit flipped: repaired.
    let mut f = EMB_FRAGS;
    f[0][0] ^= 0x80;
    assert_eq!(embedded_lc_decode(&f), Some(EMB_LC));

    // Wire bits 0 and 8 both land in row 0: a detected double error.
    let mut f = EMB_FRAGS;
    f[0][0] ^= 0x80;
    f[0][1] ^= 0x80;
    assert_eq!(embedded_lc_decode(&f), None);

    // Fragment 3 omitted (zero).
    let mut f = EMB_FRAGS;
    f[2] = [0; 4];
    assert_eq!(embedded_lc_decode(&f), None);
}

fn emb(lcss: Lcss) -> Option<Emb> {
    Some(Emb {
        color_code: 1,
        pi: false,
        lcss,
    })
}

fn feed_superframe(c: &mut EmbeddedCollector, skip: Option<u8>) -> Option<[u8; 9]> {
    let lcss = [
        Lcss::First,
        Lcss::Continuation,
        Lcss::Continuation,
        Lcss::Last,
    ];
    let mut out = None;
    for pos in 1..=4u8 {
        if Some(pos) == skip {
            continue;
        }
        let r = c.push(
            pos,
            emb(lcss[pos as usize - 1]),
            EMB_FRAGS[pos as usize - 1],
        );
        if pos == 4 {
            out = r;
        } else {
            assert_eq!(r, None);
        }
    }
    out
}

#[test]
fn collector_does_not_reuse_stale_fragments() {
    let mut c = EmbeddedCollector::new();
    assert_eq!(feed_superframe(&mut c, None), Some(EMB_LC));
    // Burst F, then the next superframe's sync.
    assert_eq!(c.push(5, emb(Lcss::Single), [0; 4]), None);
    c.reset();
    // Each missing fragment in the repeat prevents validation.
    for missing in 1..=4u8 {
        assert_eq!(feed_superframe(&mut c, Some(missing)), None, "{missing}");
        c.reset();
        assert_eq!(feed_superframe(&mut c, None), Some(EMB_LC));
    }
    // Without a sync in between, a missing fragment still fails.
    assert_eq!(feed_superframe(&mut c, None), Some(EMB_LC));
    assert_eq!(feed_superframe(&mut c, Some(3)), None);
    // A fragment with the wrong LCSS for its position is not used.
    let mut c = EmbeddedCollector::new();
    c.push(1, emb(Lcss::First), EMB_FRAGS[0]);
    c.push(2, emb(Lcss::Continuation), EMB_FRAGS[1]);
    c.push(3, emb(Lcss::Last), EMB_FRAGS[2]);
    assert_eq!(c.push(4, emb(Lcss::Last), EMB_FRAGS[3]), None);
    // An EMB that failed to decode is not used.
    let mut c = EmbeddedCollector::new();
    c.push(1, emb(Lcss::First), EMB_FRAGS[0]);
    c.push(2, None, EMB_FRAGS[1]);
    c.push(3, emb(Lcss::Continuation), EMB_FRAGS[2]);
    assert_eq!(c.push(4, emb(Lcss::Last), EMB_FRAGS[3]), None);
}

#[test]
fn voice_tx_superframe_and_rx_round_trip() {
    let mut tx = VoiceTx::new(1234567, 91, true, 1);
    let mut rx = VoiceRx::new();
    rx.color_code = Some(1);
    assert!(matches!(
        rx.push(BurstKind::Header, &tx.header()),
        RxEvent::Header(_)
    ));

    let frames = |n: u8| -> [[u8; 9]; 3] { [[n; 9], [n.wrapping_add(1); 9], [!n; 9]] };
    let mut lcs = 0;
    for n in 0..18u8 {
        let (kind, burst) = tx.voice(frames(n));
        let expect = match n % 6 {
            0 => BurstKind::VoiceSync,
            k => BurstKind::Voice(k),
        };
        assert_eq!(kind, expect);
        assert_eq!(ambe_blocks(&burst), frames(n));
        match n % 6 {
            0 => assert_eq!(detect_sync(&burst, 0), Some(Sync::MsVoice)),
            k @ 1..=4 => {
                let (cw, frag) = read_embedded(&burst);
                assert_eq!(frag, EMB_FRAGS[k as usize - 1]);
                assert_eq!(Emb::decode(cw).unwrap().color_code, 1);
            }
            _ => assert_eq!(read_embedded(&burst), (0x11E2, [0; 4])),
        }
        match rx.push(kind, &burst) {
            RxEvent::Voice {
                frames: f,
                embedded_lc,
            } => {
                assert_eq!(f, frames(n));
                if n % 6 == 4 {
                    assert_eq!(embedded_lc, Some(Lc::new(1234567, 91, true)));
                    lcs += 1;
                } else {
                    assert_eq!(embedded_lc, None);
                }
            }
            ev => panic!("unexpected {ev:?}"),
        }
    }
    assert_eq!(lcs, 3);
    match rx.push(BurstKind::Terminator, &tx.terminator()) {
        RxEvent::Terminator(d) => assert_eq!(d.data_type, data_type::TERMINATOR_WITH_LC),
        ev => panic!("unexpected {ev:?}"),
    }
}

#[test]
fn colour_code_rewrite_pairs_match_emb() {
    // Pairs from a captured colour-code rewrite for flags 10..50.
    let pairs = [0x1391u16, 0x1774, 0x1774, 0x1507, 0x11E2];
    let mut tx = VoiceTx::new(1, 2, false, 1);
    tx.voice([[0; 9]; 3]);
    for want in pairs {
        let (_, b) = tx.voice([[0; 9]; 3]);
        assert_eq!(read_embedded(&b).0, want);
    }
}
