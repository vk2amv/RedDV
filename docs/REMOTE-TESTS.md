# Remote access: test plan

Run these on Windows with the latest test build. Each test says what should happen; note any
difference (with a screenshot if it is visual) and the stage number.

**On air:** only steps marked **(air)** transmit, and only to the BrandMeister parrot, private
call **9990**, kept short. Everything else uses the simulator or does not key up. Simulator
tests: start RedDV with an empty data folder (`set REDDV_DATA_DIR=C:\RedDV-sim` then `reddv`),
Setup › General › Hardware *AMBE vocoder on a COM port* (the simulator plays it).

Set-up for most tests: Setup › Remote control › *Serve remote access* on, *Who can connect*
*My local network*, *Allow remote control* on, *Control sign-in* *PIN* with a 6-digit PIN,
Save. The status block at the bottom of that page shows the address (`https://<pc>:8080/…`).

## Stage 1: listening

| # | Do | Expect |
| --- | --- | --- |
| 1.1 | On the PC open Menu › Open browser monitor. | The browser warns about the certificate once; after accepting, the listen console opens (no sign-in: open listening on a private network). The chip says *WebSocket · Opus* (or *PCM*). |
| 1.2 | Make a call arrive (simulator: Simulate menu; or a real call). If the page shows *Tap to start listening*, tap or click it first. | Audio plays in the browser without pressing any Listen button; the caller, mode tiles and Lastheard update; the PC status bar says *1 listening*. |
| 1.3 | Same from your phone on Wi-Fi (`https://<pc-address>:8080/listen/`). | Phone layout: station line and caller at the top, the sound button pinned at the bottom (*Tap for sound* until you tap the page, then *Sound on*). |
| 1.4 | Setup › *Listen sign-in* *PIN* (4+ digits), Save. Reload the phone. | Both browsers are signed out; the phone asks for the PIN; a wrong PIN answers after about 1 s; the right one signs in and is remembered on reload. |
| 1.5 | Five wrong PINs in a row from the phone. | *Too many wrong attempts… 15 minutes*; Data manager › Security log shows the failures and the block. The PC itself is never blocked. |
| 1.6 | *Password* with *Set up…* authenticator code (scan the QR with your authenticator app). | Sign-in asks for the password, then *Authenticator code*; each code works once. |
| 1.7 | Devices › *Invite a device…* (Listen), open the link on the phone; then *Listen sign-in* *Registered devices only*. | The invited phone gets in without typing; another browser is told it needs a registered device. Revoke the phone: it is disconnected at once. |
| 1.8 | Phone: Menu › *Remember this device…*, name it. | The PC asks *Remember this device?*; Approve: the phone is remembered. |
| 1.9 | *Who can connect* *This PC only*. | The phone can no longer connect; the PC still can. |
| 1.10 | Behind HAProxy (if set up): add the proxy to *Trusted proxies* and the *Public address*. | Works through the proxy; the Security log shows the phone's real address, not the proxy's. Without the trusted-proxy entry the browser gets *does not allow connections from your address*, the Security log has a `denied` entry, and Setup › Remote control shows a notice naming the proxy. |
| 1.11 | *HTTPS with my certificate*: run `reddv --install-cert fullchain.pem privkey.pem` in a command prompt while RedDV runs. | It prints one line with the expiry and exits 0; within 5 s new connections get the new certificate. A wrong key exits 1 and keeps the old one. |
| 1.12 | *Include my transmissions* on, then key up locally to the simulator. | Listeners hear your own transmission too. |

## Stage 2: control and safety (simulator first)

| # | Do | Expect |
| --- | --- | --- |
| 2.1 | Laptop browser: `https://<pc>:8080/control/`. | Sign-in shows the Instance ID filled in, PIN, *Name this device*, *Remember me on this device*. A wrong PIN is refused; the right one opens the console. |
| 2.2 | Look at the PC. | An orange banner: *Remote control: <name> (<address>) · since … · idle …*, with *Listen here* and *Take back control*. The PC speaker is muted (tick *Listen here* to hear). |
| 2.3 | On the PC press PTT or change the mode. | Nothing changes on air; *Take back control?* appears naming the remote. Cancel it. |
| 2.4 | From the laptop: device on, DMR on, talkgroup or private ID, hold PTT 3 s. | The station transmits (simulator); the laptop shows *TX · 4:5x left*; the PC banner says *transmitting*. Releasing stops it. |
| 2.5 | Hold PTT, then pull the laptop's network cable (or turn Wi-Fi off) for 10 s. | The station stops transmitting within about 1 s. The banner says *connection lost, waiting N s*. Reconnect the network within 60 s: the laptop resumes without signing in. |
| 2.6 | Same, but stay off the network for more than 60 s. | The session ends; the banner goes; the laptop must sign in again. |
| 2.7 | Phone: try to sign in to control while the laptop controls. | *Another device is controlling the station: <laptop>.* |
| 2.8 | PC: *Take back control* with *10 min* block. | The laptop shows *Session ended at the station.* and does **not** reconnect by itself; its Reconnect is refused for 10 min (*Remote control is blocked…*); the PC shows *Allow remote control now*. |
| 2.9 | Allow it again; on the laptop press Reconnect. | With *Remember me* ticked earlier, it signs in without typing. |
| 2.10 | Change the control PIN in Setup and Save. | The controller is signed out and remembered sign-ins are forgotten (Reconnect now asks for the PIN). |
| 2.11 | Set the controller idle timeout to 1 min; leave the laptop untouched. | After 1 min: *Signed out after 1 minute idle.* |
| 2.12 | Hold PTT for the whole PTT time limit (Setup › AMBE, simulator only). | The countdown runs down to 0:01 and TX ends at the station at the limit; the remote shows PTT released even while the button is still held, and does not key up again. |
| 2.13 | *Control sign-in* *Registered device + PIN*: invite the laptop at level *Control*. | Only the invited browser can control; it still needs the PIN. |
| 2.14 | Data manager › Security log. | Sign-ins, failures, *endedAtStation*, *pttReleased* (heartbeat or connection lost) and blocks are listed. |

