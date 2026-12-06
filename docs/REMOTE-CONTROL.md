# Remote control and listening: design

**Status:** built. The wire contract is [REMOTE-API.md](REMOTE-API.md), the
client layout rules are [REMOTE-CONSOLE-UI.md](REMOTE-CONSOLE-UI.md), and the test plan is
[REMOTE-TESTS.md](REMOTE-TESTS.md). The Android app, RedDV Remote, lives in its own repository.

## Goal

Operate a RedDV station fully from another device on the local network (a laptop or a
phone browser now, an Android app later): hear every call, see the station, change mode,
talkgroup and reflector, transmit, reply, and hold a whole QSO. Separately, let anyone
allowed simply listen. Reaching the station from outside the LAN (VPN, relay) is not
RedDV's concern; a reverse proxy such as HAProxy may sit in front and is supported.

## Two levels

| Level | What it allows | Path prefix |
| --- | --- | --- |
| **Listen** | Hear received audio and our own transmissions; see the station, activity and Lastheard. Nothing can be changed. | `/listen/` |
| **Control** | Everything the console offers, including PTT. | `/control/` |

Both levels share **one port** and one scheme (HTTPS or HTTP); they differ only by path so a
reverse proxy can gate them separately (for example listen open to the internet, control
LAN-only). Each level uses a WebSocket when the connection can be upgraded, and falls back
to plain HTTP (an event stream, a streaming audio download and posted microphone chunks)
when it cannot; the console shows which it achieved. The current browser monitor (two
ports, `/` and `/mobile`) is replaced.

