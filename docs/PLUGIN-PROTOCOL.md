# RedDV vocoder plugin protocol, version 1

This document is the complete contract between RedDV (the **host**) and a **vocoder plugin**.
A plugin is a separate program that turns 8 kHz PCM audio into codec frames and back. RedDV
starts it, talks to it over its standard input and output, and stops it. Nothing else is shared:
no linking, no shared memory, no files. A plugin can therefore carry any licence, including
GPL-3.0, without affecting RedDV.

A plugin may offer one codec or many. RedDV can run several plugins at once. They stack: the
host builds one list of every codec from every plugin, plus any hardware vocoder (ThumbDV,
BAO3000, AMBEserver). The operator chooses which provider vocodes each codec, and can switch
providers on and off while RedDV runs.

Key words: **must**, **should** and **may** carry their usual specification meanings.

---

## 1. Installing a plugin

Each plugin lives in its own folder under one of the two RedDV plugins folders:

```
<RedDV data folder>/plugins/<plugin-id>/reddv-plugin.json
<RedDV data folder>/plugins/<plugin-id>/<the executable and anything it needs>
```

- **For every user of the PC (the default for plugin installers):** `plugins/` beside
  `reddv.exe`, for example `C:\Program Files\RedDV\plugins\g4klx-imbe\` (writing there
  needs an administrator).
- **For one user:** `<RedDV data folder>/plugins/`. The data folder is `%LOCALAPPDATA%\RedDV`
  on Windows, `~/.local/share/RedDV` on Linux and `~/Library/Application Support/RedDV` on
  macOS, so a typical install is `%LOCALAPPDATA%\RedDV\plugins\g4klx-imbe\`.

RedDV reads both. If the same plugin `id` is in both, the user's copy runs, so one user can
try a newer build without changing it for everyone. RedDV only runs executables named by a
manifest. It never runs a loose `.exe` it finds in a folder. The folder name should be the
manifest's `id`. RedDV picks up a newly installed plugin when it next starts.

### 1.0 Windows plugin installers

- **Find RedDV:** read `HKLM\Software\RedDV`, value `InstallDir`, in the 64-bit registry view
  (NSIS: `SetRegView 64`). Without it, use `$PROGRAMFILES64\RedDV`. If `reddv.exe` is not
  there, say RedDV must be installed first and let the user browse. Never use
  `Program Files (x86)` or the 32-bit registry view.
- **Install** (administrator) into `<InstallDir>\plugins\<plugin-id>\` and write nothing
  else: not RedDV's files, other plugins' folders or any user's data folder. Upgrades replace
  the files in place; if the plugin executable is in use, ask the user to close RedDV and retry.
  Afterwards, tell the user to restart RedDV.
- **Uninstall:** register `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\RedDV-plugin-<plugin-id>`
  (64-bit view; DisplayName, DisplayVersion, Publisher, UninstallString, InstallLocation). The
  uninstaller removes only `plugins\<plugin-id>\` and never `plugins\` itself; the operator's
  per-plugin settings in RedDV are kept.
- RedDV's own uninstaller removes `plugins\` only when it is empty, so plugins survive a RedDV
  upgrade or reinstall.

### 1.1 Manifest: `reddv-plugin.json`

```json
{
  "id": "g4klx-imbe",
  "name": "IMBE vocoder (G4KLX)",
  "exec": "reddv-imbe.exe",
  "args": [],
  "manifest": 1
}
```

| Field | Required | Meaning |
| --- | --- | --- |
| `manifest` | yes | Manifest format version. Use `1`. |
| `id` | yes | Stable identifier: lowercase letters, digits and `-`, at most 32 characters. The operator's settings are keyed by it, so never change it between releases. It must be unique among installed plugins; RedDV ignores a second plugin with the same id and says so. |
| `name` | yes | Display name used before the handshake. The handshake's `name` replaces it. |
| `exec` | yes | Executable path, relative to the manifest's folder. Absolute paths are allowed but discouraged. On Linux the file must be executable. |
| `exec_windows`, `exec_linux`, `exec_macos` | no | Per-platform overrides of `exec`, for a folder that holds several builds. |
| `args` | no | Extra command-line arguments, added after `--reddv-plugin`. |

RedDV starts the plugin as `<exec> --reddv-plugin [args…]`, with the working directory set to
the manifest's folder. Without `--reddv-plugin` the program may do anything else it likes, for
example act as a command-line tool, so one binary can serve both uses.

On Windows RedDV starts the process with no console window.

---

## 2. Transport

- **Requests** go from host to plugin on the plugin's **stdin**.
- **Replies and notices** go from plugin to host on the plugin's **stdout**.
- **stdout carries protocol frames only.** Any stray text breaks framing, and RedDV then
  stops the plugin. Write diagnostics to **stderr** instead: RedDV shows the last 100 lines in
  the plugin's status panel. Use the `LOG` message (§4.9) for anything the operator should see.
- All integers are **little-endian**.
- The plugin must flush stdout after every frame. Buffered output that sits unflushed counts
  as a timeout.
- When stdin closes (end of file), the plugin must exit promptly.

### 2.1 Frame layout

```
offset  size  field
0       4     length   u32: number of bytes after this field (8 + payload length)
4       1     type     message type (§4)
5       1     flags    0 in version 1; receivers ignore unknown bits
6       2     channel  u16: codec channel (§3), 0 when not channel-specific
8       4     seq      u32: request id, chosen by the sender of a request
12      n     payload  type-specific
```

- `length` must be between 8 and 65,544 (a payload of at most 65,536 bytes). A host that
  receives anything else stops the plugin. A plugin that receives it should exit.
- **Control messages** (handshake, open, close, errors, logs, ping) carry a UTF-8 JSON object
  as the payload. Unknown JSON fields must be ignored, so either side can add fields without a
  version change.
- **Voice messages** (encode and decode) carry binary payloads (§4.5–4.6).

### 2.2 Requests and replies

- Every request gets **exactly one** reply: either its matching reply type or `ERROR`.
- The reply carries the request's `seq` and `channel`.
- On a given channel, replies must come back **in request order**. A plugin may work on
  different channels in parallel and reply in any order across channels.
- The host pipelines up to 8 requests per channel without waiting. The plugin must accept
  them and queue them.
- `LOG` notices may be sent at any time with `seq` 0. They are not replies.

### 2.3 Timing

| Limit | Value | What the host does when it is exceeded |
| --- | --- | --- |
| Handshake reply after the process starts | 5 s | The plugin is marked failed and restarted later. |
| Reply to any other request | 1 s | Counted as a timeout. Three in a row: the plugin is marked failed, stopped and restarted. |
| Restart backoff after a failure | 2, 4, 8 … 60 s | Applies to crashes, protocol errors and timeouts. A plugin that the operator restarts by hand starts at once. |
| Exit after `SHUTDOWN` or end of stdin | 1 s | The process is killed. |

A voice frame is 20 ms of audio. To keep up in real time, a plugin should answer `ENCODE`
and `DECODE` in well under 20 ms on average; under 5 ms is a good target. The status panel
shows the measured average latency.

---

## 3. Channels

A **channel** is one independent codec instance with its own state: one encoder, or one
decoder, or both. The host chooses channel numbers 1–65535 and opens each channel with `OPEN`
before using it. RedDV normally keeps one decode channel (receive audio) and one encode
channel (transmit audio) open per codec it is using. Full duplex therefore needs at least two
channels for one codec.

- A plugin must support at least the number of channels it declares in `maxChannels` (§4.2).
- Channels are independent: a reset or close of one must not affect another.
- The host sends `RESET` at the start of every call, so state from the previous call (for
  example the decoder's history) does not affect the next one.

---

## 4. Messages

| Type | Name | Direction | Payload |
| --- | --- | --- | --- |
| `0x01` | HELLO | host → plugin | JSON |
| `0x81` | HELLO_ACK | plugin → host | JSON |
| `0x02` | OPEN | host → plugin | JSON |
| `0x82` | OPENED | plugin → host | JSON |
| `0x03` | CLOSE | host → plugin | none |
| `0x83` | CLOSED | plugin → host | none |
| `0x04` | RESET | host → plugin | none |
| `0x84` | RESET_DONE | plugin → host | none |
| `0x10` | ENCODE | host → plugin | binary PCM |
| `0x90` | ENCODED | plugin → host | binary frame |
| `0x11` | DECODE | host → plugin | binary frame |
| `0x91` | DECODED | plugin → host | binary PCM |
| `0x20` | PING | host → plugin | JSON (may be `{}`) |
| `0xA0` | PONG | plugin → host | JSON |
| `0x0F` | SHUTDOWN | host → plugin | none (no reply) |
| `0x30` | LOG | plugin → host | JSON (not a reply) |
| `0x7F` | ERROR | plugin → host | JSON |

A plugin must answer any request type it does not know with `ERROR` code `unsupported`,
never by exiting. Types `0x40`–`0x6F` and `0xC0`–`0xEF` are reserved for future versions.

### 4.1 HELLO (host → plugin), channel 0

```json
{ "protocol": [1, 1], "host": "RedDV", "hostVersion": "0.1.0" }
```

`protocol` is the inclusive range of protocol versions the host speaks. It is always the first
message the host sends.

### 4.2 HELLO_ACK (plugin → host)

```json
{
  "protocol": 1,
  "name": "IMBE vocoder (G4KLX)",
  "version": "1.0.0",
  "vendor": "VK2AMV",
  "license": "GPL-3.0-or-later",
  "source": "https://example.org/reddv-imbe",
  "maxChannels": 4,
  "codecs": [
    { "id": "imbe-p25", "encode": true, "decode": true }
  ]
}
```

| Field | Required | Meaning |
| --- | --- | --- |
| `protocol` | yes | The version the plugin will speak; it must lie inside the host's range. If none overlaps, reply `ERROR` code `version` instead. |
| `name`, `version` | yes | Shown to the operator. |
| `vendor`, `license`, `source` | should | Shown in the status panel. For a GPL plugin, `source` should be the URL of the corresponding source. |
| `maxChannels` | yes | Number of channels the plugin can have open at once (at least 2). |
| `codecs` | yes | Codecs offered (§5). An id the host doesn't recognise is listed in the status panel but never used. `encode` and `decode` say which directions the codec supports. |

### 4.3 OPEN (host → plugin) and OPENED (plugin → host)

`OPEN` on channel *n*:

```json
{ "codec": "imbe-p25", "direction": "decode", "options": {} }
```

- `direction` is `"encode"`, `"decode"` or `"both"`.
- `options` holds codec settings as string keys and values. Version 1 defines none, and a
  plugin must ignore keys it doesn't know. Future keys could include `"noiseSuppression": "on"`
  or a gain.
- Opening a channel number that is already open replaces it: the old state is discarded.

`OPENED` repeats the codec and states the frame size the plugin will use:

```json
{ "codec": "imbe-p25", "frameBytes": 11, "frameMs": 20 }
```

If the codec or direction isn't supported, or `maxChannels` is reached, reply `ERROR` with
code `unsupported_codec` or `no_channels`.

### 4.4 CLOSE / RESET (host → plugin)

These carry no payload and are answered with `CLOSED` and `RESET_DONE`.
- `RESET` clears the codec state of an open channel, as at the start of a new call.
- `CLOSE` frees the channel.
- Either one on a channel that isn't open is answered with `ERROR` code `no_channel`.

### 4.5 ENCODE (host → plugin) → ENCODED (plugin → host)

- **ENCODE payload:** `frameMs × 8` PCM samples, each a signed 16-bit little-endian integer,
  8,000 samples per second, mono. For every version 1 codec that is 160 samples (320 bytes).
- **ENCODED payload:** exactly one codec frame of `frameBytes` bytes, in the bit layout of §5.

### 4.6 DECODE (host → plugin) → DECODED (plugin → host)

- **DECODE payload:**

  ```
  offset  size  field
  0       1     frame flags: bit 0 = erased (the frame was lost or failed its checks)
  1       n     one codec frame, frameBytes bytes
  ```

  When bit 0 is set, the plugin should produce concealment audio, such as repeating or fading
  the previous frame, rather than decoding the bytes. The bytes may be zero.
- **DECODED payload:** `frameMs × 8` signed 16-bit little-endian samples.

### 4.7 PING (host → plugin) → PONG (plugin → host)

The host sends `PING` on channel 0 every 5 s while the plugin is otherwise idle, as a health
check. `PONG` may report anything useful, all of it optional:

```json
{ "channels": 2, "framesEncoded": 1200, "framesDecoded": 9000 }
```

### 4.8 SHUTDOWN (host → plugin)

SHUTDOWN has no reply. The plugin should finish any reply it is writing and exit within 1 s.
RedDV sends it when it closes, when the operator disables the plugin, and before a restart.

### 4.9 LOG (plugin → host)

```json
{ "level": "warn", "message": "Using the slow reference decoder" }
```

The `level` is `"debug"`, `"info"`, `"warn"` or `"error"`. The message is shown in the status
panel. A plugin should not send more than a few per second.

### 4.10 ERROR (plugin → host)

```json
{ "code": "unsupported_codec", "message": "This plugin does not offer ambe-dstar" }
```

| Code | Meaning |
| --- | --- |
| `version` | No common protocol version (HELLO). |
| `unsupported` | Unknown message type. |
| `unsupported_codec` | OPEN for a codec or direction the plugin doesn't offer. |
| `no_channels` | `maxChannels` reached. |
| `no_channel` | Request for a channel that isn't open. |
| `bad_payload` | Wrong payload size or malformed JSON. |
| `internal` | Anything else. The `message` should say what. |

An error answers its request: the channel stays usable unless the error was for its `OPEN`.

---

## 5. Codec registry

All codecs use 8 kHz mono 16-bit PCM and 20 ms frames in version 1. Each codec's frame is
defined so that **a plugin and a hardware vocoder are interchangeable**. Frames carry the same
bits, in the same order, as an AMBE-3000 chip running the same rate. Network framing,
interleaving and the mode's own forward error correction are always done by RedDV, never by
the plugin.

| id | Used by | Bits per frame / bytes | Definition |
| --- | --- | --- | --- |
| `ambe-dstar` | D-STAR | 72 / 9 | AMBE 2400 bps voice with 1200 bps FEC (3600 bps). The 9 bytes are those of an AMBE-3000 channel packet with rate-control words `0x0130 0x0763 0x4000 0x0000 0x0000 0x0048`. They are the voice bytes of a D-STAR voice frame. |
| `ambe2-dmr` | DMR | 72 / 9 | AMBE+2 2450 bps voice with 1150 bps FEC (3600 bps). Rate index 33, rate-control words `0x0431 0x0754 0x2400 0x0000 0x0000 0x6F48`. These are the 72-bit frames RedDV places three per DMR voice burst. |
| `ambe2-2450` | Fusion (V/D mode 2), NXDN | 49 / 7 | AMBE+2 2450 bps with no FEC. Rate index 34; RedDV sets it with the rate-control words `0x0431 0x0754 0x0000 0x0000 0x0000 0x7031`. Packed MSB first; the low 7 bits of byte 6 are zero. |
| `imbe-p25` | P25 Phase 1, Fusion VW | 88 / 11 | IMBE full-rate voice parameters (4400 bps) **without** FEC: the 88 bits of vectors û0–û7 (TIA-102.BABA), packed MSB first in vector order (û0: 12 bits, û1–û3: 12 bits each, û4–û6: 11 bits each, û7: 7 bits). These 11 bytes are what P25 network voice records carry. Fusion VW uses the same frames: RedDV adds and removes the 144-bit VW channel coding itself. |
| `codec2-3200` | M17 | 64 / 8 | Codec2 3200 bps mode, one 8-byte frame per 20 ms (160 samples at 8 kHz), exactly as the Codec2 library's `codec2_encode`/`codec2_decode` produce and take them in `CODEC2_MODE_3200`. An M17 voice-only packet (40 ms, 16 payload bytes) carries two of these: RedDV sends two 20 ms `ENCODE`s per packet, and splits a received payload into two `DECODE`s in order. The bytes are passed through untouched (no reordering or bit flipping). M17 has no per-frame quality figure on the network; RedDV sends a frame with the erased flag set for each frame of a lost packet (a gap in the M17 frame numbers, up to 1 s), so the plugin conceals it. M17 is always shown; without a running plugin offering `codec2-3200` its tile says *Codec2 plugin missing: install it to use M17* and its switch is disabled. |
| `codec2-1600` | M17 (voice+data) | 64 / 8 | Codec2 1600 bps mode, one 8-byte frame per **40 ms** (`frameMs` 40): `ENCODE` takes 320 samples (640 bytes) and `DECODED` returns 640 bytes. An M17 voice+data packet carries one of these in its first 8 payload bytes; the other 8 bytes are data, not voice. RedDV decodes received voice+data streams with it; it transmits voice-only (3200). Optional: without it, voice+data streams are silent. |

Plugins must not invent ids that clash with these. A vendor-specific codec must use an id
starting with `x-<vendor>-`.

### 5.1 Interoperability expectation

A plugin need not be bit-exact with DVSI hardware; software and hardware encoders differ. What
is required:
- **Interchangeable output:** frames from the plugin's encoder must decode correctly on real
  hardware, and frames from hardware must decode correctly on the plugin.
- **Clean conversion:** a 600 Hz sine at −12 dBFS, encoded and decoded, should come back as
  a clean 600 Hz tone after the first two frames. `plugin_check` measures the share of power
  in 40 ms windows at the strongest frequency between 550 and 650 Hz (5 Hz steps), because
  vocoders shift pitch a little: Codec2 returns the tone at about 614 Hz. Real AMBE hardware
  scores about 0.8 (ThumbDV and AMBEserver, measured 2026-11-24), and the check passes above
  0.6. For a 40 ms codec (`codec2-1600`) the check encodes 320-sample blocks.

RedDV's `plugin_check` tool tests this (§7).

---

## 6. What RedDV does with plugins

This section is informative. It describes the host so plugin authors know what to expect.

- **Discovery:** at start-up, and when the operator presses *Rescan*, RedDV reads every
  `plugins/*/reddv-plugin.json`. It starts each enabled plugin and runs the handshake.
  Operators can also add a manifest from another folder in Setup.
- **Providers:** each codec can have several providers:
  - the hardware vocoder, for the AMBE codecs it accepted at device-on;
  - every running plugin that offers the codec.
- **Choosing a provider:** for each codec the operator picks one provider or **Auto**. Auto
  uses the hardware vocoder when it offers the codec, then plugins in list order.
- **Switching providers on and off:** each provider can be turned off for one codec, for
  example to force DMR onto the ThumbDV. Changes apply from the next voice frame. A codec with
  no enabled provider has no audio, and RedDV warns when that mode is selected.
- **Software-only operation:** with Device set to *Software vocoder (plugins only)*, RedDV
  runs with no vocoder hardware at all.
- **P25 needs `imbe-p25`:** P25 is always shown. Without a running plugin offering `imbe-p25` its tile says *IMBE plugin missing: install it to use P25*, its switch is disabled, and the Plugins tab (always shown) carries the same notice.
- **Plugins tab:** lists each plugin with its name, version, licence, source link, state,
  average latency, codecs and recent log. It also shows the codec × provider table with the
  on/off switches and the provider choice.
- **Failures:** a plugin that crashes or stops answering is restarted with backoff. While it
  is down, Auto falls back to the next provider.

---

## 7. Checking a plugin

The RedDV repository includes a checker:

```
cargo run -p reddv-core --example plugin_check -- path/to/reddv-plugin.json
```

It runs these checks and reports pass or fail for each:
1. Handshake.
2. Every advertised codec: `OPEN` both directions; encode and decode 50 frames of a 600 Hz tone;
   check the frame and PCM sizes, the tone quality and the average latency.
3. `RESET`; an erased frame; `CLOSE`.
4. An unknown message type, which must get `ERROR`/`unsupported`.
5. `SHUTDOWN`, after which the plugin must exit within 1 s.

With `--hardware HOST:PORT` it also cross-checks the AMBE codecs against an AMBEserver or a
bridged ThumbDV: plugin encode → hardware decode, and hardware encode → plugin decode.

`reddv-testplugin` (in this repository) is a minimal plugin that speaks the whole protocol. It
is useful as a starting point for the framing code. It is **not** a real vocoder: it offers
only the test codec `x-reddv-test` unless started with `--codecs <ids>` for development, and
its audio is a test tone.

---

## 8. Example exchange

```
host → HELLO      ch 0 seq 1  {"protocol":[1,1],"host":"RedDV","hostVersion":"0.1.0"}
plug → HELLO_ACK  ch 0 seq 1  {"protocol":1,"name":"IMBE","version":"1.0.0","maxChannels":4,
                               "codecs":[{"id":"imbe-p25","encode":true,"decode":true}]}
host → OPEN       ch 1 seq 2  {"codec":"imbe-p25","direction":"decode","options":{}}
host → RESET      ch 1 seq 3
host → DECODE     ch 1 seq 4  00 + 11 bytes
host → DECODE     ch 1 seq 5  00 + 11 bytes          (pipelined)
plug → OPENED     ch 1 seq 2  {"codec":"imbe-p25","frameBytes":11,"frameMs":20}
plug → RESET_DONE ch 1 seq 3
plug → DECODED    ch 1 seq 4  320 bytes PCM
plug → DECODED    ch 1 seq 5  320 bytes PCM
host → SHUTDOWN   ch 0 seq 6
```

Bytes on the wire for the first `RESET` (length 8, type 04, flags 00, channel 1, seq 3):

```
08 00 00 00  04  00  01 00  03 00 00 00
```

---

## 9. Licensing note

RedDV and a plugin are separate programs that exchange plain audio data at arm's length. A
plugin under GPL-3.0 must ship its licence text and offer its complete corresponding source.
RedDV itself is unaffected and stays under its own licence. Don't distribute a plugin inside
the RedDV installer. Publish it separately, and point the `source` field in HELLO_ACK at its
source.