## Stage 3: the browser console

| # | Do | Expect |
| --- | --- | --- |
| 3.1 | Laptop: resize the window from wide to narrow. | Wide (PTT column on the right) → medium (two columns) → phone (bottom bar), live. Menu › Layout forces Wide or Phone. |
| 3.2 | Wide: scroll the page down with a long Lastheard. | PTT and Reply stay in view. |
| 3.3 | Phone portrait: Station, Heard, Audio sections; scroll each. | The PTT bar never moves or gets covered, including with the on-screen keyboard open (type a talkgroup). |
| 3.4 | Phone: hold PTT, slide the finger off the button. | TX stops at once. A long press never opens a menu or selects text. |
| 3.5 | Phone: hold PTT, press the home button / lock the screen. | TX stops at once. |
| 3.6 | Tap PTT quickly (under 0.3 s), wait, tap again. | The first tap keeps TX on (*Transmitting: tap to release*), the second ends it. Same for Reply. |
| 3.7 | Laptop keyboard: hold Space; Shift+Space; Ctrl+Space, then Space. | PTT while held; Reply while held; Ctrl+Space keeps PTT on until the next Space or Ctrl+Space. Not while typing in a field. |
| 3.8 | Rotate the phone to landscape. | The phone layout stays, with a slimmer bottom bar. |
| 3.9 | Device switch off. | An inline *Turn the device off? …* strip (never a dialog over PTT); Cancel keeps it on. |
| 3.10 | After a call: Reply; the ↩ on a Lastheard row; Reset. | *Reply → <path>*, *Others muted N s* with Reset, the held path's rows highlighted. |
| 3.11 | Talkgroups tab on BrandMeister, TGIF with a token, and FreeDMR: open it, Add static, Remove, Refresh. Then open it as a listener. | The station's panel as on the desktop: the rows update after each change and nothing is transmitted. No refresh on its own (watch for 2 minutes). A listener sees the rows and info but no Add, Remove or actions. A transmitting *Disconnect all* (key-up networks) is marked and asks first in an inline strip. |
| 3.14 | DMR tile: with DMR off, pick another network and server; turn DMR on. With DMR on, pick another network. | Off: nothing connects until DMR is turned on, then it signs in to what the tile shows. On: an inline strip in the tile asks first; Cancel leaves the network as it was. |
| 3.12 | Menu › Update › Update BrandMeister and FreeDMR masters. | *Update started at the station*, then the summary when done. |
| 3.13 | Proxy without WebSocket support (or block WebSockets). | The chip says *HTTP mode*; listening, PTT and audio still work (about 0.2 s more delay). |

## Stage 4: audio (Opus)

| # | Do | Expect |
| --- | --- | --- |
| 4.1 | Chrome, Edge and Firefox on the PC, and the phone browser. | The chip shows *Opus* where the browser supports it, otherwise *PCM*. Audio tab › *Audio format* shows whether the microphone goes as Opus too. |
| 4.2 | Audio tab › *Audio format* *PCM*, then *Automatic*. | It reconnects at once each time; audio keeps working. |
| 4.3 | Microphone gain and level meter while holding PTT. | The meter moves; gain changes the level. |
| 4.4 | Weak Wi-Fi (walk away from the access point) while listening. | If audio stutters repeatedly: *The audio was stuttering: the smoothing buffer is now 200 ms…*. Choosing a larger buffer in the Audio tab also smooths the transmit side. |
| 4.5 | **(air)** With your approval: from the phone, private call 9990 on BrandMeister, say a few words, release. | The parrot plays you back; it sounds as clear as from the PC microphone (noise reduction at the station's level applies). Try once in WebSocket and once in HTTP mode if a proxy is set up. |
| 4.6 | **(air)** Same through HAProxy from outside the LAN (if set up). | Same result; the Security log shows the real client address. |

## Stage 6: app devices (needs RedDV Remote for Android)

| # | Do | Expect |
| --- | --- | --- |
| 6.1 | Setup › Remote control › Devices › *Add phone…* (remote control on and saved). | A QR code, *Scan this with the RedDV app within 10 minutes.*, and a countdown; a code works once. |
| 6.2 | With the app: scan the code; sign in to control and to listen; lock the phone and try to control. | The phone appears as "<name> (app)"; control asks for the fingerprint/face/screen lock; listening does not. |
| 6.3 | *Revoke all app devices*. | Every phone is disconnected at once and must enrol again. |
| 6.4 | Turn *App devices must unlock to control* off, enrol an emulator; turn it on again. | The emulator enrols (unattested); with the setting back on it can listen but not control. |

## Other checks

| # | Do | Expect |
| --- | --- | --- |
| E.1 | Audio tab on the PC: noise reduction Off/Low/Medium/High; F2/F3; *Test* (click: 5 s; hold: up to 20 s). | Plays back without, then with noise reduction; nothing is saved. |
| E.2 | Data manager: call log search, CSV and ADIF exports, Lists edits, Settings export/import. | Search, exports, edits and import work as described in the user guide. |
