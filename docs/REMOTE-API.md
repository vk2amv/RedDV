# RedDV remote API

**API version:** 1. **Status:** stable and built in full. This is the contract between RedDV and
every remote client: the browser console built into RedDV (the reference client) and the Android
app, RedDV Remote. Changes are additions (section 11). Design background:
[REMOTE-CONTROL.md](REMOTE-CONTROL.md).
Layout and required UI behaviour: [REMOTE-CONSOLE-UI.md](REMOTE-CONSOLE-UI.md).

Words in capitals (MUST, SHOULD, MAY) are requirements on clients and on RedDV.

## 1. Transport

* One port, one scheme (HTTPS by default; plain HTTP only behind a TLS proxy). Everything sits
  under the station's base URL: the public address from Setup when set (it may include a path,
  e.g. `https://example.com/reddv`), otherwise `https://<host>:<port>`. All paths below are
  relative to it.
* Two levels, separated by path so a proxy can gate them: **`/listen/`** and **`/control/`**.
  A control session can do everything a listen session can.
* Preferred: one **WebSocket** per session. Fallback when the upgrade fails (a proxy that does
  not pass WebSockets): **HTTP mode** (section 7). Clients MUST try WebSocket first and MUST
  show which mode they are in.
* Text is UTF-8 JSON, field names camelCase. Times are Unix milliseconds (UTC) unless noted.

### Paths

| Path | Method | Level | Purpose |
| --- | --- | --- | --- |
| `/listen/`, `/control/` | GET | – | The browser console (HTML). |
| `/{level}/api/info` | GET | none | Station facts before login (section 3). |
| `/{level}/api/login` | POST | none | Sign in (section 3). |
| `/{level}/api/logout` | POST | session | End the session. |
| `/control/api/release` | POST | session | Give control back now, without the grace hold; the remembered sign-in stays (the console's *Listen only*). |
| `/{level}/api/device/request` | POST | none | Ask the station to remember this device. |
| `/{level}/api/device/request/{id}` | GET | none | Poll that request. |
| `/control/api/enrol` | POST | none | App enrolment (section 3a). |
| `/{level}/api/challenge` | POST | none | A challenge for an app device to sign (section 3a). |
| `/{level}/ws` | GET (Upgrade) | session | The WebSocket (section 4). |
| `/{level}/events` | GET | session | HTTP mode: server-sent events (section 7). |
| `/{level}/audio` | GET | session | HTTP mode: received audio stream. |
| `/{level}/send` | POST | session | HTTP mode: client messages (JSON). |
| `/control/mic` | POST | control | HTTP mode: microphone audio chunks. |
| `/{level}/invite` | GET | none | Invite landing page (key in the fragment). |

`{level}` is `listen` or `control`.

## 2. Credentials and session tokens

* **Session token:** returned by login; an opaque string. Browsers receive it as a cookie
  (`reddv_listen` scoped to `/listen/`, `reddv_control` scoped to `/control/`; `HttpOnly`,
  `Secure` on HTTPS, `SameSite=Strict`). Apps send `Authorization: Bearer <token>`. RedDV
  accepts either.
* **Device key:** a long random secret identifying a registered browser device, obtained from
  an invite or an approved request. Browsers keep it in local storage for the station's origin.
  Sent at login as `deviceKey`.
* **Remembered sign-in:** with `remember: true` a successful browser login also returns a
  remember token (cookie `reddv_control_remember`, `HttpOnly`, scoped to `/control/`). Valid 72 h
  from its last use and at most 30 days from the full login; sent as `remembered` to sign in
  without credentials.
* **App devices** do not use device keys or remember tokens: they sign challenges with a
  hardware-keystore key (section 3a).
* Invite links: `<base>/{level}/invite#k=<key>&fp=<sha256>&id=<instanceId>`. The key is in the
  URL fragment so it never reaches proxy or server logs; the page (or app) posts it. `fp` is the
  SHA-256 fingerprint of RedDV's own certificate (absent with a CA certificate: then validate
  normally). `id` is present for control invites. An app MAY register for these links.

## 3. Sign-in

### `GET /{level}/api/info`

```json
{
  "api": 1,
  "station": "VK2ABC",
  "version": "0.1.0",
  "level": "control",
  "auth": "device+pin",
  "instanceId": "48213907",
  "privateClient": true,
  "tls": "on",
  "enabled": true,
  "pinHere": true,
  "remember": true
}
```

* `auth`: `open`, `pin`, `password`, `devices` (listen); `pin`, `password`, `device`,
  `device+pin`, `device+password` (control); `+totp` follows a password method when an
  authenticator code is required too (e.g. `password+totp`).
* `openHere`: false when the level is open but not to this client's address (open listening is
  private-network only unless the station allows it from the internet).
* `instanceId`: present only for control and only when the client is on a private network
  (clients pre-fill it); otherwise the user types it.
