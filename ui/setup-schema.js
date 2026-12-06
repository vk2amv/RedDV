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

// Setup dialog layout. Keys are the camelCase field names of reddv_core::Config.
// type: text | password | number | bool | select | range | port (the COM ports present) | servers
// dependsOn: disabled unless that toggle is on. showFor: shown only while another field has one of the listed values.
"use strict";

const QRG = [-1100, -1000, ...Array.from({ length: 37 }, (_, i) => -900 + i * 50)];
const opt = (values, labels) => values.map((v, i) => ({ value: v, label: labels ? labels[i] : String(v) }));

window.SETUP_SCHEMA = [
  {
    id: "general", title: "General", fields: [
      { key: "myCall", label: "Callsign", type: "text", maxlength: 8, upper: true },
      { key: "frequency", label: "Frequency (Hz)", type: "text", inputmode: "numeric", help: "Plain digits, e.g. 434300000" },
      { key: "device", label: "Hardware", type: "select", options: opt(["ambeSerial", "ambeServer", "plugins"], ["AMBE vocoder on a COM port (ThumbDV, BAO3000…)", "AMBE vocoder via AMBEserver (UDP)", "None: vocoder plugins only"]), help: "Vocoder plugins work alongside any choice here: for example the ThumbDV for D-STAR, DMR, Fusion and NXDN plus the IMBE plugin for P25. Choose per codec in Setup › Plugins. If the vocoder hardware is missing, the modes a plugin covers still work." },
      { key: "comport", label: "Radio COM port", type: "port", showFor: { device: ["radio"] } },
      { key: "invertDtr", label: "Invert DTR", type: "bool", showFor: { device: ["radio"] } },
      { key: "ambeComport", label: "Vocoder COM port", type: "port", showFor: { device: ["ambeSerial"] } },
      { key: "ambeSpeed", label: "Vocoder serial speed", type: "select", options: opt([230400, 460800, 921600]), number: true, showFor: { device: ["ambeSerial"] }, help: "ThumbDV and BAO3000: 460800." },
      { key: "ambeServerHost", label: "AMBEserver host", type: "text", showFor: { device: ["ambeServer"] } },
      { key: "ambeServerPort", label: "AMBEserver port", type: "number", min: 1, max: 65535, showFor: { device: ["ambeServer"] } },
      { key: "power", label: "TX power", type: "range", min: 10, max: 255 },
      { key: "modeTimerRf", label: "RF mode timer (s)", type: "text", inputmode: "numeric" },
      { key: "modeTimerNet", label: "Network mode timer (s)", type: "text", inputmode: "numeric" },
      { key: "rxtxColors", label: "Colour the display on RX/TX", type: "bool" },
      { key: "invertRxtxColors", label: "Invert RX/TX display", type: "bool" },
      { heading: "Hotspot details" },
      { note: "Sent to DMR networks when RedDV signs in: BrandMeister shows them on the hotspot's page and map." },
      { key: "location", label: "Location", type: "text", maxlength: 20, help: "Up to 20 characters, e.g. Sydney" },
      { key: "latitude", label: "Latitude", type: "text", maxlength: 8, help: "Signed degrees, e.g. -33.8688" },
      { key: "longitude", label: "Longitude", type: "text", maxlength: 9, help: "Signed degrees, e.g. +151.2093" },
      { key: "description", label: "Description", type: "text", maxlength: 19, help: "Up to 19 characters" },
      { key: "url", label: "Website", type: "text", maxlength: 124, help: "e.g. reddv.harveylabs.net or your QRZ page" },
      { key: "alwaysOnTop", label: "Keep window on top", type: "bool" },
      { key: "language", label: "Language", type: "select", options: opt(["English", "Japanese", "Chinese", "Korean"]), help: "Takes effect after restart. Translations arrive in a later milestone." },
    ],
  },
  {
    id: "calllog", title: "Call log", fields: [
      { note: "RedDV keeps every call heard and sent in the call log (calllog.db in the data folder). Search it from the box on the Lastheard tab." },
      { key: "callLogLimit", label: "Keep calls", type: "select", options: opt(["size", "age"], ["Up to a file size", "For a number of days"]), help: "When the limit is reached the oldest calls are removed first." },
      { key: "callLogMaxMib", label: "Maximum size (MiB)", type: "number", min: 1, max: 1048576, showFor: { callLogLimit: ["size"] }, help: "1024 MiB holds several million calls." },
      { key: "callLogMaxDays", label: "Keep for (days)", type: "number", min: 1, max: 36500, showFor: { callLogLimit: ["age"] } },
      { action: "clearCallLog", label: "Clear call log", confirm: "Delete every call from the call log? This cannot be undone.", okLabel: "Clear", done: "Call log cleared", help: "Deletes every call. Lastheard keeps showing this session's recent calls." },
    ],
  },
  {
    id: "listening", title: "Listening", fields: [
      { note: "RedDV plays every connected mode and DMR talkgroup. Reply (next to PTT, or ↩ on a Lastheard row) answers on the path a call came in on." },
      { key: "overlapPriority", label: "When calls overlap", type: "select", options: opt(["first", "selected"], ["First call holds the speaker", "Selected mode has priority"]), help: "First call: a call keeps the speaker until it ends; calls on other paths meanwhile are listed in Lastheard as not played. Selected mode: a call on the mode selected for PTT cuts in over a call on another mode." },
      { key: "qsoHoldAfterTx", label: "Hold the QSO after I transmit", type: "bool", help: "After you transmit with PTT, mute the other paths until the QSO goes quiet, so a call elsewhere does not talk over it. Reply always holds its QSO." },
      { key: "qsoHoldSecs", label: "QSO hold (s)", type: "number", min: 5, max: 600, help: "How long after the last activity on the QSO's path, received or sent, the other paths stay muted. Reset (under PTT) ends it at once." },
    ],
  },
  {
    id: "dmr", title: "DMR", fields: [
      { key: "dmrId", label: "Hotspot ID", type: "number", min: 1, max: 999999999, help: "The ID RedDV signs in with: your DMR ID plus a two-digit suffix, e.g. 505123401." },
      { key: "dmrIdSimple", label: "Simple-mode ID", type: "number", min: 1, max: 999999999, help: "The caller ID used in DMR+ simple mode. Normally your DMR ID." },
      { key: "dmrNoInband", label: "No in-band data", type: "bool" },
      { key: "dmrQrg", label: "QRG correction", type: "select", options: opt(QRG), number: true },
      { key: "dmrDuplex", label: "Duplex sign-in (two time slots)", type: "bool", help: "Off: simplex hotspot with one slot (BrandMeister uses TS1). On: TS1 and TS2 are separate, so you can choose the transmit slot and unlink each slot. Takes effect at the next sign-in. XLX and URF always use TS2." },
      { note: "The network is chosen on the main screen, next to the mode. It lists only the networks turned on with Use on the pages below; BrandMeister is on to start with." },
    ],
  },
  {
    id: "dmr-bm", title: "BrandMeister", sub: true, fields: [
      { key: "dmrUseBm", label: "Use BrandMeister", type: "bool", help: "Show BrandMeister in the network list on the main screen." },
      { key: "dmrMaster", label: "Master", type: "bmMaster", help: "Your nearest BrandMeister master, from the master list (Update › DMR masters). Other address: type an IP address or host name." },
      { key: "dmrPort", label: "Master port", type: "number", min: 1, max: 65535, help: "The setup wizard fills in BrandMeister's usual hotspot port. Change it only if your master uses another." },
      { key: "dmrPassword", label: "Hotspot password", type: "password", help: "Set in BrandMeister SelfCare › Hotspot security." },
      { key: "bmApiKey", label: "API key", type: "password", help: "From BrandMeister SelfCare › Profile › API keys. Lets the Talkgroups tab link and disconnect talkgroups without transmitting." },
    ],
  },
  {
    id: "dmr-tgif", title: "TGIF", sub: true, fields: [
      { key: "dmrUseTgif", label: "Use TGIF", type: "bool", help: "Show TGIF in the network list on the main screen." },
      { key: "tgifPassword", label: "Hotspot Security Key", type: "password", help: "The Hotspot Security Key for this hotspot's DMR ID, from TGIF Self Care. RedDV signs in to tgif.network with it. The plain passw0rd still connects, but as a legacy sign-in: TGIF then refuses the Static TG API below." },
      { key: "tgifApiToken", label: "Static TG API token", type: "tgifToken", help: "From TGIF Self Care › Static TG API Tokens, made for the DMR ID RedDV signs in with. It is not the Hotspot Security Key. With it, the Talkgroups tab lists, adds and removes TGIF static talkgroups without transmitting. Kept on this PC only: never shown to remote consoles." },
    ],
  },
  {
    id: "dmr-freedmr", title: "FreeDMR", sub: true, fields: [
      { key: "dmrUseFreedmr", label: "Use FreeDMR", type: "bool", help: "Show FreeDMR in the network list on the main screen." },
      { key: "freedmrPassword", label: "Password", type: "password", help: "Leave empty to use each server's password from the FreeDMR list (normally passw0rd). The server is picked on the main screen; static talkgroups are set from the Talkgroups tab without transmitting." },
      { key: "freedmrOptions", label: "Options", type: "text", help: "Optional FreeDMR options. Sent at sign-in, separated by ;, e.g. TS1=;TS2=235;DIAL=0;TIMER=10;VOICE=0;SINGLE=0;LANG=en_GB; Make the string with the FreeDMR options calculator (freedmr.uk › Options calculator). The static talkgroups in it (TS1, TS2) are also changed by the Talkgroups tab. Saving while connected sends it straight away; the server can take up to 30 seconds to apply it. Leave empty if unsure." },
    ],
  },
  {
    id: "dmr-dmrplus", title: "DMR+", sub: true, fields: [
      { key: "dmrUseDmrplus", label: "Use DMR+", type: "bool", help: "Show DMR+ in the network list on the main screen." },
      { key: "dmrplusPassword", label: "Password", type: "password", help: "Leave empty to use each master's published password, else PASSWORD (the usual DMR+ password). The master is picked on the main screen from the RedDV lists (Update › Update RedDV lists)." },
      { key: "dmrplusOptions", label: "Options", type: "text", help: "Optional DMR+ options, separated by ;, e.g. StartRef=4000;RelinkTime=60;UserLink=1;TS1_1=262;TS2_1=263. StartRef is the reflector linked at sign-in (4000 for none); TS1_1…TS2_9 are static talkgroups, which the Talkgroups tab also changes. DMR+ reads them when RedDV signs in, so saving while connected signs in again. Leave empty if unsure." },
    ],
  },
  {
    id: "dmr-vkdmr", title: "VK-DMR", sub: true, fields: [
      { key: "dmrUseVkdmr", label: "Use VK-DMR", type: "bool", help: "Show VK-DMR in the network list on the main screen. The master is picked there, from the RedDV lists (Update › Update RedDV lists)." },
      { key: "vkdmrPassword", label: "Password", type: "password", help: "Leave empty to use PASSWORD, VK-DMR's published hotspot password." },
      { key: "vkdmrOptions", label: "Options", type: "text", help: "Optional VK-DMR hotspot options, separated by ;, e.g. TalkerAlias=N;ScanInclude=3801,3802. ForceDMO=Y makes a duplex hotspot act as one slot (TS2). See vkdmr.com › Hotspot configuration. Leave empty if unsure." },
    ],
  },
  {
    id: "dmr-other", title: "SystemX, ADN", sub: true, fields: [
      { key: "dmrUseSystemx", label: "Use SystemX", type: "bool", help: "Show SystemX in the network list on the main screen." },
      { key: "dmrUseAdn", label: "Use ADN Systems", type: "bool", help: "Show ADN Systems in the network list on the main screen." },
      { key: "systemxPassword", label: "SystemX password", type: "password", help: "Leave empty to use each server's published password, else passw0rd." },
      { key: "systemxOptions", label: "SystemX options", type: "text", help: "Optional. SystemX runs FreeDMR-style servers and reads the same keys: TS1=;TS2=235;DIAL=0;TIMER=10; Static talkgroups are also changed by the Talkgroups tab. Leave empty if unsure." },
      { key: "adnPassword", label: "ADN Systems password", type: "password", help: "Leave empty to use each server's published password, else passw0rd." },
      { key: "adnOptions", label: "ADN Systems options", type: "text", help: "Optional. ADN Systems runs FreeDMR-style servers and reads the same keys: TS1=;TS2=235;DIAL=0;TIMER=10; Static talkgroups are also changed by the Talkgroups tab. Leave empty if unsure." },
    ],
  },
  {
    id: "dmr-xlx", title: "XLX", sub: true, fields: [
      { key: "dmrUseXlx", label: "Use XLX", type: "bool", help: "Show XLX in the network list on the main screen." },
      { note: "XLX needs no sign-in details: pick the reflector and module on the main screen. RedDV links the module for you after signing in (a short call to 4001–4026 on TS2) and you talk on TG 9." },
    ],
  },
  {
    id: "dmr-urf", title: "URF", sub: true, fields: [
      { key: "dmrUseUrf", label: "Use URF", type: "bool", help: "Show URF in the network list on the main screen." },
      { note: "URF works like XLX in DMR. The list offers only URF reflectors that serve DMR." },
    ],
  },
  {
    id: "dmr-vex", title: "Vexillum", sub: true, fields: [
      { key: "dmrUseVex", label: "Use Vexillum", type: "bool", help: "Show Vexillum in the network list on the main screen. The servers come from the RedDV list service (Update) once it is live." },
      { key: "vexDmrPassword", label: "Server password", type: "password", help: "Vexillum DMR uses one password per server, set by its operator. Ask the server's operator for it." },
      { note: "Vexillum carries DMR on TS2 only. RedDV links the module for you after signing in (a short private call to 64001–64026) and you talk on TG 7." },
    ],
  },
  {
    id: "dmr-more", title: "Other networks", sub: true, fields: [
      { key: "dmrUseOther", label: "Use other networks", type: "bool", help: "Show the smaller DMR networks from the RedDV lists (Update › Update RedDV lists) in the network list on the main screen, under Other networks. Each has its own servers." },
      { key: "otherDmrPassword", label: "Password", type: "password", help: "Leave empty to use each server's published password, else PASSWORD on DMR+ style networks and passw0rd on the others." },
    ],
  },
  {
    id: "dmr-custom", title: "Custom servers", sub: true, fields: [
      { key: "dmrUseCustom", label: "Use Custom", type: "bool", help: "Show Custom in the network list on the main screen. Needs at least one server below." },
      { key: "dmrCustom", label: "Servers", type: "servers", help: "Other DMR servers using the MMDVM (HomeBrew) protocol. Once one is added, Custom appears in the main-screen network list; pick the server there and use the Talkgroups tab. Options are sent to the server at sign-in (e.g. TS2=505; for FreeDMR-style servers); leave empty if unsure." },
    ],
  },
  {
    id: "dstar", title: "D-STAR", fields: [
      { key: "dstarModule", label: "Local module", type: "select", options: opt(["A", "B", "C", "D", "E"]) },
      { key: "dstarAnnounce", label: "Announce links", type: "bool", help: "After linking, say \"Linked to\" and the reflector and module on your speaker (just under a second after the link is confirmed). Played locally only, never transmitted." },
      { key: "dstarSlowText", label: "Status text", type: "text", maxlength: 20, help: "Up to 20 characters sent in the slow data of every D-STAR transmission; other stations' radios show it with your callsign." },
      { key: "dstarAprs", label: "APRS", type: "bool" },
    ],
  },
  {
    id: "fusion", title: "Fusion", fields: [
      { key: "fusionQth", label: "QTH locator", type: "text", maxlength: 6, upper: true },
      { key: "fusionStatusText", label: "Status text", type: "text", maxlength: 20, help: "Up to 20 characters sent to YSF reflectors when linking, for their station list. Fusion radios do not show it: C4FM voice has no free-text field." },
      { key: "fusionVoice", label: "Transmit voice", type: "select", options: opt(["DN", "VW"], ["DN: AMBE+2 half rate (default)", "VW: IMBE full rate (needs the IMBE plugin)"]), help: "DN works with every Fusion reflector and radio. VW (wide voice) uses the P25 IMBE codec, so it needs the IMBE plugin; XLX reflectors drop VW, so RedDV does not transmit VW on an XLX link. Received calls play in whichever mode they arrive." },
      { key: "fusionAnnounce", label: "Announce links", type: "bool", help: "After linking, say \"Linked to\" and the reflector on your speaker; a name longer than 8 letters and digits (most YSF reflectors) just says \"Linked\". Unlink says \"not linked\". Played locally only, never transmitted." },
      { key: "fusionDgId", label: "DG-ID", type: "number", min: 0, max: 99, help: "Digital Group ID (00–99) sent with your Fusion calls. YSF and FCS reflectors ignore it, so leave it at 0 unless a repeater or gateway you reach routes calls by DG-ID. Received calls play whatever their DG-ID." },
    ],
  },
  {
    id: "ambe", title: "AMBE", fields: [
      { key: "ambeType", label: "Model", type: "select", options: opt(["AMBE3000", "AMBE3003"]) },
      { key: "ambeDmrId", label: "DMR ID (caller)", type: "number", min: 1, max: 999999999, help: "Your personal 7-digit DMR ID, used as the source of calls." },
      { key: "enableRoger", label: "Start/stop tone", type: "bool" },
      { key: "pttLimitMinutes", label: "PTT limit", type: "select", options: opt([3, 4, 5], ["3 minutes", "4 minutes", "5 minutes"]), number: true },
      { heading: "Hardware PTT" },
      { key: "pttKeying", label: "Enable hardware PTT", type: "bool" },
      { key: "pttComport", label: "PTT COM port", type: "port", dependsOn: "pttKeying" },
      { key: "pttIndicator", label: "PTT input", type: "select", options: opt(["CTS", "DSR"]), dependsOn: "pttKeying" },
      { key: "rxIndicatorEnabled", label: "RX indication", type: "bool", dependsOn: "pttKeying" },
      { key: "rxIndicator", label: "RX indicator line", type: "select", options: opt(["DTR", "RTS"]), dependsOn: "pttKeying" },
    ],
  },
  {
    id: "remote", title: "Remote control", fields: [
      { note: "Remote access lets a browser on another computer or phone listen to this station (it sees what RedDV is doing and hears the audio) and, if you allow it, control it: change modes, talkgroups and reflectors and transmit. Open it here with Menu › Open browser monitor." },
      { key: "enableWeb", label: "Serve remote access", type: "bool" },
      { key: "webPort", label: "Port", type: "number", min: 1, max: 65535, dependsOn: "enableWeb", help: "One port for everything. Listening is at /listen/ on it." },
      { key: "webTls", label: "Connection security", type: "select", options: opt(["own", "mine", "http"], ["HTTPS with RedDV's own certificate (recommended)", "HTTPS with my certificate (e.g. Let's Encrypt)", "Plain HTTP (only behind an HTTPS proxy)"]), dependsOn: "enableWeb", help: "RedDV's own certificate: browsers warn once until you accept it or install it (Export certificate below). My certificate: install it below, or from a renewal script with reddv --install-cert fullchain.pem privkey.pem. Plain HTTP sends PINs and passwords unencrypted: use it only behind a reverse proxy that provides HTTPS." },
      { key: "webAccess", label: "Who can connect", type: "select", options: opt(["local", "subnet", "private", "any", "list"], ["This PC only", "My local network (the subnets this PC is on)", "Any private network (other VLANs and routed LANs, not the internet)", "Anywhere, including the internet", "Only the addresses listed below"]), dependsOn: "enableWeb", help: "This PC can always connect. Any private network: 10.x, 172.16–31.x, 192.168.x, 100.64–127.x (VPNs such as Tailscale), link-local and IPv6 fc00::/7. IPv4 and IPv6 both work." },
      { key: "webAllow", label: "Allowed addresses", type: "text", showFor: { webAccess: ["list"] }, help: "Addresses or networks separated by commas, IPv4 or IPv6, e.g. 192.168.1.20, 192.168.10.0/24, fd00:1::/64." },
      { key: "webTrustedProxies", label: "Trusted proxies", type: "text", dependsOn: "enableWeb", help: "Your reverse proxy's address (e.g. HAProxy), so RedDV believes the real client address it forwards. Requests with forwarding headers from anyone else count as coming from the internet." },
      { key: "webPublicUrl", label: "Public address", type: "text", dependsOn: "enableWeb", help: "How the station is reached from outside, e.g. https://radio.example.com or https://example.com/reddv. Used for invite links. Leave empty on a LAN." },
      { heading: "Listening" },
      { key: "listenAuth", label: "Sign-in", type: "select", options: opt(["open", "pin", "password", "devices"], ["Open (no sign-in)", "PIN", "Password", "Registered devices only"]), dependsOn: "enableWeb", help: "Open listening is allowed from private networks only unless you allow it from the internet below." },
      { key: "listenPin", label: "Listen PIN", type: "password", secret: true, inputmode: "numeric", showFor: { listenAuth: ["pin"] }, help: "Digits, 4 or more. Leave blank to keep the current PIN. Changing it signs every listener out." },
      { key: "listenPassword", label: "Listen password", type: "password", secret: true, strength: true, showFor: { listenAuth: ["password"] }, help: "Leave blank to keep the current password. Changing it signs every listener out." },
      { key: "listenTotpUse", label: "Use MFA", type: "totp", level: "listen", showFor: { listenAuth: ["password"] }, help: "Also ask for a 6-digit code from an authenticator app on your phone." },
      { key: "listenOpenAnywhere", label: "Allow open listening from the internet", type: "bool", showFor: { listenAuth: ["open"] }, warn: "Anyone on the internet who finds this station's address will be able to listen to everything it receives and transmits, with no sign-in. Allow it?", help: "Off: open listening only from private networks (your LAN, VPN)." },
      { key: "listenIdleMinutes", label: "Listener idle timeout (min)", type: "number", min: 0, max: 10080, dependsOn: "enableWeb", help: "A listener who has not touched the page for this long is signed out. 0 = off. Devices can have their own (Devices below)." },
      { key: "webIncludeTx", label: "Include my transmissions", type: "bool", dependsOn: "enableWeb", help: "Listeners also hear what you transmit, so they follow both sides of a QSO." },
      { key: "webBufferMs", label: "Smoothing buffer (ms)", type: "number", min: 60, max: 300, dependsOn: "enableWeb", help: "How much audio remote devices hold back to play smoothly, and how much of a remote microphone RedDV holds back before transmitting it. 150 is recommended; raise it if audio stutters." },
      { heading: "Control" },
      { key: "controlEnabled", label: "Allow remote control", type: "bool", dependsOn: "enableWeb", help: "A remote device can then change modes, talkgroups and reflectors, reply and transmit through this station, at /control/ on the same port. One device at a time; this window shows who and can take control back at any moment." },
      { key: "instanceId", label: "Instance ID", type: "text", inputmode: "numeric", dependsOn: "enableWeb", help: "Remote control's username: 8 digits that name this station (it is not a secret). Devices on your network get it filled in; others type it. Changing it signs the controller out and forgets remembered sign-ins; registered devices keep their keys." },
      { key: "controlAuth", label: "Control sign-in", type: "select", options: opt(["device+pin", "device+password", "device", "pin", "password"], ["Registered device + PIN (recommended)", "Registered device + password", "Registered device only", "PIN", "Password"]), dependsOn: "controlEnabled", help: "Registered devices are invited with a link (Devices below, Invite with level Control) or approved here when they ask. PIN alone works from private networks only unless you allow it from the internet." },
      { key: "controlPin", label: "Control PIN", type: "password", secret: true, inputmode: "numeric", showFor: { controlAuth: ["pin", "device+pin"] }, help: "Digits, 6 or more. Leave blank to keep the current PIN. Changing it signs the controller out and forgets remembered sign-ins." },
      { key: "controlPassword", label: "Control password", type: "password", secret: true, strength: true, showFor: { controlAuth: ["password", "device+password"] }, help: "Leave blank to keep the current password. Changing it signs the controller out and forgets remembered sign-ins." },
      { key: "controlTotpUse", label: "Use MFA", type: "totp", level: "control", showFor: { controlAuth: ["password", "device+password"] }, help: "Also ask for a 6-digit code from an authenticator app on your phone." },
      { key: "controlPinAnywhere", label: "Allow control by PIN alone from the internet", type: "bool", showFor: { controlAuth: ["pin"] }, warn: "Anyone on the internet who finds this station's address and guesses the PIN will be able to transmit from your station under your callsign. Allow it?", help: "Off: control by PIN alone only from private networks (your LAN, VPN)." },
      { key: "controlAppUnlock", label: "App devices must unlock to control", type: "bool", dependsOn: "controlEnabled", help: "The RedDV Android app proves its key is in the phone's secure hardware and only works after the phone's fingerprint, face or screen lock, so a lost phone cannot transmit. Off: any phone the app runs on can enrol (an emulator for development, an older phone), and controls without an unlock." },
      { key: "controlIdleMinutes", label: "Controller idle timeout (min)", type: "number", min: 0, max: 10080, dependsOn: "controlEnabled", help: "The controller is signed out after this long without a command or a touch (watching is not enough). 0 = off. Devices can have their own." },
      { panel: "remote" },
    ],
  },
  {
    id: "nxdn", title: "NXDN", fields: [
      { key: "nxdnId", label: "NXDN ID", type: "number", min: 1, max: 65535 },
      { key: "nxdnAnnounce", label: "Announce links", type: "bool", help: "After linking, say \"Linked to\" and the reflector number on your speaker; Unlink says \"not linked\". Played locally only, never transmitted." },
    ],
  },
  {
    id: "p25", title: "P25", fields: [
      { key: "p25Id", label: "P25 ID", type: "number", min: 0, max: 16777215, help: "Your P25 radio ID. 0 uses your DMR ID (AMBE › DMR ID). P25 needs the IMBE vocoder plugin, which is installed separately into the RedDV plugins folder." },
      { key: "p25Announce", label: "Announce links", type: "bool", help: "After linking, say \"Linked to\" and the reflector number on your speaker; Unlink says \"not linked\". Played locally only, never transmitted." },
    ],
  },
  {
    id: "m17", title: "M17", fields: [
      { note: "M17 identifies you by your callsign. It needs the Codec2 vocoder plugin, installed separately into the RedDV plugins folder (Setup › Plugins)." },
      { key: "m17Announce", label: "Announce links", type: "bool", help: "After linking, say \"Linked to\" and the reflector and module on your speaker; Unlink says \"not linked\". Played locally only, never transmitted." },
    ],
  },
  {
    id: "analog", title: "Analogue", fields: [
      { note: "Analogue networks carry ordinary FM audio over the internet, so they need no AMBE vocoder or plugin. Pick AllStarLink or VAFM on the main screen when Analogue is selected." },
      { key: "analogAnnounce", label: "Announce links", type: "bool", help: "After linking, say \"Linked to\" and the node number on your speaker; a VAFM server name longer than 8 letters and digits just says \"Linked\". Unlink says \"not linked\". Played locally only, never transmitted." },
      { heading: "AllStarLink" },
      { key: "aslAccess", label: "Sign-in", type: "select", options: opt(["app", "direct"], ["AllStarLink account (any node that accepts apps)", "IAX Direct (credentials from the node's owner)"]), help: "With your AllStarLink account RedDV signs in like the AllStarLink phone apps and can reach any node whose owner accepts app connections. IAX Direct uses a user name and secret the owner of one node set up for you." },
      { key: "aslPassword", label: "Portal password", type: "password", showFor: { aslAccess: ["app"] }, help: "The password of your allstarlink.org portal account (your callsign is the user name). RedDV sends it only to AllStarLink, to get a one-time code for each connection. Your portal account must be validated." },
      { key: "aslUser", label: "IAX user name", type: "text", showFor: { aslAccess: ["direct"] }, help: "From the node's owner." },
      { key: "aslSecret", label: "IAX secret", type: "password", showFor: { aslAccess: ["direct"] }, help: "From the node's owner." },
      { note: "Type a node number on the main screen and press Link. Update › Update AllStarLink nodes downloads AllStarLink's node list, so RedDV can show who runs each node; nodes not in it are looked up through AllStarLink's DNS." },
      { heading: "VAFM" },
      { key: "vafmServers", label: "VAFM servers", type: "servers", columns: "vafm", defaultPort: 43000, empty: "No VAFM servers yet.", help: "Vexillum's analogue FM (VAFM) servers you connect to. The server's operator gives you the host, port, transport (UDP or TCP) and, if it has one, the passphrase. A passphrase is sent unencrypted, so do not reuse a password from elsewhere." },
    ],
  },
  {
    id: "reddv", title: "RedDV", fields: [
      { key: "backend", label: "Backend", type: "select", options: opt(["simulated", "hardware"], ["Simulated (built-in test station)", "Hardware"]), help: "Simulated runs a built-in test station with no vocoder and no network, for trying RedDV out. Hardware uses your vocoder and the real networks." },
      { key: "radioidLookup", label: "Look up callers on RadioID", type: "bool", help: "Fetch the callsign, name and location of unknown DMR callers from radioid.net and cache them in the data folder." },
      { key: "updateSource", label: "Update source (development)", type: "text", help: "A folder holding cached copies of the Update downloads, so testing does not fetch them again. Empty: a download-cache folder beside reddv.exe if there is one, otherwise online." },
      { key: "simReplyMs", label: "Simulated reply delay (ms)", type: "number", min: 1, max: 5000, help: "How long the simulated device and network take to answer. Larger values make each state easier to watch." },
    ],
  },
];
