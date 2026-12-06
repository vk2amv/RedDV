# Remote console: layout and required behaviour

**Status:** stable; the browser console is built and the Android app follows
the same rules. Changes are made in RedDV and the app together.
Wire contract: [REMOTE-API.md](REMOTE-API.md). Design: [REMOTE-CONTROL.md](REMOTE-CONTROL.md).

Rules marked **MUST** are safety or consistency requirements every client keeps. Everything
marked SHOULD is the reference layout; an Android app may use native components (Material,
the system back button) while keeping this structure and these names.

## 1. Rules that are not optional

1. **The PTT button MUST always be visible**: in every layout and orientation, never scrolled
   away, covered by a sheet, dialog, keyboard or menu, and never moved out of reach by a
   rotation or resize, above all while transmitting.
2. While transmitting the PTT button MUST look unmistakably different (TX colour, "TX"), show
   the **countdown** to the PTT time limit (`tx.remainingS`) and the destination, and release on
   one tap or on letting go.
3. **Press and hold** on touch screens: keying on press, releasing on lift, on the finger
   leaving the button, on a cancelled touch, on the app going to the background and on the
   screen locking. A long press MUST NOT open a context menu or select text. Scrolling MUST
   NOT start from the PTT button.
4. A **connection indicator** is always visible: WebSocket or HTTP mode, and
   "Reconnecting…" (with the seconds of grace left) when the link is lost.
5. **Ended sessions:** for `endedAtStation`, `idle`, `deviceRevoked` / `deviceSuspended`, a
   full-screen message with the reason and a **Reconnect** button; no automatic reconnect.
6. **Device off** asks for confirmation: "Turn the device off? Every mode and link goes
   offline until you turn it on again."
7. Labels and messages use the desktop wording (section 5) so the two never drift apart.
8. **Sign-in:** a *Remember me* tick box (browsers, control); an authenticator code box after
   the password when the level uses TOTP (6 digits, numeric keypad on phones). The Instance ID
   is pre-filled when `info.instanceId` is present.
9. **App:** going into control with *unlock to control* on shows the system fingerprint/face
   prompt; listening never does. The app's settings show the enrolled station and a
   *Remove this station* action.

## 2. Layouts

One console adapts to the width it has, live (rotate a phone, resize a window). Breakpoints
are guides: **wide** ≥ 1000 px, **medium** 640–999 px, **phone** < 640 px. A layout switch
(Auto / Wide / Phone) in the menu overrides the choice and is remembered per device. On touch
screens targets are at least 44 px.

### Wide (desktop browser): like the RedDV window

```
+-----------------------------------------------------------------------------------+
| RedDV · VK2ABC      Listening: 2      [WebSocket · Opus · 150 ms]       [menu]    |
+-------------------------------------------------------+---------------------------+
| Device [on]  Mode [DMR v]                             |  [        PTT          ]  |
| Reflector [REF001 v] Module [C v] [Link] [Unlink]     |  [  Reply -> TG 91     ]  |
|                                                       |  QSO hold 24 s   [Reset]  |
+-------------+-------------+-------------+-------------+-------------+-------------+
| DMR     [x] | D-STAR  [x] | Fusion  [ ] | NXDN    [ ] | P25     [ ] | M17     [ ] |
| Network     | Linked      | Not linked  | Not linked  | IMBE plugin | Not linked  |
| [DMR+    v] | Last N0REF  |             |             | missing     |             |
| Server      |             |             |             |             |             |
| [IPSC2-AU v]|             |             |             |             |             |
| Connected   |             |             |             |             |             |
| Last VK2XYZ |             |             |             |             |             |
+-------------+-------------+-------------+-------------+-------------+-------------+
| RX  ######----   BER 0.0%  TS1   | VK2XYZ  Alex · Sydney, Australia               |
| TX  ----------                   | DMR TS1 · TG 505 Australia · ID 5052999        |
+-----------------------------------------------------------------------------------+
| [Lastheard] [Talkgroups] [Audio]                                                   |
| [ Search the call log: callsign, name, mode or talkgroup                       ]   |
| Time      Call     Name    Mode   Slot                                    [<-]     |
| 12:14 AM  VK2XYZ   Alex    DMR    TS1                                     [<-]     |
+-----------------------------------------------------------------------------------+
```