* `tls`: `on` (HTTPS served by RedDV: with its own certificate the invite's `fp` is the one to
  pin; with an installed CA certificate the invite has no `fp` and clients validate normally) or
  `none` (plain HTTP, behind a TLS proxy).
* Control only: `enabled` (false: remote control is off at the station; sign-in answers
  `notAllowed`), `pinHere` (false when the level is PIN-only and this client is not on a private
  network), `remember` (the level offers Remember me). `auth` gains `+totp` after `password`
  when an authenticator code follows it (e.g. `device+password+totp`).

### `POST /{level}/api/login`

```json
{ "instanceId": "48213907", "pin": "246810", "password": null, "totp": null, "deviceKey": "…",
  "remember": true, "remembered": null, "clientName": "Work PC", "resume": null }
```

`pin` or `password` as the level requires; `totp` when the level has an authenticator code;
`instanceId` for control; `deviceKey` when registered; `remember` asks for a remembered sign-in
(control, browsers); `remembered` is a remember token used instead of credentials; `resume` is a
previous session token to resume within the grace period (no credentials needed then). App
devices sign in with `appDevice` instead (section 3a). Open listen needs an empty body.

Success, `200`:

```json
{ "token": "…", "level": "control", "expiresAt": 1764420000000, "deviceName": "Pixel 8", "remembered": "…" }
```

`forgetDeviceKey: true` appears when the request carried a device key the station no longer
knows (the device was revoked) and the sign-in did not need a device: the client MUST delete
that key. A sign-in that needs a device answers `deviceRevoked` instead.

`remembered` is the remember token when `remember` was asked (browsers also get it as the
`reddv_control_remember` cookie; a client keeps a note that it has one, since the cookie is
`HttpOnly`). A control sign-in with a remembered token or `resume` needs nothing else in the body.
A signed-in control session that is not the controller (for example after RedDV restarted) takes
control again on its next request unless another device has meanwhile; then it is signed out.

Failures (body `{"error": "<code>", "message": "<text to show>", "retryAfterS": n}`):

| Status | `error` | Meaning |
| --- | --- | --- |
| 401 | `badCredentials` | Wrong PIN, password, Instance ID or device key. Answered after 1 s. |
| 401 | `totpRequired` | Password accepted; send it again with `totp`. |
| 401 | `badTotp` | Wrong or already used authenticator code. Answered after 1 s. |
| 401 | `rememberExpired` | The remembered sign-in has run out (72 h unused or 30 days): sign in fully. |
| 401 | `unlockRequired` | App device: the signature did not come from an unlocked key (section 3a). |
| 403 | `notAllowed` | Address not allowed, or this auth method is limited to private networks. |
| 403 | `deviceRequired` | This level needs a registered device. |
| 403 | `deviceSuspended` / `deviceRevoked` | Re-enable or re-invite at the station. |
| 409 | `controlBusy` | Another device controls the station (`message` names it). |
| 423 | `blocked` | Too many failures from this address; `retryAfterS`. |
| 423 | `remoteBlocked` | Remote control blocked at the station for a while; `retryAfterS`. |
| 429 | `slowDown` | Too many device requests waiting. (Many failed sign-ins overall do not refuse: control sign-ins are answered after 5 s instead.) |

### Device request (station approval)

`POST /{level}/api/device/request` `{ "name": "Kitchen PC" }` → `{ "id": "…" }`, then poll
`GET …/request/{id}` every few seconds → `{ "state": "pending" }`, `{ "state": "approved",
"deviceKey": "…" }` or `{ "state": "denied" }`. Requests expire after 10 min.

## 3a. App devices