Listener count is shown quietly near the status bar of the local window. A remote
controller is shown prominently (see [Local window](#local-window)).

## Access: who may connect

### Address rules (existing)

Setup › Remote control › *Who can connect*: This PC only (default), My local network (this
PC's subnets, refreshed every minute), Any private network (10/8, 172.16/12, 192.168/16,
100.64/10, 169.254/16, fc00::/7, fe80::/10), Anywhere, or Only the listed addresses. IPv4
and IPv6. This PC is always allowed.

### Behind a reverse proxy

* **Trusted proxies:** a list of proxy addresses. Only requests from one of them have their
  `X-Forwarded-For` / `Forwarded` (and `X-Forwarded-Proto` / `-Host`) headers believed, so the
  address rules, private-network limits and device rules see the real client.
* A request carrying forwarding headers from an address that is **not** a trusted proxy is
  treated as **not private** (stricter), and Setup shows a notice naming that address.
* **Public address:** the URL the station is reached at from outside, e.g.
  `https://radio.example.com` or `https://example.com/reddv`. It may include a path; RedDV
  serves every page and link under it. Used to build invite links. When empty, a trusted
  proxy's `X-Forwarded-Proto` / `-Host` fill in; otherwise the local address is used.

### Devices

Recognising a device is separate from letting it in. A recognised device carries a key and
gets its own settings (level, idle timeout); an unrecognised one gets the level's defaults.
Checked in this order:

1. **Invite link** (primary). In Setup you create a device (name, level, idle timeout) and
   RedDV gives a personal link with a long random key, built on the public address. Opening
   it once stores the key in that browser or app.
2. **Approve at the station.** A device asks to be remembered and names itself; the local
   window shows the request; you approve it and set its options.
3. **IP address rules.** An address or network with its own options (e.g. everything from
   a work range gets 8 h). Never overrides a device with its own entry.

One **Devices** list in Setup › Remote control: name, level, idle timeout, last seen, Edit,
Revoke. Revoking kills that device's key at once. Suspended devices (see
[Guessing protection](#guessing-protection)) are re-enabled there.

### App devices (Android)

The RedDV app is enrolled once and then stays enrolled.

* **Enrolling**, either way:
  1. **Scan a QR code** shown in local Setup › Remote control › *Add phone*. It holds the base
     URL, the Instance ID, the certificate fingerprint and a **one-time enrolment code** that
     works once and expires after **10 minutes**.
  2. **Sign in with Instance ID and password** (plus the authenticator code when TOTP is on).
     A PIN is **not** accepted for app enrolment; with a PIN-only control level the app uses
     the QR route.
* At enrolment the app creates a key pair in **Android's hardware keystore**. RedDV keeps
  only the public key; every connection signs a fresh challenge from RedDV. The private key
  never leaves the phone.
* **Permanent:** an enrolled app device has no 72-hour or 30-day limit. It ends only when
  revoked or suspended. Changing the password or the Instance ID does not un-enrol it.
  *Revoke all app devices* in Setup clears every one at once.
* **Unlock to control** (station setting, **on by default**): the app's key is created so it
  only works after the phone's fingerprint, face or screen lock (Android enforces this in
  hardware, and RedDV checks Android's key attestation at enrolment). Listening needs no
  unlock; going into control asks for one touch. With the setting off, the app connects to
  control without an unlock.
* App devices show in the Devices list as "Pixel 8 (app)".

## Authentication

Each level is configured separately, each with its own PIN or password.

| Level | Options | Default |
| --- | --- | --- |
| Listen | Open · PIN · Password · Registered devices only | Open |
| Control | PIN · Password · Registered device · Registered device + PIN or password | Registered device + PIN |

* Control can never be weaker than listen (a protected listen with an open control is not
  possible; control has no Open option at all).
* **Private networks only by default:** an **open listen** and **control by PIN** are
  limited to private-network clients. Each can be overridden, with a strong warning that the
  station is being exposed.
* **Instance ID:** control's username. An 8-digit number (10000000–99999999) generated on
  first start and kept in `settings.db`, shown in Setup (copyable) and changeable there.
  Pre-filled for private-network clients, typed by others. It names the station; it is not a
  secret. Changing it ends current remote sessions; registered devices keep their keys.
* **PIN minimums** (warned below, not blocked): 4 digits for listen, 6 for control.
* **Password strength** (live Weak / OK / Strong meter; weak is warned, not blocked): strong
  is at least 12 characters with at least 3 of lower case, upper case, digits and symbols, or a
  passphrase of at least 20 characters. Always weak if it contains the callsign, the Instance ID
  or "RedDV", is on a built-in list of common passwords, or is a simple pattern (repeats,
  keyboard runs).
* **Authenticator code (TOTP, optional)** for any level that uses a password: *Also require an
  authenticator code*. Standard RFC 6238 codes (6 digits, 30 s) that every authenticator app
  reads. Enrolled in local Setup: RedDV shows a QR code and the secret as text, labelled
  "RedDV VK2ABC (48213907)", and only switches TOTP on after a correct code is typed back.
  At sign-in: password, then the code. The previous, current or next code is accepted (a
  90-second window for clock drift); each code works once; wrong codes count towards the
  guessing protection. No recovery flow: if the authenticator is lost, untick and re-tick at
  the PC to enrol again (this also forgets remembered sign-ins). The PC's clock must be right;
  the security log notes codes that keep arriving one step off.

### Guessing protection

* Every wrong PIN or password is answered after 1 s.
* 5 wrong attempts from one address within 15 min block that address for 15 min (per level).
* More than 20 wrong attempts overall within 15 min slow control logins to 5 s each for
  everyone and show a notice locally. Never a full lockout (it would lock the owner out).
* 10 wrong PINs in a row from a registered device suspend that device until re-enabled.
* This PC (loopback) is never blocked.
* **Security log** (Data manager): logins, failures, blocks, sessions ended at the station,
  timeouts, devices registered, suspended or revoked, and refused connections (level `access`,
  event `denied`: an address outside *Who can connect*, or a proxy not in *Trusted proxies*;
  one entry per address every 10 minutes, so scanners cannot flood it). The last 1,000 entries
  or 90 days.

### Sessions

* **Control:** PIN or password (and code) asked at the start of a session unless remembered.
  Reconnecting within the grace period is the same session. A session ends at the idle
  timeout, when ended at the station, when the grace period expires, or after **24 h**.
* **Remember me** (browsers, control): an optional tick box at sign-in. The remembered sign-in
  has a **72-hour sliding window** (each connection moves the expiry 72 h on) and a **30-day
  hard limit** from the full login, after which a full login is needed however often the
  device connects. While remembered, the 24 h session limit renews by itself. Forgotten early
  by: changing the control PIN or password, changing the Instance ID, turning TOTP on or off or
  resetting it, revoking or suspending the device, *Sign out* on the remote, or *Forget
  remembered sign-ins* in Setup (all, or one entry from the list beside Devices). Take back
  control does not forget it: the remote does not reconnect by itself, but its Reconnect button
  works without typing.
* **App devices** are enrolled permanently (see [App devices](#app-devices-android)).
* **Listen with a PIN or password:** the browser or app is remembered for **30 days**. The
  listener idle timeout ends inactive sessions without asking for the PIN again. Changing the
  listen PIN or password signs everyone out.

## HTTPS

Setup › Remote control › *Connection security*:

* **HTTPS with RedDV's own certificate** (default). Made at first start; covers `localhost`,
  the PC's name, its LAN addresses and the public address; regenerated when those change or
  with *New certificate*. Browsers warn once until it is accepted or installed (*Export
  certificate*). Invite links carry its fingerprint so the Android app can pin it.
* **HTTPS with my certificate.** RedDV keeps a managed copy of the certificate and key in its
  data folder (key readable only by the user), installed from Setup (*Install certificate…*)
  or the command line:

  ```
  reddv --install-cert <fullchain.pem> <privkey.pem>
  ```

  It checks the pair (parses, key matches, not expired; warns if the public address is not
  covered), swaps it in atomically and exits **0** installed, **1** invalid (old certificate
  kept) or **2** could not write, printing one line with the new expiry. It works whether
  RedDV is running or not. A running RedDV watches the managed copy and reloads it: new
  connections use the new certificate, open sessions carry on; a bad certificate is refused and
  the old one kept, with an error in Setup and the status bar. Setup shows the expiry and
  RedDV warns 14 days before. With a CA certificate the Android app validates normally instead
  of pinning; the invite says which. Automated renewal (certbot deploy hook, win-acme, acme.sh)
  is the user's own service; the docs show the command.
* **Plain HTTP.** For use behind a TLS-terminating proxy only. Shown with a warning; control
  logins are refused unless they arrive through a trusted proxy or from this PC. Listening
  still works.

Browsers only allow the microphone on HTTPS pages (or on the PC itself), so transmitting from
a browser needs HTTPS somewhere: in RedDV or at the proxy.

## Control safety

* **One controller at a time.** A second control login while one is active is refused with a
  message naming the active device (the local operator can end the active one).
* **PTT heartbeat.** While PTT is held the remote sends a heartbeat; if it stops, RedDV
  releases PTT within about a second.
* **PTT time limit:** the same limit as local (Setup › AMBE, 3–5 min). The remote shows a
  countdown.
* **Network drop:** PTT released (heartbeat); the session is kept for a **60 s grace
  period**; the local window shows "connection lost, waiting…". If the remote returns in time
  it resumes without signing in. After the grace period the session ends and local control
  unlocks.
* **Kicked stays kicked.** Ending a session at the station unkeys first if transmitting,
  revokes the session key, and tells the remote why ("ended at the station"). Clients must not
  reconnect automatically after that; they show a Reconnect button. A network drop may
  reconnect automatically.
* **Idle timeouts:** control and listen each have one (on with a time, or off), default
  **30 min**. Watching is not activity for control; commands are. Devices can have their own.

### Local window

While a remote controls the station:

* A prominent banner: who (device name, address) and since when, with **Take back control**.
* The local controls are view-only; calls, Lastheard and audio keep working.
* **Take back control:** unkeys first if transmitting, ends the session (kicked stays kicked),
  and optionally blocks remote control for a chosen time (e.g. 10 min).
* **One click from the PC:** pressing PTT or any control while a remote session exists offers
  "Remote session from 192.168.1.42 (laptop), idle 2 h 10 min. Take back control?".
* **Local speaker:** muted while a remote controls and restored when the session ends. A
  local control unmutes and re-mutes it to monitor; this never affects the remote session.

## The console

One responsive, phone-first console for browsers (the reference client), with the same
structure the Android app follows. Layout, panels and the rules that are not optional are in
[REMOTE-CONSOLE-UI.md](REMOTE-CONSOLE-UI.md). The PTT button is never hidden.

Included remotely: station status, mode tiles, mode and network selection, reflector, module
and Link/Unlink, the DMR dial and talkgroups, Lastheard with call log search and Reply, PTT and
Reply, QSO hold and Reset, per-mode mute, noise reduction level, device on/off (off asks for
confirmation; a failed on shows its error), and Update (refresh lists). Left at the PC: Setup,
the Data manager, sound and COM devices, plugins, the setup wizard.

## Audio

* **Formats:** agreed in the hello exchange. PCM is required; **Opus** is optional for the
  protocol but **built from day one** in RedDV and the browser console (libopus, BSD).
* **Received audio** (both levels): RedDV's 8 kHz stream, received calls and, unless *Include
  my transmissions* is off, our own transmissions (mixed where they overlap).
* **Remote microphone** (control): 16 kHz, PCM or Opus, into RedDV's own microphone chain
  (RNNoise at the chosen level, low-pass, 8 kHz to the vocoder), exactly as a local
  microphone. The device's own processing (echo cancellation, auto gain, noise suppression) is
  off by default with a switch on the remote. The remote has a mic level meter and gain.
* **Smoothing buffer:** Setup › Remote control, default and recommended **150 ms**, 60–300 ms.
  RedDV buffers each remote's microphone audio by it and tells clients to buffer playback by
  it. A console may raise its own buffer for the current session (up to 300 ms, never below
  the station value), applied in both directions, not saved.
* Half-duplex PTT tolerates 150–300 ms end to end.

## Android

A separate repository, frontend only: a native Kotlin app (foreground service so audio keeps
going with the screen off, Bluetooth headsets and PTT buttons, low-latency audio). It is built
to [REMOTE-API.md](REMOTE-API.md) and [REMOTE-CONSOLE-UI.md](REMOTE-CONSOLE-UI.md) once those
are locked down, and pins the API version it implements. RedDV's simulator (`backend`
simulated) serves the full remote API, so the app can be developed and tested without a radio
or going on air.

## Settings (Setup › Remote control)

| Setting | Default |
| --- | --- |
| Serve remote access | off |
| Port | 8080 |
| Connection security | HTTPS with RedDV's own certificate |
| Who can connect | This PC only |
| Allowed addresses (for *Only these*) | empty |
| Trusted proxies | empty |
| Public address | empty |
| Listen: authentication | Open (private networks only) |
| Listen: PIN / password | empty |
| Listen: idle timeout | on, 30 min |
| Control: allowed | off until set up |
| Control: authentication | Registered device + PIN |
| Control: PIN / password | empty |
| Control: idle timeout | on, 30 min |
| Control: authenticator code (TOTP) | off |
| Listen: authenticator code (TOTP, with a password) | off |
| App devices must unlock with fingerprint/face to control | on |
| Instance ID | generated |
| Include my transmissions | on |
| Smoothing buffer | 150 ms |
| Devices | empty |

## Build stages

Each stage is testable on its own and gets a build.

1. **Listen level:** one port, paths, WebSocket and HTTP fallback, authentication for listen,
   HTTPS (own certificate, my certificate with `--install-cert`, plain HTTP), devices and
   invites, trusted proxies, security log. Replaces the browser monitor.
2. **Control API and safety:** control authentication and Instance ID, sessions, heartbeat,
   one controller, grace period, Take back control, idle timeouts, local banner and speaker
   handling, Remember me, TOTP enrolment and sign-in. Built, with the PCM remote microphone.
3. **Browser console:** the responsive console against the API, desktop and phone browsers.
   Built, with the device-processing switch from stage 4.
4. **Opus** both ways, smoothing-buffer polish. (The PCM remote
   microphone through RedDV's noise reduction was built in stage 2, so remote PTT could be tested.)
   Built.

Then: test the browser console thoroughly on desktop and phone, add screenshots to
REMOTE-CONSOLE-UI.md, lock down the API for Android. App enrolment (QR, keystore keys,
attestation) is built and tested with the Android app.
