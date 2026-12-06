# Architecture

```
┌──────────── ui/ (HTML/CSS/JS) ────────────┐
│ renders Snapshot, sends Command           │
└───────▲──────────────────────┬────────────┘
        │ "snapshot" event     │ invoke("command", …)
┌───────┴──────────────────────▼────────────┐
│ crates/reddv-app (Tauri shell)            │
│ Mutex<Session>, 20 ms ticker, window prefs│
└───────▲──────────────────────┬────────────┘
        │ snapshot()           │ command(cmd, now) / tick(now)
┌───────┴──────────────────────▼────────────┐
│ crates/reddv-core :: Session              │
│  Config (INI) · UserSettings (JSON)       │
│  DeviceRuntime ── AMBE / MMDVM framing    │
│  DmrClient (sans-IO) · reflector links    │
│  activity, station, Lastheard, call log   │
└───────▲──────────────────────┬────────────┘
        │ transport traits     │
┌───────┴──────────────────────▼────────────┐
│ Backend: SimBackend (milestone 1)         │
│          HardwareBackend (placeholder)    │
└───────────────────────────────────────────┘
```

## Principles

- **The core has no UI and no I/O of its own.** `Session` takes a monotonic `now`
  in milliseconds on every call and reaches devices and networks only through
  the traits in `transport.rs`. Tests drive it with a virtual clock and
  in-process fixtures. The desktop shell drives it with `Instant` and a 20 ms timer.
- **Protocol code is sans-IO.** `dmr::DmrClient` and `ambe::Parser` take bytes in
  and return bytes and events out. The same code will run over real UDP and
  serial ports.
- **Fixtures speak the real wire formats.** The simulated AMBE vocoder, radio
  modem and DMR master parse and answer real packets, so a simulated call
  exercises the RPTL/RPTK/RPTC sign-in, keepalives, `DMRD` envelopes and AMBE
  control replies.
- **There are two settings stores.** The INI holds station
  identity, ports and credentials. It is reloaded on
  device-on. The JSON
  user store holds operator selections and is never touched by an INI reload.

## Key types

| Type | Role |
| --- | --- |
| `session::Session` | Owns everything; `command`, `tick`, `snapshot`, `save_config`. |
| `session::Command` | Serde-tagged enum the UI sends (`{"type":"setProtocol","mode":"DMR","on":true}`). |
| `session::Snapshot` | Complete render state; the UI keeps no state of its own. |
| `transport::{DevicePort, DatagramPort, ReflectorPort, Backend}` | Seams for real transports. |
| `sim::*` | Deterministic fixtures and `SimBackend`. |
| `dmr` | ASCII master sign-in, `DMRD` envelope, burst flags. |
| `ambe` | AMBE-3000 packet builder, stream parser, codec profiles. |
| `catalog` | Host-list, subscriber and talkgroup parsers; fixture data. |
| `ini`, `config`, `user_settings` | Settings and operator selections. |
| `dmr_coding` | ETSI DMR air interface: sync, slot type, BPTC, RS, full and embedded LC, voice bursts. |
| `homebrew` | Binary HomeBrew client (DMR+, FreeDMR, SystemX, ADN, TGIF, XLX) and the talkgroup options builder. |
| `bm_api` | BrandMeister API v2: profile, static talkgroups, drop dynamic, drop call. |
| `tgif_api` | TGIF Static Talkgroups API v1: state, add and remove statics, errors in the user's terms. |
| `talkgroups` | The Talkgroups panel for every DMR network: built from a session context outside the lock, requests carried out through an API or handed back as session commands. |
| `dstar`, `ysf`, `nxdn`, `reflector` | Reflector clients (DPlus/DCS, YSF/FCS, NXDN) and their radio coding. |
| `reflector_link` | Reflector clients over UDP as `ReflectorPort`s, and host resolution. |
| `aprs` | APRS-IS chat client. |
| `net`, `serial` | UDP and COM-port transports used by `HardwareBackend`. |
| `p25` | P25 reflector link: poll/unlink, LDU1/LDU2 voice records carrying IMBE, terminator; sans-IO client. |
| `iax2` | IAX2 (RFC 5456) call for AllStarLink: full/mini frames, information elements, call tokens, MD5 sign-in, retransmission, Key/Unkey Radio, G.711 μ-law; sans-IO. |
| `asl` | AllStarLink: AppAuth (ASL002) token request, node list and node database parsers, IAX call parameters. |
| `vafm` | VAFM v1 (Vexillum analog FM): 32-byte header, TCP framing, HELLO/WELCOME/AUTH session, voice streams; sans-IO. |
| `vex` | Vexillum reflectors from the list service's `vex.json`: per-mode instances, DMR module talkgroups 64001–64026. |
| `analog_link` | Analogue `ReflectorPort`s: `AslLink` (token on a background thread, then IAX2 over UDP) and `VafmLink` (UDP or TCP, Opus at 8 kHz). Audio crosses as `RefVoice::Pcm` / `tx_pcm`. |
| `update` | The Update menu: sources, format conversion, `.download` then replace, first-run download, development cache. |
| `reflist` | Readers for the list service's files (format version 1): reflector entries, modules, ports, YSF display names, DMR networks and password defaults. |
| `selfbuild` | The same lists built from their public sources (DVRef, the XLX directory, FreeSTAR, ADN Systems) for builds without the service's token. |
| `lists` | The RedDV list service: build token and callsign headers, Ed25519 check of `manifest.json` against the compiled-in keys, rollback check, SHA-256 per list, 403/429 handling. |
| `plugin` | Vocoder plugins ([PLUGIN-PROTOCOL.md](PLUGIN-PROTOCOL.md)): framing, manifests, the process link, the per-plugin client, the manager, and an in-process fake for tests. `Session` routes each codec to the hardware vocoder or a plugin. |

## Audio flow

- **Codec routing:** `Session::vocode_decode` / `vocode_encode` pick the provider per codec
  (hardware vocoder or a plugin). Plugin output joins the same PCM and
  frame queues.
- **Receive:** network burst → AMBE frames → vocoder (`DeviceRuntime::decode_voice`) → PCM →
  `Session::take_pcm` → speaker (cpal) and browser monitor. These run on the shell's session thread.
- **Transmit:** microphone (cpal) → `Session::feed_mic` (meter, VOX) → vocoder encode →
  `service_tx` → ETSI bursts → master.
- **Analogue (no vocoder):** received `RefVoice::Pcm` blocks join the plugin PCM queue with the
  mode's speaker gain; while transmitting, microphone blocks (mode mic gain) queue in
  `analog_tx` and `service_ref_tx` hands them to the link's `tx_pcm`.