For the RedDV app (Android). Browsers use sections 2–3. Base64 is standard base64 with padding
(Android's `Base64.NO_WRAP`); RedDV also reads URL-safe and unpadded base64.

### Enrolment QR

Shown in local Setup › Remote control › *Add phone*. It encodes:

```
reddv-enrol:?u=<base URL, percent-encoded>&id=<instanceId>&fp=<sha256 hex or empty>&c=<one-time code>
```

The code works once and expires after 10 minutes. `fp` is the SHA-256 of RedDV's own
certificate (pin it); empty with an installed CA certificate, or when `u` is a Public address
behind a trusted proxy (the proxy's certificate: validate normally).

### Enrolment by password: `POST /control/api/enrol/challenge`

`{}` → `{ "challenge": "<base64 32 bytes>", "expiresInS": 600 }`. Single use; needed only for
enrolling by Instance ID and password.

### `POST /control/api/enrol`

```json
{ "code": "…", "name": "Pixel 8", "publicKey": "<base64 SPKI>", "listenPublicKey": "<base64 SPKI>",
  "attestation": ["<base64 leaf cert>", "…", "<base64 root cert>"] }
```

or, instead of `code`: `"instanceId"`, `"password"` (the control password), `"challenge"` (from
the enrolment challenge above) and, when the station uses an authenticator, `"totp"`. A PIN is
not accepted (`passwordRequired`); a station without a control password enrols by QR only.

* `publicKey`: an EC P-256 key generated in the Android hardware keystore (StrongBox if the phone
  has it), as a SubjectPublicKeyInfo. `listenPublicKey` (optional): a second key, without user
  authentication, used only to sign in to listen.
* `attestation`: the key's Android key attestation chain, leaf first. The key MUST be generated
  with its **attestation challenge** set to the UTF-8 bytes of the QR `code`, or to the raw bytes
  of the enrolment challenge.
* RedDV checks the chain's signatures up to one of Google's attestation roots (compared by public
  key), Google's revocation list (fetched daily; if it cannot be fetched the enrolment goes ahead
  and the security log notes it), that the leaf holds `publicKey`, the challenge, an attestation
  security level of TEE or StrongBox, and an EC key. When the station requires *unlock to
  control* (default), the key MUST also require user authentication (fingerprint, face or device
  credential) enforced by the hardware (`userAuthType` set, no `noAuthRequired`).
* With *unlock to control* off, any attestation (or none) is accepted; the device is recorded as
  unattested. This is what an emulator gets.

Success, `200`: `{ "deviceId": "…", "name": "Pixel 8", "level": "control", "attested": true,
"unlock": true, "security": "tee" | "strongbox" | "unattested" }`. The device appears in the
Devices list as "Pixel 8 (app)"; enrolment is permanent until revoked or suspended (changing the
password or the Instance ID does not affect it). *Revoke all app devices* in Setup removes every one.

Failures: `400 badRequest` (no name, no key), `400 badKey` (not an uncompressed EC P-256 key),
`400 badChallenge` (enrolment challenge unknown, used or expired), `401 badCode`, `401
badCredentials`, `401 totpRequired` / `badTotp`, `401 attestationFailed` (with the reason as
`message`), `401 unlockRequired`, `403 passwordRequired`, and the control gates of section 3
(`notAllowed`, `blocked`, `remoteBlocked`). Wrong passwords count towards the guessing protection.

### Signing in

1. `POST /{level}/api/challenge` `{ "deviceId": "…" }` → `{ "challenge": "<base64 32 bytes>",
   "expiresInS": 60 }`. A challenge is for that device and level only and works once.
2. `POST /{level}/api/login` `{ "appDevice": { "deviceId": "…", "challenge": "…", "signature": "…" } }`.
   `signature` is ECDSA P-256 with SHA-256 over the raw challenge bytes, ASN.1 DER encoded (what
   Android's `Signature.getInstance("SHA256withECDSA")` produces), base64.

Control accepts only the main key. Listening accepts either key. No Instance ID, PIN or password
is needed: the key is the credential. One controller at a time, the grace period, idle and 24 h
limits apply as in section 3; there is no remembered sign-in (the app signs a new challenge
whenever it connects, or resumes with `resume` within the grace period).

Errors: `deviceRevoked` (unknown or revoked: enrol again), `deviceSuspended`, `badChallenge`
(expired, used, or for another level), `badCredentials` (the signature did not verify; counts
towards the guessing protection, 10 in a row suspend the device), `unlockRequired` (the device was
enrolled without unlock to control, which the station now requires: the app removes the station
and enrols again), `controlBusy`, `remoteBlocked`.

For control with *unlock to control* on, signing needs the phone unlocked (the keystore
enforces it). Listening does not ask for an unlock when the app signs with `listenPublicKey`.

## 4. WebSocket session

Open `/{level}/ws` with the session token. Text frames carry JSON messages with a `type`;
binary frames carry audio (section 6).

### Hello

The client MUST send `hello` first; RedDV answers `welcome` or closes.

```json
{ "type": "hello", "api": 1, "client": { "name": "RedDV console", "version": "0.1.0", "platform": "browser" },
  "codecs": ["opus", "pcm"], "audio": true }
```

```json
{ "type": "welcome", "api": 1, "level": "control", "station": "VK2ABC", "instanceId": "48213907",
  "codec": "opus", "rxRate": 8000, "micRate": 16000, "bufferMs": 150,
  "session": { "idleTimeoutS": 1800, "graceS": 60, "endsAt": 1764420000000 },
  "pttLimitS": 300 }
```

* `codecs`: what the client can do, in order of preference. PCM is mandatory for every client;
  RedDV picks the first it supports (it supports both).
* `api`: a client sending a major version RedDV does not support is closed with 4400.
* `bufferMs`: the playback buffer the client MUST use (section 6).
* `session.idleTimeoutS` is 0 when off; `endsAt` is the 24 h limit (control) or null.

### Server → client

| `type` | When | Content |
| --- | --- | --- |
| `state` | After `welcome`, then on reconnect | The whole console state (section 5). |
| `patch` | Whenever the state changes, at most 10 per second | A JSON Merge Patch (RFC 7396) against the last state. |
| `result` | Reply to a client message with an `id` | `{ "id": n, "ok": true }` or `{ "id": n, "ok": false, "error": "…", "message": "…" }`; talkgroup commands add `talkgroups` (section 5a) and may answer after later messages |
| `calls` | Reply to `searchCalls` | `{ "id": n, "rows": [CallEntry…] }` (section 5) |
| `notice` | Something to show briefly | `{ "level": "info" \| "warn" \| "error", "text": "…" }` |
| `ending` | Before RedDV closes the session | `{ "reason": "<code>", "message": "…", "retryAfterS": n }` (`retryAfterS` only when remote control is now blocked for that long; then the close, section 8) |

### Client → server

| `type` | Level | Content |
| --- | --- | --- |
| `command` | control | `{ "id": n, "command": { "type": "…", … } }`, one of the commands in section 5. |
| `ptt` | control | `{ "id": n, "on": true \| false }` |
| `heartbeat` | control | `{}`; every 250 ms while PTT is on (section 9). |
| `reply` | control | `{ "id": n, "on": bool }` (Reply button) |
| `replyTo` | control | `{ "id": n, "route": Route }` (reply on a Lastheard row) |
| `searchCalls` | both | `{ "id": n, "query": "…" }` |
| `audio` | both | `{ "on": bool }` start or stop received audio |
| `buffer` | both | `{ "ms": n }` raise this session's buffer (≥ station value, ≤ 300), both directions |
| `ping` | both | `{ "id": n }`; answered with `result` (clients MAY use it to measure latency) |
| `active` | both | `{}` when the user touches the client (at most every 30 s); resets the idle timeout. Watching alone is not activity. |

## 5. Console state

The state is the part of RedDV's session snapshot a console needs. Names follow the desktop
snapshot. All fields are always present. `Mode` is one of `DMR`, `DSTAR`, `FUSION`, `NXDN`,
`P25`, `M17`.

```json
{
  "station": "VK2ABC",
  "simulated": false,
  "device": { "on": true, "detected": true, "label": "AMBE vocoder (AMBEserver UDP)", "problem": "" },
  "status": { "text": "Linked to REF001 C", "fault": false },
  "tiles": [ { "mode": "DMR", "on": true, "available": true, "state": "linked", "status": "Connected to master", "lastCall": "VK2XYZ" } ],
  "modes": ["DMR", "DSTAR"],
  "selectedMode": "DMR",
  "modeSelectEnabled": true,
  "link": { "visible": true, "families": [], "familyLabels": [], "familyGroups": [], "family": "", "showReflector": false,
            "reflectors": [], "reflector": "", "modules": [], "module": "", "canLink": false,
            "freeText": false, "reflectorInfo": "", "to": "" },
  "dmr": { "network": "BM", "networkLabel": "BrandMeister",
           "dialText": "505", "dialName": "Australia", "dialHistory": ["505", "91"], "callType": "group",
           "txSlot": 1, "dualSlot": false, "rxSlots": "both", "dialEnabled": true,
           "picker": { "networks": ["BM", "TGIF", "DMRPLUS", "OTHER:hamnet"], "labels": ["BrandMeister", "TGIF", "DMR+", "HamNet"],
                       "groups": ["", "", "", "Other networks"], "network": "DMRPLUS",
                       "showServer": true, "servers": ["IPSC2-Australia", "IPSC2-DL"], "server": "IPSC2-Australia", "on": true } },
  "activity": { "state": "rx", "rxLevel": 42, "txLevel": 0, "ber": "BER 1.4%", "berPercent": 1.4184397, "berSource": "frames", "rxSlot": 1 },
  "caller": { "call": "VK2XYZ", "name": "Alex", "city": "Sydney", "country": "Australia", "info": "ID 5052999",
              "mode": "DMR TS1", "destination": "TG 505 Australia", "codec": "AMBE+2 - Hardware" },
  "tx": { "ptt": false, "pttEnabled": true, "transmitting": false, "note": "", "warning": "", "timer": "--:--:--",
          "remainingS": null, "micLevel": 0 },
  "reply": { "enabled": true, "target": "DMR TG 91 World-wide", "targetRoute": { "mode": "DMR", "tg": 91, "slot": 1, "private": false },
             "holding": false, "holdLabel": "", "holdRoute": null, "holdRemainingS": 0, "replySession": false,
             "dialLast": "TG 91" },
  "lastheard": [ { "time": "12:14 AM", "call": "VK2XYZ", "name": "Alex", "mode": "DMR", "destination": "505", "slot": 1, "played": true, "route": { } } ],
  "audio": { "modeMute": { "DMR": false }, "noiseLevel": "medium" },
  "update": { "running": false, "title": "", "summary": "", "finished": 3 },
  "listeners": 2,
  "controller": { "device": "Pixel 8", "since": 1764380000000, "connected": true }
}
```

* A field whose value becomes null is removed by the merge patch (RFC 7396): clients MUST treat
  a missing field as null.
* `link.families` / `familyLabels`: the reflector families of the selected mode.
  `familyGroups` gives a heading per family (empty for none).
  Analogue (`ANALOG`) has the families `ASL` (AllStarLink) and `VAFM`, chosen with
  `selectModeFamily`; NXDN, P25 and M17 also offer `VEX` (Vexillum). In DMR the bar (`link`)
  is visible only on XLX, URF and Vexillum (reflector and module, `link` / `unlink`); its
  `families` are empty there, because the DMR network is picked in the DMR tile (`dmr.picker`).
* `status`: the desktop status bar. `fault: true` marks a problem; clients show `text` as a
  red line while `fault` is true, whatever the mode (REMOTE-CONSOLE-UI section 3). Faults that
  nothing later resolves (such as "No parrot reply") stay at least 15 s against background
  messages, so a remote client sees them; the operator's next command, or a newer fault, can
  replace them sooner.
* `tx.note`: why PTT is off (empty when it may key). `tx.warning`: a DMR destination worth a
  second look before keying (a private call, or on BrandMeister a talkgroup its list does not
  know); PTT still works. Clients show `note`, else `warning`, near PTT while it is not keyed.
  `warning` can hold more than one line (`\n`); while nobody controls
  the station it also carries the PC's own sound warnings, which a remote
  controller never gets.
* `audio.modeMute`: a muted mode's audio is dropped for the speaker and remote listeners; its
  calls still show. It cannot transmit (`tx.note` says why, `pttEnabled` and `reply.enabled` are
  false): you would not hear whether the channel is in use.
* `link.to`: the M17 destination for outgoing calls, on M17 links (native and URF) only; empty
  for every other mode and family (draw no box then). `@ALL` (the module: normal calls),
  `#PARROT` (the reflector echoes the call back to this station only) or a callsign. Clients
  show it with two quick buttons, *All* (`@ALL`) and *Parrot* (`#PARROT`), lit to match, and a
  box for a callsign (both buttons unlit). Linking a reflector sets it back to `@ALL`. When a
  `#PARROT` call gets no echo within 5 s the station says so in `status` (fault): the reflector
  has no parrot (legacy), so the call went to the module.
* `dmr.picker`: the DMR tile's pickers, present whichever mode is selected, so the network
  (and server) can be chosen **before** DMR is turned on. Clients draw them in the
  DMR mode tile, not the bar. `networks` / `labels` / `groups`: the networks turned on at the
  station; the smaller networks from the RedDV lists appear as `OTHER:<id>` under the heading
  "Other networks" and are picked with `selectDmrNetwork` `{ "network": "OTHER", "other": "<id>" }`.
  `showServer`: the network's server is the connection (FreeDMR, SystemX, ADN, DMR+, VK-DMR,
  the other networks, custom servers); pick it with `selectDmrServer`. `server` is `""` until
  one is chosen. `on`: DMR is on, so a change disconnects and signs in again; clients MUST ask
  first (an inline strip, never a dialog over PTT). While DMR is off a change only chooses.
* `link.freeText`: the reflector box takes any text (an AllStarLink node number, sent with
  `selectReflector`); `reflectors` are then only suggestions (recent nodes).
  `link.reflectorInfo`: one line about the chosen node (AllStarLink's node database) or
  reflector (name, place, description and the same server's XLX/URF/VEX names, from the RedDV lists).
* Talkgroups are not in the console state: the Talkgroups panel is asked for (section 5a).
* `activity.rxLevel` / `txLevel`: the station's activity readout, not audio: `rxLevel` is 100
  while receiving, `txLevel` the radio's power setting while transmitting (0 otherwise).
  Clients show **audio meters from the audio they play and send** instead, as the browser
  console, the desktop and the Android app do: each 20 ms frame's RMS in dBFS
  (`20·log10(rms/32768)`, silence −90), rising at once to a louder frame and falling back at
  40 dB/s (from the time since the last frame, so it falls when audio stops), shown linear in dB
  from −60 dBFS (empty) to 0 dBFS (full), redrawn every 50 ms. RX: the received audio as it
  plays. TX: while this client transmits, its microphone as sent; otherwise `txLevel`.
* `activity.ber`, `berPercent`, `berSource`: the bit error rate of the call being heard, over
  the call so far. `ber` is the display text (`BER 1.4%`, one decimal place) or `""` when there
  is no figure; `berPercent` the same as a number (missing when none); `berSource` says where it
  comes from: `hotspot` (DMR: the bit errors the **sending hotspot** measured on its radio path,
  which MMDVM-style masters append to each voice packet), `frames` (the errors the received
  voice frames' own error-correcting codes corrected on their way to the station: D-STAR, DMR,
  Fusion), or `""`. The hotspot's figure is used when present. NXDN, P25 and M17 arrive without
  error-correcting codes, so they have no figure. Over the internet `frames` is usually 0.0%
  (hotspots correct the frames before sending them on); clients show the text as given and MAY
  explain the source (e.g. as a tooltip). It is cleared with the station display.
* `tx.micLevel`: the transmit audio level, 0–100. Clients show the destination from
  `selectedMode`, `dmr` and `link` (or `reply.holdLabel` while replying).
* `controller.connected`: false during the grace period after the controller's connection
  dropped.
* `tx.remainingS`: seconds left before the PTT time limit while transmitting, else null.
  Clients MUST show it as a countdown.
* `controller`: who controls now (null if nobody); `listeners`: listen sessions connected.
* `update.finished`: counts finished Update batches; when it moves on, show `summary` (a batch
  can finish between two patches without `running` ever being seen true).
* `lastheard`: the live list (newest last), as on the desktop. `searchCalls` searches the whole
  call log and returns `CallEntry` rows: `id, direction ("rx"|"tx"), local, utcMs, durationMs,
  mode, call, name, city, country, radioId, destination, path, slot, played, route` (route as a
  `Route` object or null).
* `Route`: `{ "mode": Mode, "tg": n, "slot": n, "private": bool }`.

### Commands (control)

Sent as `command`. The same names and fields as the desktop session commands:

| Command | Fields |
| --- | --- |
| `setSerial` | `on` (device on/off; clients MUST confirm "off") |
| `setProtocol` | `mode`, `on` |
| `selectMode` | `mode` |
| `selectDmrNetwork` | `network`, `other` (with `OTHER`: the network id) |
| `selectDmrServer` | `name` (one of `dmr.picker.servers`) |
| `selectDStarFamily` / `selectFusionFamily` / `selectModeFamily` | `family` |
| `selectReflector` | `name` |
| `selectModule` | `module` |
| `setM17Destination` | `to` (`@ALL`, `#PARROT` or a callsign of up to 9 of A–Z 0–9 `-` `/` `.`; blank is `@ALL`; refused with the reason otherwise) |
| `link` / `unlink` | – |
| `setDial` | `text` |
| `dialLastHeard` | – (puts `reply.dialLast` in the dial: talkgroup and Group, or the caller's ID and Private; on a duplex hotspot the TX slot too) |
| `setCallType` | `callType` (`group` \| `private`) |
| `setTxSlot` | `slot` |
| `setRxSlots` | `slots` |
| `resetQso` | – |
| `setModeMute` | `mode`, `on` |
| `setNoiseLevel` | `level` (`off` \| `low` \| `medium` \| `high`) |
| `update` | `group` (as the desktop Update menu) |

Anything else is refused with `error: "notRemote"`. PTT, Reply and Reply-to have their own
messages (section 4). Talkgroups have the commands of section 5a.

### 5a. Talkgroups panel

The station's Talkgroups tab, for whichever DMR network is in use, built by the station. Every client draws it as it comes: the station decides what each network
offers, so clients carry no per-network rules. It manages **static** talkgroups only; dynamic
links are made by dialling and keying up. API keys and tokens (BrandMeister, TGIF) never leave
the station. Sent as `command`:

| Command | Fields | Level | Does |
| --- | --- | --- | --- |
| `tgRefresh` | – | listen and control | Fetches the panel |
| `tgLink` | `talkgroup`, `slot` | control | Adds a static talkgroup |
| `tgUnlink` | `talkgroup`, `slot` | control | Removes one |
| `tgDropAll` | `slot` | control | The panel's *Disconnect all* (what it does depends on the network; see `actions`) |
| `tgStopCall` | `slot` | control | Stops the call being routed to the hotspot (BrandMeister) |

`slot` is 1 or 2, always: the station translates (BrandMeister's simplex slot 0 is TS2 here).
`talkgroup` is 1 to 16777215.

The answer comes **later** than for other commands (BrandMeister's and TGIF's servers often
take 1 to 3 s). Other messages, heartbeats and PTT carry on meanwhile. One talkgroup request
runs at a time: a second one while it runs gets `unavailable`. Every success is a `result`
with the panel, fetched after the change:

```json
{ "type": "result", "id": 7, "ok": true, "talkgroups": { "message": "TG 31665 linked as a static on TS2", "panel": {
    "network": "TGIF", "networkLabel": "TGIF", "source": "api", "title": "TGIF talkgroups",
    "info": "Hotspot 505227701 on TGIF · static talkgroups through TGIF's API (no transmission)",
    "note": "", "error": "",
    "slots": [2], "simplex": true, "limit": 5,
    "rows": [ { "talkgroup": 31665, "name": "", "kind": "static", "slot": 2,
                "remove": { "type": "tgUnlink", "talkgroup": 31665, "slot": 2 }, "removeTitle": "Remove this static talkgroup" } ],
    "canAdd": true, "protected": [9, 777, 4000, 9990, 31000],
    "actions": [ { "id": "dropAll", "label": "Disconnect all (transmits)", "title": "…", "transmits": true,
                   "confirm": "This transmits a short call to TG 4000 …", "enabled": true } ],
    "lastKeyed": "Last keyed: TG 505 on TS2 at 9:14 AM (RedDV's own record; TGIF does not report dynamic links)",
    "updated": "9:20:11 AM" } } }
```

* `source`: `api` (BrandMeister; TGIF with a Static TG API token), `options` (FreeDMR, SystemX,
  ADN, DMR+: statics in the sign-in options), `keyup` (no list: TGIF without a token, VK-DMR,
  other networks, custom servers) or `none` (XLX, URF, Vexillum). Clients show the table only
  for `api` and `options`.
* `info` / `note` / `error`: show them as they come (`error`: what went wrong fetching, e.g.
  "Connect to TGIF first", or a TGIF token for another hotspot ID). Empty for none.
* `slots`: the slots offered; one slot means no slot picker (`simplex` adds "TS2 (simplex)").
* `limit`: statics allowed per slot where the network says (TGIF), else null; clients show
  "n of limit on TSx" and disable Add at the limit.
* `rows[].kind`: `static`, `dynamic`, `timed`, `autoStatic`. `remove`: the command that removes
  the row as it is (send it as given), or null when it cannot be removed from here. A
  BrandMeister dynamic row's `remove` is `tgDropAll` for its slot (BrandMeister drops dynamic
  links per slot): ask first, as for the actions. `name`: from the station's lists, `""` when
  unknown (TGIF's numbering has no list yet).
* `canAdd`: show the talkgroup field and *Add static*. `protected`: talkgroups the network
  refuses as statics; clients say so before sending.
* `actions`: buttons to show (send `tgDropAll` / `tgStopCall` with the chosen slot). When
  `confirm` is not empty, clients MUST ask with that text first (inline, never over PTT).
  `transmits`: it goes on air (a short call); mark it.
* `lastKeyed`: on key-up networks, RedDV's own record of the last talkgroup keyed; empty for none.
* Listen-level sessions may send `tgRefresh` only and show the panel read-only.
* Errors: `badCommand` (slot or talkgroup missing or out of range), `unavailable` (another
  request running, or the network refused: `message` says why), `notController`.

Clients send `tgRefresh` when the panel is shown, on a Refresh button, and when
`dmr.picker.network` changes while it shows. They MUST NOT refresh on a timer (TGIF forbids
polling; the station follows the same rule for every network).

## 6. Audio

Binary frames (WebSocket) or chunks (HTTP mode, section 7) start with a 4-byte header:

| Byte | Meaning |
| --- | --- |
| 0 | Kind: `1` received audio (station → client), `2` microphone (client → station), `3` the station's own transmission (station → client, sent when the station includes its transmissions) |
| 1 | Codec: `0` PCM 16-bit little-endian mono, `1` Opus |
| 2–3 | Sequence number, unsigned 16-bit big-endian, +1 per 20 ms frame, wrapping. Received audio: after 200 ms without audio (a call ended, the next began) the station skips 16 numbers, so a gap of 1–9 is lost frames (play silence) and a larger one is a new stream (start again after the buffer) |

Then the payload, **one 20 ms frame**:

* Received audio: 8 kHz. PCM is 160 samples (320 bytes); Opus is one Opus packet (narrowband,
  20 ms).
* Microphone: 16 kHz. PCM is 320 samples (640 bytes); Opus is one packet (wideband, 20 ms).
  RedDV accepts microphone frames only while PTT is on and drops the rest.

Received Opus is encoded once per frame for every Opus session (mono, 8 kHz input,
VoIP mode, 16 kbit/s), so it decodes at any rate (browsers decode at 48 kHz). The microphone may
be Opus or PCM frame by frame whatever the received codec (a browser that decodes Opus but
cannot encode it sends PCM). RedDV conceals up to 3 lost Opus microphone frames with libopus's
packet loss concealment (from the sequence numbers) and drops late or repeated ones. Browsers
using WebCodecs have no Opus concealment API, so the console plays received gaps as silence.

The station's own transmissions arrive as kind `3` unless the station turned them off. Listen
clients play them like received audio; a control client MUST NOT play them (it is the device
talking: its own voice would come back through its speaker into its microphone). Clients
MUST buffer playback by `bufferMs` (adapting upward when late frames are seen is allowed —
count a frame as late only when it follows the previous one without a sequence gap;
the session raise goes through `buffer`), MUST conceal gaps (Opus: its packet loss
concealment; PCM: silence), and SHOULD disable the platform's own echo cancellation, gain
control and noise suppression by default (RedDV does its own), with a switch to enable them.

## 7. HTTP mode (fallback)

For when the WebSocket upgrade fails. Same session, same messages:

* `GET /{level}/events?api=1&codecs=pcm,opus&audio=1`: `text/event-stream`. The query takes the
  place of `hello` (`audio=0` starts without audio); `welcome` and `state` follow at once. Each
  event's `data` is one server message (the JSON of section 4).
* `POST /{level}/send` with `{"type":"ping"}` before the event stream is open answers **401** when
  the client is not signed in and **409** when it is: clients MAY use this to decide whether to
  show the sign-in form.
* `GET /{level}/audio`: a streaming response of received-audio frames, each prefixed with a
  2-byte big-endian length, then the frame (header + payload).
* `POST /{level}/send`: one client message (JSON) per request; the reply comes on the event
  stream as usual.
* `POST /control/mic`: one or more microphone frames (length-prefixed as above) per request,
  sent every 100–200 ms while PTT is on.
* While PTT is on, heartbeats are `POST /control/send` `{"type":"heartbeat"}` every 300 ms.

Clients MUST show "HTTP mode" in their connection indicator; it adds roughly 0.2 s to
transmit audio.

## 8. Ending and reconnecting

RedDV sends `ending` with a reason, then closes (WebSocket close code below; in HTTP mode
the event stream ends after `ending`).

| Close | `reason` | Client MUST |
| --- | --- | --- |
| 4000 | `endedAtStation` | Not reconnect automatically. Show "Session ended at the station" and a Reconnect button; with `retryAfterS`, count the block down and enable Reconnect when it ends. (Also `graceExpired` when the grace period ran out; normally nobody is connected to see it.) |
| 4001 | `idle` | Not reconnect automatically. Show "Signed out after N minutes idle" and Reconnect. |
| 4002 | `maxLifetime` | Sign in again (credentials required). |
| 4003 | `signedOut` | Credentials or Instance ID changed at the station: sign in again. |
| 4005 | `released` | This client gave control back (`/control/api/release`). Not reconnect; another tab of the same session shows "Session ended" and Reconnect. |
| 4004 | `deviceRevoked` / `deviceSuspended` | Not reconnect; show the message. |
| 4010 | `stationStopping` | Reconnect with backoff (RedDV is restarting or closing). |
| 4400 | `badHello` | Not reconnect (unsupported API version or bad hello). |
| any other / no close (network lost) | – | Reconnect automatically with `resume` = the session token, backing off 1, 2, 4… s. Within the grace period (60 s) the session resumes; after it, sign in again. |

## 9. PTT safety (control)

* `ptt {on:true}` keys only if the session is the controller and nothing forbids TX (the
  `result` error then says why, e.g. the mode is muted or no destination is set).
* While PTT is on the client MUST send `heartbeat` every 250 ms (300 ms in HTTP mode). RedDV
  releases PTT when none arrives for 1 s, and on any disconnect.
* Releasing: `ptt {on:false}`. Clients MUST release when the user lets go, when the touch
  leaves the button, when the app goes to the background or the screen locks (unless the app
  is built to keep transmitting deliberately, which v1 clients MUST NOT do).
* The PTT time limit applies; `tx.remainingS` counts down; RedDV ends TX at zero.
* Reply and Reply-to follow the desktop rules (QSO hold on the replied path).

## 10. Errors in `result`

`notController`, `notRemote`, `txRefused` (with the reason as `message`), `badCommand`,
`unavailable` (e.g. device off), `rateLimited`. `message` is always a sentence for the user.

## 11. Versioning

**Changes before the first public release:**
* 2026-12-04: `bmStatus` / `bmLink` / `bmUnlink` / `bmDropDynamic` /
  `bmDropCall`, `networkLinkTalkgroup` / `networkUnlinkTalkgroup` / `networkUnlinkAll` and
  `dmr.talkgroups` are replaced by the Talkgroups panel (section 5a: `tgRefresh`, `tgLink`,
  `tgUnlink`, `tgDropAll`, `tgStopCall`; the `result` field is `talkgroups`). The DMR network
  moves from `link.families` to `dmr.picker`, with `selectDmrServer` (section 5).
* 2026-12-04: `dialLastHeard` and `reply.dialLast` ("TG 91", "ID 3112345"; empty when the
  last played call is not DMR, or the network is a reflector): the DMR dial set from the last call.
* 2026-12-04: `POST /control/api/release` and close code 4005 `released`: the console's
  *Listen only* gives control back instead of leaving the station held for the 60 s grace.
* 2026-12-05: `caller.codec`: the codec family and where it runs for the current call, received
  or sent ("AMBE+2 - Hardware", "IMBE - Plugin", "Codec2 - Plugin"; empty for analogue,
  hotspot RF relays and before the first voice frame).
* 2026-12-05: `link.to` and `setM17Destination`: the M17 destination (`@ALL`, `#PARROT`, a
  callsign).
* 2026-12-06: `status`: clients show a fault as a red line in every mode; lasting faults hold
  15 s against background messages. No field changes.
* 2026-12-06: `tx.warning` (private call or unknown talkgroup before PTT).

`api` is the major version; this is 1. Adding fields, messages or commands is not a version
change (clients MUST ignore what they do not know). Removing or changing the meaning of
anything is. RedDV keeps serving the previous major version for at least one release when a new
one appears.

## 12. Testing against the simulator

A RedDV data folder with the simulated backend serves the full API. The simulator's Simulate
menu (incoming DMR/D-STAR/Fusion/P25 calls, network errors, the parrot) drives real state
changes and audio, so clients can be developed and tested without a radio or going on air.
Simulated calls carry a known bit error rate: DMR `BER 1.4%`, D-STAR about 1.1%, Fusion 0.2%
(`berSource` `frames`); other modes have none.