* Top bar: station, listener count, connection indicator, menu.
* PTT and Reply are top right, where the desktop has them, and stay there: their column runs the
  full height and they stay in view while the page scrolls.
* Left of that column: the controls, the mode tiles, the activity and caller panel, then the tabs.

### Medium (tablet, narrow window): two columns

```
+---------------------------------------+-----------------------------+
| RedDV · VK2ABC   [WS · Opus]  [menu]  |  [         PTT          ]   |
| Device [on]  Mode [DMR v]  Net [BM v] |  [   Reply -> TG 91     ]   |
| Dial [505] Australia  Group  TS1      |  QSO hold 24 s   [Reset]    |
| Mode tiles (2 per row)                +-----------------------------+
| Caller panel                          |  [Lastheard] [Talkgroups]   |
| RX/TX meters                          |  Search ...                 |
|                                       |  rows ...                   |
+---------------------------------------+-----------------------------+
```

### Phone: one column, PTT pinned at the bottom

```
+-----------------------------+
| VK2ABC  [WS·Opus]   [menu]  |   top bar, fixed
+-----------------------------+
| DMR · BrandMeister · TG 505 |   compact station line (tap: Station sheet)
| RX ####-- VK2XYZ  Alex      |   caller and activity, always shown
+-----------------------------+
|Station Heard Talkgroups Audio|   sections (tabs)
|                             |
|  section content scrolls    |
|  here                       |
|                             |
+-----------------------------+
| QSO hold 24 s       [Reset] |   shown only while holding
| [Reply -> TG 91]  [  PTT  ] |   fixed bar, always visible
+-----------------------------+
```

* The bottom bar is fixed and never covered (the on-screen keyboard pushes content, not
  the bar).
* PTT is the largest control on the screen; Reply sits beside it.
* **Station** section: device on/off, mode tiles (one per row, compact; the DMR tile carries
  the network and server pickers), the mode picker, reflector and module with Link/Unlink,
  the DMR dial and call type, time slots.
* **Heard** section: the call log search and Lastheard (with ↩ reply per row).
* **Audio** section: remote volume and mute, remote mic gain and level meter, the device
  processing switch, the session buffer, per-mode mute, noise reduction level, the station
  speaker state.
* In landscape on a phone the medium layout is used when it fits, otherwise the phone layout
  with the bottom bar kept.

## 3. Panels

| Panel | Shows (state fields) | Controls (messages) |
| --- | --- | --- |
| Top bar | `station`, `listeners`, connection mode, codec, buffer | menu: layout switch, Update, sign out, the other level (*Listen only* gives control back first, `/control/api/release`, so the station is not held for the grace period) |
| Device | `device.on`, `device.detected`, `device.label`, `device.problem` | `setSerial` (confirm off) |
| Mode and reflector | `modes`, `selectedMode`, `modeSelectEnabled`, `link.*` | `selectMode`, `select*Family`, `selectReflector`, `selectModule`, `link`, `unlink` |
| M17 destination | `link.to` (only when not empty: M17 links, native and URF) | `setM17Destination`: two quick buttons *All* (`@ALL`) and *Parrot* (`#PARROT`), lit to match `link.to` (Parrot lit in the warning colour), and a box for a callsign (both buttons unlit). Linking sets it back to `@ALL` |
| Mode tiles | `tiles[]` (state colour, status text, last call) | `setProtocol` (tile switch) |
| DMR tile pickers | `dmr.picker` (networks with group headings, server, `on`) | `selectDmrNetwork`, `selectDmrServer`; while `on`, **MUST** confirm first (inline strip in the tile) |
| DMR dial | `dmr.dialText`, `dmr.dialName`, `dmr.dialHistory`, `dmr.callType`, `dmr.txSlot`, `dmr.rxSlots`, `dmr.dialEnabled`, `reply.dialLast` (*Last heard*, disabled when empty) | `setDial`, `setCallType`, `setTxSlot`, `setRxSlots`, `dialLastHeard` |
| Talkgroups | the panel from `tgRefresh` (REMOTE-API 5a) | `tgRefresh` (both levels), `tgLink`, `tgUnlink`, `tgDropAll`, `tgStopCall` (control) |
| Activity and caller | `activity.*`, `caller.*` | – |
| PTT | `tx.*` | `ptt`, `heartbeat` |
| Reply and QSO hold | `reply.*` | `reply`, `resetQso` |
| Lastheard | `lastheard[]`, search results | `searchCalls`, `replyTo` |
| Audio | `audio.*` | `setModeMute`, `setNoiseLevel`, `buffer`; local volume, mic gain |
| Update | `update.*` | `update` |

**Station fault line (both levels, every layout).** While `status.fault` is true, show
`status.text` as a red line under the station line (the activity and caller panel), in a
polite live region so screen readers announce it. It goes when `fault` turns false or the text
changes. When no mode is selected the station line itself already shows `status.text`; the
fault line is then not needed.

States the controls show, as on the desktop: disabled with the reason as a tooltip or
caption (`tx.note`), transmitting, holding a QSO (rows on the held path highlighted), a muted
mode (its tile and Lastheard rows marked; a muted mode cannot transmit, and `tx.note` says why).

**Destination warning (control level).** While PTT is not keyed and `tx.note` is empty, show
`tx.warning` in the warning colour near PTT: a private call ("Private call to ID 9990, not a
talkgroup.") or, on BrandMeister, a talkgroup its list does not know. It is advice only; PTT
still works.

**No transmit while this device cannot hear (control level).** If the device's own audio is
off (its *Mute*, *Sound off*, or the volume at 0), PTT and Reply are disabled and the PTT
caption says why: "This device is muted (Mute under Audio), so transmit is off: you cannot
hear whether the channel is in use." Turning the sound off during an over releases PTT. This
is the same reason a muted mode cannot transmit at the station; the
station does not know about the device's own audio, so the client enforces it. `tx.note`
(station refusal) shows first, then this, then `tx.warning`.

What the client controls blocks; what the device's operating system reports only warns. The console's own Mute, Sound off and volume block. A phone's media volume at
0 or a system mute is an OS reading: show it as a warning in the warning colour, and leave PTT
enabled (browsers cannot read it at all).

## 4. Listen level

The same console without controls: the top bar, mode tiles (read only), activity and caller,
Lastheard with search, and the audio section (remote volume and mute only). No PTT bar, so
the phone layout's bottom bar holds the sound button instead.

## 5. Wording

Use these exactly (as the desktop does):

| Where | Text |
| --- | --- |
| Reply button | `Reply → DMR TG 91 World-wide` (the target's path in words) |
| QSO hold | `Others muted 24 s` · `Reset` |
| PTT while transmitting | `TX · 2:41 left` and the destination |
| Device off confirm | `Turn the device off? Every mode and link goes offline until you turn it on again.` |
| Connection | `WebSocket` · `HTTP mode` · `Reconnecting… 42 s` |
| Ended at the station | `Session ended at the station.` · `Reconnect` |
| Idle | `Signed out after 30 minutes idle.` · `Reconnect` |
| Control busy | `Another device is controlling the station: <name>.` |
| Remember | `Remember me on this device` |
| Authenticator | `Authenticator code` |
| Remember expired | `Please sign in again (remembered sign-in expired).` |
| Add phone (Setup) | `Scan this with the RedDV app within 10 minutes.` |
| Noise reduction | `Off` · `Low` · `Medium` · `High` |
| Lastheard search | `Search the call log: callsign, name, mode or talkgroup` |

New strings are added here first, then to both clients.

## 5a. As built in the browser console

* **PTT and Reply:** hold to talk (release on letting go, the pointer leaving the button, a
  cancelled touch, the page hidden or losing focus); or a quick tap (under 0.3 s) to start and
  another tap to stop. On a keyboard, Space holds PTT and Shift+Space holds Reply (not while
  typing in a field); Ctrl+Space (Ctrl+Shift+Space for Reply) starts it and keeps it on like a
  quick tap, and the next Space or Ctrl+Space stops it; Enter on the focused button toggles. Reply keys the transmitter like PTT,
  with the same heartbeat.
* The layout never moves the PTT button while it is held; a resize or rotation then applies on
  release.
* Wide: PTT, Reply and the QSO hold have the whole right column and stay in view while the page
  scrolls; medium: the PTT panel stays pinned below the top bar. A screen under 480 px tall (a
  phone on its side) uses the phone layout with a slimmer bottom bar.
* A finger sliding off PTT releases it: each move is checked against the button's bounds,
  because a touch stays captured by the button it started on.
* Prompts (device off, Remember this device) are inline strips, never modals, so nothing covers
  PTT.
* **DMR tile:** the network picker (with the *Other networks* heading) and, where the server
  is the connection, the server picker, so DMR's target is chosen before it is turned on
 . While DMR is on, a change shows an inline strip in the tile ("DMR is on:
  disconnect from … and sign in to …?") before it is sent. Listeners see the network and
  server as text.
* **Talkgroups** tab (both levels; read-only when listening; its own section tab on a phone): the
  station's panel for the network in use (REMOTE-API 5a), drawn as it comes: info, note and
  error lines, *Add static* with the slot picker (or "TS2 (simplex)"), the "n of limit" line,
  the rows with Remove, the panel's actions (a transmitting one is marked and always asks
  first) and the *Last keyed* line. Fetched when shown, on Refresh, after a change and when
  the network changes; never on a timer.
* **Audio:** the device processing switch (echo cancellation, gain control, noise suppression;
  off by default, remembered per browser), microphone gain (−12 to +18 dB) and level, the
  session buffer (station value to 300 ms), noise reduction and per-mode mute at the station.
  The microphone stays open for a minute after a transmission so the next one starts at once.
* **Audio format** (Audio tab): Automatic (Opus where the browser's WebCodecs can decode it, PCM
  otherwise) or PCM; a change reconnects at once. The connection indicator shows the codec.
* **Sound:** the station's audio plays whenever the page is open, at both levels; there is no
  Listen button to press. Browsers only start sound after a click, tap or key press on the
  page, so any of those unlocks it (signing in counts); until then a full-screen *Tap to start
  listening* card covers the console (nothing underneath can be pressed by mistake) and the
  sound button says *Tap for sound*. After that it reads *Sound on* / *Sound off* and turns this device's
  sound off and on (off also stops the audio stream).
* **Own transmission:** with *Include my transmissions*, listen consoles hear the station
  transmit; the control console never plays it (it is the device talking, so its voice would
  come back through its speaker into its microphone and feed back).
* **Stutter:** when playback runs dry three times in 10 s although the station sent without a
  pause (the late frame follows the previous one with no sequence gap; the station skips 16
  numbers after 200 ms without audio, such as between calls), the console raises the session
  buffer by 50 ms (up to 300) for both directions and says so. The start of the next call is
  never counted.
* The phone's connection indicator shows the mode only (`WebSocket`, `HTTP mode`); wider
  layouts add codec and buffer.

## 6. Screenshots

Current screenshots of the browser console and the Android app are in the user guide at
<https://reddv.harveylabs.net/guide/remote/>.

Layout checks: PTT stays visible on a scrolled wide page; a touch that slides off
PTT releases it; a phone on its side (844 × 390) keeps the phone layout and its bottom bar.
