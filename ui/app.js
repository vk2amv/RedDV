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

// RedDV UI controller. Renders reddv_core snapshots and sends commands.
// All state lives in the Rust session; this file holds no protocol logic.
"use strict";

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];
const MODES = ["DMR", "DSTAR", "FUSION", "NXDN", "P25", "M17", "ANALOG"];
const LABEL = { DMR: "DMR", DSTAR: "D-STAR", FUSION: "Fusion", NXDN: "NXDN", P25: "P25", M17: "M17", ANALOG: "Analogue" };
const el = (tag, props = {}, ...kids) => {
  const e = Object.assign(document.createElement(tag), props);
  for (const k of kids) e.append(k);
  return e;
};

let snap = null;

async function send(cmd) {
  try {
    render(await invoke("command", { cmd }));
  } catch (e) {
    // A remote controls the station: the local controls are view-only.
    if (String(e) === "remoteControlled") { offerTakeBack(); return; }
    // The session already put the error in the status bar.
    render(await invoke("snapshot"));
  }
}

// ------------------------------------------------------------------ menus
function closeMenus() { $$(".menu.open").forEach((m) => m.classList.remove("open")); }
$$(".menu-title").forEach((t) =>
  t.addEventListener("click", (e) => {
    const m = t.parentElement;
    const open = m.classList.contains("open");
    closeMenus();
    if (!open) m.classList.add("open");
    e.stopPropagation();
  }));
$$(".menu-title").forEach((t) =>
  t.addEventListener("mouseenter", () => {
    if ($(".menu.open") && !t.parentElement.classList.contains("open")) { closeMenus(); t.parentElement.classList.add("open"); }
  }));
document.addEventListener("click", (e) => { if (!e.target.closest(".menu-list select")) closeMenus(); });
$$("[data-action]").forEach((b) => b.addEventListener("click", () => {
  closeMenus();
  ({
    setup: openSetup,
    wizard: openWizard,
    about: openAbout,
    exit: () => invoke("exit_app"),
    monitor: () => invoke("open_web_monitor").catch((e) => toast(String(e), true)),
    data: () => invoke("open_data_manager").catch((e) => toast(String(e), true)),
  })[b.dataset.action]();
}));
const SIM = {
  call: { kind: "incomingDmrCall", src: 3109901, dst: 91, bursts: 50 },
  call2: { kind: "incomingDmrCall", src: 3109902, dst: 505, bursts: 30, slot: 2 },
  nak: { kind: "masterNak" },
  close: { kind: "masterClose" },
  refdstar: { kind: "incomingRefCall", mode: "DSTAR", call: "N0REF", frames: 150 },
  reffusion: { kind: "incomingRefCall", mode: "FUSION", call: "N0YSF", frames: 150 },
  refp25: { kind: "incomingRefCall", mode: "P25", call: "3109905", frames: 150 },
  refanalog: { kind: "incomingRefCall", mode: "ANALOG", call: "2002", frames: 150 },
};
$$("[data-sim]").forEach((b) => b.addEventListener("click", () => send({ type: "simulate", event: SIM[b.dataset.sim] })));

// ------------------------------------------------------------------ update
const UPDATE_FILES = {
  dStar: ["DPlus_Hosts.txt", "DCS_Hosts.txt", "DExtra_Hosts.txt", "XLX_Hosts.txt"],
  callers: ["user.csv", "nxdn.csv", "bm-talkgroups.json"],
  dmr: ["BMhosts.txt", "xlx_DMRMaster.txt", "FreeDMR_Hosts.txt", "SystemX_Hosts.txt", "ADNSYSTEMS_Hosts.txt"],
  fusion: ["YSFHosts.txt", "XLXYSF_Hosts.txt", "fcs_masters.txt"],
  nxdn: ["NXDNHosts.txt"],
  p25: ["P25Hosts.txt"],
  m17: ["M17Hosts.txt"],
  allstar: ["ASL_Nodes.txt", "ASL_NodeInfo.txt"],
};
let updateShownFor = -1;
$$("[data-update]").forEach((b) => b.addEventListener("click", async () => {
  closeMenus();
  const group = b.dataset.update;
  const files = group === "all" ? Object.values(UPDATE_FILES).flat() : UPDATE_FILES[group];
  // RadioID lists change once a day: say so, and skip them until the next edition.
  const waits = new Map(await invoke("update_waits").catch(() => []));
  setText("#update-confirm-title", b.textContent);
  $("#update-confirm-files").replaceChildren(...files.map((f) => el("li", { textContent: waits.has(f) ? `${f} (up to date)` : f, className: waits.has(f) ? "waiting" : "" })));
  const waiting = files.filter((f) => waits.has(f));
  const all = waiting.length === files.length;
  $("#update-confirm-note").hidden = !waiting.length;
  setText("#update-confirm-note", waiting.length
    ? `${waiting.join(" and ")} ${waiting.length > 1 ? "are" : "is"} already up to date. RadioID publishes ${waiting.length > 1 ? "them" : "it"} once a day, so ${waiting.length > 1 ? "they" : "it"} can be downloaded again after ${waits.get(waiting[0])}.${all ? "" : " The other files update now."}`
    : "");
  $("#update-confirm-ok").disabled = all;
  const d = $("#update-confirm");
  d.returnValue = "";
  d.onclose = () => {
    if (d.returnValue !== "ok") return;
    invoke("update_start", { group }).then(() => openUpdateWindow()).catch((e) => toast(String(e), true));
  };
  d.showModal();
}));
function openUpdateWindow() {
  $("#update-close").disabled = true;
  if (!$("#update").open) $("#update").showModal();
}
const UPDATE_STATE = { waiting: "Waiting", downloading: "Downloading…" };
let updateFinishedSeen = null;
function renderUpdate(u) {
  if (!u) return;
  // The first-run download opens the window by itself.
  // The setup wizard goes first; its close shows a download still running.
  if (u.running && !$("#update").open && !$("#wizard").open && updateShownFor !== u.finished) {
    updateShownFor = u.finished;
    openUpdateWindow();
  }
  // A batch can finish between two refreshes (a remote's Update of a few small
  // lists): show its result when the count of finished batches moves on.
  if (updateFinishedSeen !== null && u.finished !== updateFinishedSeen && !u.running && !$("#update").open && !$("#wizard").open) {
    updateShownFor = u.finished;
    openUpdateWindow();
  }
  updateFinishedSeen = u.finished;
  if (!$("#update").open) return;
  setText("#update-title", u.title || "Update");
  setText("#update-source", u.source ? `Source: ${u.source}` : "");
  $("#update-rows").replaceChildren(...u.rows.map((r) => {
    const st = r.status.state;
    const text = UPDATE_STATE[st] ?? (st === "done" ? `Completed · ${r.status.detail}` : st === "skipped" ? r.status.detail : `Failed · ${r.status.detail}`);
    return el("tr", { className: st }, el("td", { textContent: r.file }), el("td", { textContent: text }));
  }));
  setText("#update-summary", u.summary);
  $("#update-close").disabled = u.running;
}

// Once per start: offer to refresh caller lists a month or more old, after
// the first-run download and the setup wizard are out of the way.
let staleChecked = false;
async function maybeOfferStaleLists(s) {
  if (staleChecked || window.__firstRun !== false || s.update?.running || $("dialog[open]")) return;
  staleChecked = true;
  const days = await invoke("caller_lists_stale").catch(() => null);
  if (days == null) return;
  setText("#stale-text", `The callsign list (RadioID DMR and NXDN IDs) is ${days} days old. Stations who registered since then show without a name. Update it now? It is about 18 MB.`);
  const d = $("#stale-dialog");
  d.returnValue = "";
  d.onclose = () => {
    if (d.returnValue === "update") invoke("update_start", { group: "callers" }).then(() => openUpdateWindow()).catch((e) => toast(String(e), true));
  };
  d.showModal();
}

// ------------------------------------------------------------------ toast
function toast(text, error = false) {
  let t = $("#toast");
  if (!t) {
    t = el("div", { id: "toast" });
    document.body.append(t);
  }
  t.textContent = text;
  t.className = error ? "show error" : "show";
  clearTimeout(t._timer);
  t._timer = setTimeout(() => (t.className = ""), 5000);
}

// ------------------------------------------------------------------ sound devices
async function loadSoundDevices() {
  const d = await invoke("audio_devices");
  const fill = (sel, names, cur) => {
    sel.replaceChildren(el("option", { value: "", textContent: "System default" }), ...names.map((n) => el("option", { value: n, textContent: n })));
    if (cur && !names.includes(cur)) sel.append(el("option", { value: cur, textContent: `${cur} (not found)` }));
    sel.value = cur || "";
  };
  fill($("#sound-in"), d.inputs, d.input);
  fill($("#sound-out"), d.outputs, d.output);
}
$("#ambe-menu .menu-title").addEventListener("click", loadSoundDevices);
$("#sound-in").addEventListener("change", (e) => invoke("set_audio_device", { input: e.target.value, output: null }));
$("#sound-out").addEventListener("change", (e) => invoke("set_audio_device", { input: null, output: e.target.value }));

// RX and TX meters, redrawn every 50 ms from the latest snapshot: RX is the
// audio heard, TX the audio transmitted while on air (RMS dBFS with VU-like
// fall-back, worked out in the app: reddv_core::level), otherwise the TX
// power setting as before. The inverted display swaps the bars.
let meters = { rx: 0, tx: null };
function drawMeters() {
  const s = snap;
  if (!s) return;
  const rx = meters.rx || 0;
  const tx = meters.tx == null ? s.txLevel : meters.tx;
  const inv = s.invertRxtxColors;
  $("#rx-bar").style.width = `${inv ? tx : rx}%`;
  $("#tx-bar").style.width = `${inv ? rx : tx}%`;
  $("#mic-bar").style.width = `${meters.mic || 0}%`;
}
setInterval(drawMeters, 50);
const BER_SOURCE = { hotspot: "Bit error rate reported by the sending hotspot (its radio path)", frames: "Bit error rate of the received voice frames, from their error-correcting codes" };
// ------------------------------------------------------------------ Talkgroups panel
// The station builds the panel for whichever DMR network is in use
// (reddv_core::talkgroups). It is fetched when the tab opens,
// on Refresh and once after each change; never on a timer (TGIF forbids
// polling). Statics only: dynamic links are made by keying up.
const KIND_LABEL = { static: "Static", dynamic: "Dynamic", timed: "Timed", autoStatic: "Auto-static" };
let tgPanel = null;
let tgBusy = false;
let tgNames = new Map();
async function tgName(id) {
  if (!tgNames.size) (await invoke("search_talkgroups", { filter: "" })).forEach((t) => tgNames.set(t.id, t.name));
  return tgNames.get(id) || "";
}
function tgMessage(text, kind = "") {
  const m = $("#tg-msg");
  m.textContent = text;
  m.className = `small ${kind}`;
}
// Send a panel request (`tgRefresh`, `tgLink`, …), then draw the panel it returns.
async function tgRequest(request, doing) {
  if (tgBusy) return;
  tgBusy = true;
  $("#tg-refresh").disabled = true;
  tgMessage(doing || "Checking…");
  try {
    const r = await invoke("tg_request", { request });
    drawTalkgroups(r.panel);
    tgMessage(r.message ? `${r.message} · updated ${r.panel.updated}` : `Updated ${r.panel.updated}`, r.message ? "ok" : "");
    return true;
  } catch (e) {
    tgMessage(String(e), "error");
    return false;
  } finally {
    tgBusy = false;
    $("#tg-refresh").disabled = false;
  }
}
function refreshTalkgroups() { return tgRequest({ type: "tgRefresh" }); }
function tgSlot() { return Number($("#tg-slot").value) || (tgPanel?.slots || [2]).slice(-1)[0]; }
// Ask first when the panel says so (Disconnect all, anything that transmits).
async function tgConfirmThen(title, confirm, okLabel, request, doing) {
  if (confirm && !(await askConfirm(title, confirm, okLabel))) return;
  tgRequest(request, doing);
}
function drawTalkgroups(p) {
  tgPanel = p;
  setText("#tg-title", p.title);
  setText("#tg-info", p.info);
  $("#tg-note").hidden = !p.note;
  setText("#tg-note", p.note);
  $("#tg-error").hidden = !p.error;
  setText("#tg-error", p.error);
  $("#tg-add").hidden = !p.canAdd;
  const multi = p.slots.length > 1;
  $("#tg-slot-field").hidden = !multi;
  $("#tg-simplex").hidden = multi || !p.simplex;
  const keep = $("#tg-slot").value;
  $("#tg-slot").replaceChildren(...p.slots.map((n) => el("option", { value: String(n), textContent: `TS${n}` })));
  if (p.slots.includes(Number(keep))) $("#tg-slot").value = keep;
  const counts = p.slots.map((n) => `${p.rows.filter((r) => r.slot === n && r.kind === "static").length} of ${p.limit} on TS${n}`);
  $("#tg-limit").hidden = !p.limit;
  setText("#tg-limit", p.limit ? `Static talkgroups: ${counts.join(", ")}.` : "");
  // No table where the network lists nothing, or when the list could not be read.
  $("#tg-table-wrap").hidden = p.source === "keyup" || p.source === "none" || (!!p.error && !p.rows.length);
  const rows = p.rows.map((r) => {
    const btn = el("button", { className: "btn", textContent: "Remove", title: r.removeTitle || "", hidden: !r.remove });
    btn.addEventListener("click", () => {
      if (r.remove.type === "tgDropAll") tgConfirmThen("Disconnect dynamic talkgroups", r.removeTitle, "Disconnect", r.remove, `Dropping dynamic talkgroups on TS${r.slot}…`);
      else tgRequest(r.remove, `Removing TG ${r.talkgroup}…`);
    });
    const name = el("td", { textContent: r.name });
    return el("tr", {}, el("td", { textContent: r.talkgroup }), name,
      el("td", {}, el("span", { className: `kind ${r.kind}`, textContent: KIND_LABEL[r.kind] || r.kind })),
      el("td", { textContent: `TS${r.slot}` }), el("td", {}, btn));
  });
  $("#tg-subs tbody").replaceChildren(...rows);
  $("#tg-empty").hidden = rows.length > 0;
  $("#tg-keyed").hidden = !p.lastKeyed;
  setText("#tg-keyed", p.lastKeyed);
  $("#tg-actions").replaceChildren(...p.actions.map((a) => {
    const b = el("button", { className: `btn${a.transmits ? " warn" : ""}`, textContent: a.label, title: a.title, disabled: !a.enabled });
    const type = a.id === "dropAll" ? "tgDropAll" : "tgStopCall";
    b.addEventListener("click", () => tgConfirmThen(a.label, a.confirm, a.transmits ? "Transmit" : "OK", { type, slot: tgSlot() }, `${a.label}…`));
    return b;
  }));
  updateTgInputNote();
}
// The typed talkgroup: its name, or why it cannot be added (protected, limit).
async function updateTgInputNote() {
  const tg = Number($("#tg-input").value);
  const p = tgPanel;
  let note = "";
  if (tg && p) {
    if (p.protected.includes(tg)) note = `${p.networkLabel} does not allow TG ${tg} as a static.`;
    else if (p.network !== "TGIF") note = await tgName(tg);
  }
  setText("#tg-input-name", note);
  const full = p?.limit && p.rows.filter((r) => r.slot === tgSlot() && r.kind === "static").length >= p.limit;
  $("#tg-link").disabled = !tg || !p?.canAdd || p.protected.includes(tg) || !!full;
  $("#tg-link").title = full ? `The limit of ${p.limit} static talkgroups on TS${tgSlot()} is reached.` : "";
}
$("#tg-refresh").addEventListener("click", refreshTalkgroups);
$("#tg-input").addEventListener("input", (e) => {
  e.target.value = e.target.value.replace(/\D/g, "");
  updateTgInputNote();
});
$("#tg-slot").addEventListener("change", updateTgInputNote);
$("#tg-link").addEventListener("click", () => {
  const tg = Number($("#tg-input").value);
  if (!tg) return tgMessage("Enter a talkgroup number.", "error");
  tgRequest({ type: "tgLink", talkgroup: tg, slot: tgSlot() }, `Adding TG ${tg} on TS${tgSlot()}…`)
    .then((ok) => { if (ok) { $("#tg-input").value = ""; updateTgInputNote(); } });
});
$("#tg-input").addEventListener("keydown", (e) => { if (e.key === "Enter" && !$("#tg-link").disabled) $("#tg-link").click(); });
// A new network: the panel is out of date, so fetch it if the tab is open.
let tgNetwork = null;
function tgNetworkChanged(s) {
  const key = s.dmrPicker.network;
  if (tgNetwork !== null && key !== tgNetwork && !$("#tab-tg").hidden) refreshTalkgroups();
  tgNetwork = key;
}

// ------------------------------------------------------------------ tabs
function selectTab(name) {
  $$(".tabs [role=tab]").forEach((t) => t.setAttribute("aria-selected", String(t.dataset.tab === name)));
  $$(".tab").forEach((p) => (p.hidden = p.id !== `tab-${name}`));
  if (name === "aprs") $("#aprs-badge").hidden = true;
  if (name === "bm") runTgSearch();
  if (name === "tg") refreshTalkgroups();
}
$$(".tabs [role=tab]").forEach((t) => t.addEventListener("click", () => selectTab(t.dataset.tab)));

// ------------------------------------------------------------------ DMR tile pickers
// The network (and, where the server is the connection, the server) is
// picked in the DMR tile, so it is clear what DMR signs in to before it is
// turned on. While DMR is on, a change asks first.
function dmrTilePickers() {
  const net = el("select", { id: "dmr-network", "aria-label": "DMR network", title: "The DMR network DMR signs in to. Passwords are in Setup › DMR." });
  const server = el("select", { id: "dmr-server", "aria-label": "DMR server", title: "The server DMR signs in to" });
  const serverField = el("label", { className: "tile-field", id: "dmr-server-field", hidden: true }, el("span", { textContent: "Server" }), server);
  const box = el("div", { className: "tile-pickers" }, el("label", { className: "tile-field" }, el("span", { textContent: "Network" }), net), serverField);
  // Keep a click in the pickers from toggling or double-clicking the tile.
  box.addEventListener("dblclick", (e) => e.stopPropagation());
  // The choice is taken before asking: redraws reset the picker meanwhile.
  net.addEventListener("change", async () => {
    const p = snap?.dmrPicker;
    const want = net.value;
    if (!p) return;
    const label = (key) => p.labels[p.networks.indexOf(key)] || key;
    if (p.on && !(await askConfirm("Change DMR network?",
      `DMR is on. RedDV will disconnect from ${label(p.network)} and sign in to ${label(want)}.`, "Change network"))) {
      net.value = p.network;
      return;
    }
    const [network, other] = want.startsWith("OTHER:") ? ["OTHER", want.slice(6)] : [want, undefined];
    send({ type: "selectDmrNetwork", network, other });
  });
  server.addEventListener("change", async () => {
    const p = snap?.dmrPicker;
    const want = server.value;
    if (!p) return;
    if (p.on && p.server && !(await askConfirm("Change DMR server?",
      `DMR is on. RedDV will disconnect from ${p.server} and sign in to ${want}.`, "Change server"))) {
      server.value = p.server;
      return;
    }
    send({ type: "selectDmrServer", name: want });
  });
  return box;
}
function renderDmrPickers(p) {
  const net = $("#dmr-network");
  const key = JSON.stringify([p.networks, p.labels, p.groups]);
  if (net.dataset.key !== key) {
    net.dataset.key = key;
    // Networks with a group heading (Other networks) go in an <optgroup>.
    const opts = [];
    let group = null;
    p.networks.forEach((f, i) => {
      const o = el("option", { value: f, textContent: p.labels[i] || f });
      const g = p.groups[i] || "";
      if (!g) { group = null; opts.push(o); return; }
      if (!group || group.label !== g) { group = el("optgroup", { label: g }); opts.push(group); }
      group.append(o);
    });
    net.replaceChildren(...opts);
  }
  if (!focused(net)) net.value = p.network;
  net.disabled = p.networks.length < 2 && net.value === p.network;
  $("#dmr-server-field").hidden = !p.showServer;
  if (p.showServer) {
    const sel = $("#dmr-server");
    const skey = JSON.stringify(p.servers) + p.server;
    if (sel.dataset.key !== skey) {
      sel.dataset.key = skey;
      sel.replaceChildren(...(p.server ? [] : [el("option", { value: "", textContent: "Choose a server…", disabled: true })]),
        ...p.servers.map((n) => el("option", { value: n, textContent: n })));
    }
    if (!focused(sel)) sel.value = p.server;
  }
}

// ------------------------------------------------------------------ static builders
const tiles = {};
for (const m of MODES) {
  const input = el("input", { type: "checkbox" });
  const sw = el("label", { className: "switch", title: "" }, input, el("span", { className: "track" }));
  const status = el("span");
  const call = el("span");
  const tile = el("article", { className: "tile", title: "Double-click to send this mode to the device" },
    el("div", { className: "tile-head" }, el("b", { textContent: LABEL[m] }), sw),
    m === "DMR" ? dmrTilePickers() : "",
    el("div", { className: "tile-status" }, el("i", { className: "dot" }), status),
    el("div", { className: "tile-call" }, "Last call", call));
  input.addEventListener("change", () => send({ type: "setProtocol", mode: m, on: input.checked }));
  tile.addEventListener("dblclick", (e) => { if (!e.target.closest(".switch")) send({ type: "sendModeToModem", mode: m }); });
  $("#tiles").append(tile);
  tiles[m] = { tile, input, status, call };
}

for (const b of document.querySelectorAll("#nr-levels button")) b.addEventListener("click", () => send({ type: "setNoiseLevel", level: b.dataset.level }));
// Test: click records 5 s; press and hold records while held (up to 20 s).
const noiseTest = (action) => invoke("noise_test", { action }).catch((e) => toast(String(e), true));
let nrHeld = false;
$("#nr-test").addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  nrHeld = true;
  $("#nr-test").setPointerCapture(e.pointerId);
  noiseTest("press");
});
const nrRelease = () => { if (nrHeld) { nrHeld = false; noiseTest("release"); } };
$("#nr-test").addEventListener("pointerup", nrRelease);
$("#nr-test").addEventListener("pointercancel", nrRelease);
// Keyboard (Enter/Space) acts as a click.
$("#nr-test").addEventListener("click", (e) => { if (e.detail === 0) { noiseTest("press"); noiseTest("release"); } });
function renderNoiseTest(t) {
  if (!t) return;
  $("#nr-test").textContent = t.state === "idle" ? "Test" : "Stop";
  $("#nr-test").classList.toggle("busy", t.state !== "idle");
  if (t.message && $("#nr-msg").textContent !== t.message) $("#nr-msg").textContent = t.message;
}

const shortcuts = {};
for (const m of MODES) {
  const b = el("button", {}, el("i"), LABEL[m]);
  b.addEventListener("click", () => send({ type: "selectMode", mode: m }));
  $("#shortcuts").append(b);
  shortcuts[m] = b;
}

const gainInputs = {};
for (const m of MODES) {
  const mk = (kind) => {
    const r = el("input", { type: "range", min: -30, max: 30, step: 1 });
    const o = el("output");
    r.addEventListener("input", () => (o.value = r.value));
    r.addEventListener("change", () => send({ type: "setGain", mode: m, mic: +gainInputs[m].mic.value, spk: +gainInputs[m].spk.value }));
    return { r, o, cell: el("td", {}, el("div", { className: "g" }, r, o)), kind };
  };
  const mic = mk("mic");
  const spk = mk("spk");
  const mute = el("input", { type: "checkbox", title: `Mute ${LABEL[m]}: its calls still show, without audio, and it cannot transmit (you would not hear whether the channel is in use)` });
  mute.addEventListener("change", () => send({ type: "setModeMute", mode: m, on: mute.checked }));
  gainInputs[m] = { mic: mic.r, spk: spk.r, micOut: mic.o, spkOut: spk.o, mute };
  // The AMBE chip applies its own gains; for plugin-vocoded audio (P25, M17,
  // Fusion VW, AMBE plugins) RedDV applies them in software.
  $("#gains tbody").append(el("tr", {}, el("td", { textContent: LABEL[m] }), mic.cell, spk.cell, el("td", { className: "mute-cell" }, mute)));
}


// ------------------------------------------------------------------ controls
$("#serial").addEventListener("change", (e) => send({ type: "setSerial", on: e.target.checked }));
$("#mode").addEventListener("change", (e) => e.target.value && send({ type: "selectMode", mode: e.target.value }));
// Where PTT transmits: the reply path during a reply session, else the DMR
// dial (with its name and slot) or the mode's reflector and module.
function pttDestination(s) {
  if (s.reply.replySession && s.reply.holdLabel) return s.reply.holdLabel;
  if (s.selectedMode === "DMR") {
    return `TG ${s.callType === "private" ? "P" : ""}${s.dialText || "–"}${s.dialName ? ` ${s.dialName}` : ""}${s.reply.replySession ? "" : ` · TS${s.txSlot}`}`;
  }
  if (!s.selectedMode) return "";
  const L = s.link;
  return LABEL[s.selectedMode] + (L.reflector ? ` ${L.reflector}${L.module ? ` ${L.module}` : ""}` : "");
}

// Reflector picker. Opening it shows the whole list (the current reflector
// highlighted and scrolled into view); typing filters it, names that start
// with the typed text first. A name that is not in the list can still be typed.
const combo = {
  input: $("#reflector"), menu: $("#reflector-menu"), list: $("#reflector-options"),
  items: [], current: "", shown: [], active: -1,
};
function comboOpen(filter) {
  const q = filter.trim().toLowerCase();
  const all = combo.items;
  combo.shown = q
    ? [...all.filter((n) => n.toLowerCase().startsWith(q)), ...all.filter((n) => !n.toLowerCase().startsWith(q) && n.toLowerCase().includes(q))]
    : all;
  combo.list.replaceChildren(...combo.shown.map((n, i) => {
    const li = el("li", { role: "option", textContent: n, className: n === combo.current ? "current" : "" });
    li.dataset.i = i;
    return li;
  }));
  setText("#reflector-count", combo.freeText
    ? (all.length ? "Recent nodes · or type a node number" : "Type a node number")
    : q
    ? `${combo.shown.length} of ${all.length} match "${filter.trim()}"`
    : `${all.length} reflector${all.length === 1 ? "" : "s"} · type to filter`);
  combo.menu.hidden = false;
  combo.input.setAttribute("aria-expanded", "true");
  comboActivate(q ? (combo.shown.length ? 0 : -1) : combo.shown.indexOf(combo.current), true);
}
function comboClose() {
  combo.menu.hidden = true;
  combo.input.setAttribute("aria-expanded", "false");
  combo.active = -1;
}
function comboActivate(i, center = false) {
  $$("li.active", combo.list).forEach((n) => n.classList.remove("active"));
  combo.active = i;
  const li = combo.list.children[i];
  if (!li) return;
  li.classList.add("active");
  combo.input.setAttribute("aria-activedescendant", "");
  if (center) combo.list.scrollTop = li.offsetTop - combo.list.clientHeight / 2 + li.offsetHeight / 2;
  else li.scrollIntoView({ block: "nearest" });
}
function comboChoose(name) {
  const v = (snap?.selectedMode === "DSTAR" ? name.toUpperCase() : name).trim();
  comboClose();
  combo.input.value = v || combo.current;
  if (v && v !== combo.current) send({ type: "selectReflector", name: v });
}
combo.input.addEventListener("focus", () => { combo.input.select(); comboOpen(""); });
combo.input.addEventListener("click", () => combo.menu.hidden && comboOpen(""));
combo.input.addEventListener("input", () => comboOpen(combo.input.value));
combo.input.addEventListener("keydown", (e) => {
  const open = !combo.menu.hidden;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    if (!open) return comboOpen("");
    const n = combo.shown.length;
    if (n) comboActivate(Math.max(0, Math.min(n - 1, combo.active + (e.key === "ArrowDown" ? 1 : -1))));
  } else if (e.key === "PageDown" || e.key === "PageUp") {
    e.preventDefault();
    if (open && combo.shown.length) comboActivate(Math.max(0, Math.min(combo.shown.length - 1, combo.active + (e.key === "PageDown" ? 10 : -10))));
  } else if (e.key === "Enter") {
    e.preventDefault();
    comboChoose(open && combo.active >= 0 ? combo.shown[combo.active] : combo.input.value);
    combo.input.blur();
  } else if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    comboClose();
    combo.input.value = combo.current;
    combo.input.blur();
  }
});
combo.input.addEventListener("blur", () => {
  if (combo.menu.hidden) return;
  // Typed but not chosen: take the typed name, as the plain field did.
  const v = combo.input.value.trim();
  if (v && v !== combo.current) comboChoose(v);
  else { comboClose(); combo.input.value = combo.current; }
});
// mousedown, so the choice lands before the field loses focus.
combo.list.addEventListener("mousedown", (e) => {
  const li = e.target.closest("li");
  if (!li) return;
  e.preventDefault();
  comboChoose(combo.shown[+li.dataset.i]);
  combo.input.blur();
});
$("#reflector-toggle").addEventListener("mousedown", (e) => {
  e.preventDefault();
  if (combo.menu.hidden) { combo.input.focus(); comboOpen(""); } else { comboClose(); combo.input.blur(); }
});
$("#module").addEventListener("change", (e) => send({ type: "selectModule", module: e.target.value }));
$("#link").addEventListener("click", () => send({ type: "link" }));
$("#unlink").addEventListener("click", () => send({ type: "unlink" }));
// M17 destination: All / Parrot in one click, or a callsign typed in the box.
$$("#m17-to-quick button").forEach((b) => b.addEventListener("click", () => send({ type: "setM17Destination", to: b.dataset.to })));
$("#m17-to").addEventListener("change", (e) => send({ type: "setM17Destination", to: e.target.value }));
$("#m17-to").addEventListener("keydown", (e) => { if (e.key === "Enter") e.target.blur(); });
function selectFamily(family) {
  if (!snap) return;
  if (["NXDN", "P25", "M17", "ANALOG"].includes(snap.selectedMode)) send({ type: "selectModeFamily", family });
  else if (snap.selectedMode === "DSTAR") send({ type: "selectDStarFamily", family });
  else if (snap.selectedMode === "FUSION") send({ type: "selectFusionFamily", family });
}

const dial = $("#dial");
const commitDial = () => { if (snap && dial.value.trim() !== snap.dialText) send({ type: "setDial", text: dial.value }); };
dial.addEventListener("change", commitDial);
dial.addEventListener("keydown", (e) => { if (e.key === "Enter") { commitDial(); dial.blur(); } });
dial.addEventListener("input", () => (dial.value = dial.value.replace(/\D/g, "")));
// Last heard: the last played DMR call's talkgroup (or caller, private) into the dial.
const dialLastHeard = () => snap && snap.dialEnabled && snap.reply.dialLast && send({ type: "dialLastHeard" });
$("#dial-last").addEventListener("click", dialLastHeard);
const setCallType = (callType) => send({ type: "setCallType", callType });
$$("[data-calltype]").forEach((b) => b.addEventListener("click", () => setCallType(b.dataset.calltype)));
$("#mute").addEventListener("change", (e) => send({ type: "setSpeakerMute", on: e.target.checked }));
const sendVox = () => send({ type: "setVox", enabled: $("#vox").checked, threshold: +$("#vox-threshold").value, hangMs: +$("#vox-hang").value });
$("#vox").addEventListener("change", sendVox);
for (const id of ["vox-threshold", "vox-hang"]) {
  $(`#${id}`).addEventListener("input", (e) => ($(`#${id}-v`).value = e.target.value));
  $(`#${id}`).addEventListener("change", sendVox);
}
$$("[data-txslot]").forEach((b) => b.addEventListener("click", () => send({ type: "setTxSlot", slot: Number(b.dataset.txslot) })));
$("#rx-slots").addEventListener("change", (e) => send({ type: "setRxSlots", slots: e.target.value }));
// Unlink a slot's dynamic talkgroups: through the BM API when a key is set
// (no transmission), otherwise with a short group call to TG 4000.
async function unlinkSlot(slot) {
  if (!snap) return;
  const where = snap.dualSlot ? `TS${slot}` : "the hotspot";
  if (snap.bmApiKey) {
    try {
      await invoke("bm_drop_dynamic", { slot: snap.dualSlot ? slot : 0 });
      toast(`Dynamic talkgroups dropped on ${where} (BM API, no transmission)`);
    } catch (e) {
      toast(String(e), true);
    }
  } else {
    send({ type: "unlinkSlot", slot });
  }
}
$$("[data-unlink]").forEach((b) => b.addEventListener("click", () => unlinkSlot(Number(b.dataset.unlink))));
const togglePtt = () => snap && (snap.ptt || snap.pttEnabled) && send({ type: "setPtt", on: !snap.ptt });
$("#ptt").addEventListener("click", togglePtt);
// Reply: transmit on the last call's path (toggled like PTT); it holds that QSO.
const toggleReply = () => snap && (snap.ptt || snap.reply.enabled) && send({ type: "reply", on: !snap.ptt });
$("#reply").addEventListener("click", toggleReply);
$("#hold-reset").addEventListener("click", () => send({ type: "resetQso" }));
const sameRoute = (a, b) => !!a && !!b && a.mode === b.mode && (a.mode !== "DMR" || (a.tg === b.tg && a.private === b.private));

// ------------------------------------------------------------------ BM lookup
async function runTgSearch() {
  const rows = await invoke("search_talkgroups", { filter: $("#tg-filter").value });
  const body = $("#tg-table tbody");
  body.replaceChildren(...rows.map((t) => {
    const tr = el("tr", {}, el("td", { textContent: t.id }), el("td", { textContent: t.name }));
    tr.addEventListener("click", () => dialTarget(t.id, "group"));
    return tr;
  }));
}
async function runCallSearch() {
  const rows = await invoke("search_stations", { prefix: $("#call-search").value });
  const body = $("#call-table tbody");
  body.replaceChildren(...rows.map((s) => {
    const qrz = el("button", { className: "link", textContent: "QRZ", title: "Open the QRZ page for this station" });
    qrz.addEventListener("click", (e) => { e.stopPropagation(); openQrz(s.call); });
    const tr = el("tr", {}, el("td", { textContent: s.call }), el("td", { textContent: s.name }), el("td", { textContent: s.id }), el("td", {}, qrz));
    tr.addEventListener("click", () => dialTarget(s.id, "private"));
    return tr;
  }));
}
function openQrz(call) {
  T.opener?.openUrl(`https://www.qrz.com/db/${encodeURIComponent(call)}`).catch(() => {});
}
async function dialTarget(id, callType) {
  await send({ type: "setDial", text: String(id) });
  await send({ type: "setCallType", callType });
  if (snap?.modes.includes("DMR")) await send({ type: "selectMode", mode: "DMR" });
  selectTab("tg");
}
$("#tg-filter").addEventListener("input", runTgSearch);
$("#call-search").addEventListener("input", runCallSearch);

// ------------------------------------------------------------------ rendering
const setText = (sel, v) => { const e = $(sel); const t = v ?? ""; if (e.textContent !== String(t)) e.textContent = t; };
const focused = (e) => document.activeElement === e;

function fillSelect(select, values, current, label = (v) => v) {
  const key = values.join("\u0001");
  if (select.dataset.key !== key) {
    select.replaceChildren(...values.map((v) => el("option", { value: v, textContent: label(v) })));
    select.dataset.key = key;
  }
  if (!focused(select)) select.value = current ?? "";
}

function render(s) {
  if (!s) return;
  const prev = snap;
  snap = s;
  $(".brand").title = `RedDV v${s.version}`;
  $("#sim-pill").hidden = !s.simulated;
  $("#sim-menu").hidden = !s.simulated;
  setText("#callsign", s.callsign);
  setText("#listeners", s.webOn && s.webClients ? `${s.webClients} listening` : "");
  maybeAskApproval(s.webRequests || []);
  renderRemoteBanner(s);

  // device and menus
  $("#serial").checked = s.serialOn;
  setText("#device-label", s.hardwareProblem
    ? `${s.deviceLabel} not found · plugins only`
    : s.serialOn ? `${s.deviceLabel} · ${s.deviceEndpoint}` : s.deviceLabel);
  $("#device-label").title = s.hardwareProblem || "";
  $("#device-label").classList.toggle("warn-text", !!s.hardwareProblem);
  const pending = s.pendingReconnect || [];
  $("#reconnect-pending").hidden = !(s.serialOn && pending.length);
  $("#reconnect-pending").title = pending.length ? `Saved but waiting: ${pending.join(", ")}` : "";
  $$("[data-needs-menus]").forEach((b) => (b.disabled = !s.menusEnabled));
  // Updating lists only changes what can be picked, never a running link: allowed while connected.
  $$("[data-update]").forEach((b) => (b.disabled = !!s.update?.running));
  renderUpdate(s.update);
  maybeOfferWizard(s);
  maybeOfferStaleLists(s);
  $$("#ambe-menu select").forEach((x) => (x.title = s.menusEnabled ? "Audio devices arrive with the audio milestone" : "Unavailable while the device is on"));

  // mode selector: the modes that are on
  const mode = $("#mode");
  if (s.modes.length) fillSelect(mode, s.modes, s.selectedMode, (m) => LABEL[m]);
  else fillSelect(mode, [""], "", () => "");
  mode.disabled = !s.modeSelectEnabled;

  // A note that stops PTT, else a destination worth a second look.
  const txNote = s.txNote || (s.ptt ? "" : s.txWarning);
  $("#tx-note").hidden = !txNote;
  $("#tx-note").classList.toggle("warning", !s.txNote && !!txNote);
  setText("#tx-note", txNote);

  // link panel
  const L = s.link;
  $("#linkbar").hidden = !L.visible;
  if (L.visible) {
    const fam = $("#families");
    const famKey = L.families.join(",") + "|" + (L.familyGroups || []).join(",");
    // DMR's network is picked in the DMR tile; its bar holds only XLX, URF
    // and Vexillum reflectors.
    const dmr = s.selectedMode === "DMR";
    if (fam.dataset.key !== famKey) {
      fam.replaceChildren(...L.families.map((f, i) => {
        const b = el("button", { textContent: L.familyLabels[i] || f, role: "radio" });
        b.dataset.family = f;
        b.addEventListener("click", () => selectFamily(f));
        return b;
      }));
      fam.dataset.key = famKey;
    }
    fam.hidden = dmr || L.families.length < 2;
    $$("button", fam).forEach((b) => b.setAttribute("aria-checked", String(b.dataset.family === L.family)));
    $("#reflector-field").hidden = !L.showReflector;
    $("#link").hidden = !L.showReflector;
    $("#unlink").hidden = !L.showReflector;
    const analog = s.selectedMode === "ANALOG";
    setText("#reflector-label", analog ? (L.family === "ASL" ? "Node" : "Server") : "Reflector");
    combo.freeText = L.freeText;
    combo.input.inputMode = L.freeText ? "numeric" : "text";
    combo.input.placeholder = L.freeText ? "Node number, e.g. 2002" : "";
    $("#reflector-info").hidden = !L.reflectorInfo;
    setText("#reflector-info", L.reflectorInfo || "");
    const listChanged = combo.items.join("\u0001") !== L.reflectors.join("\u0001");
    combo.items = L.reflectors;
    combo.current = L.reflector || "";
    if (!focused(combo.input)) combo.input.value = combo.current;
    // A list update while the picker is open (e.g. Update finished) refreshes it in place.
    else if (listChanged && !combo.menu.hidden) comboOpen(combo.input.value === combo.current ? "" : combo.input.value);
    $("#module-field").hidden = !L.modules.length;
    if (L.modules.length) fillSelect($("#module"), L.modules, L.module);
    $("#link").disabled = !L.canLink;
    $("#unlink").disabled = !L.canLink;
    $("#m17-to-field").hidden = !L.to;
    if (L.to) {
      $$("#m17-to-quick button").forEach((b) => b.setAttribute("aria-checked", String(b.dataset.to === L.to)));
      const box = $("#m17-to");
      if (!focused(box)) box.value = L.to;
    }
  }

  renderDmrPickers(s.dmrPicker);
  tgNetworkChanged(s);
  // tiles
  for (const t of s.tiles) {
    const v = tiles[t.mode];
    v.tile.classList.toggle("plugin-missing", t.pluginMissing);
    v.tile.title = t.pluginMissing
      ? `${LABEL[t.mode]} needs the ${t.mode === "M17" ? "Codec2" : "IMBE"} vocoder plugin, installed separately. Put it in the RedDV plugins folder (shown in Setup › Plugins).`
      : t.mode === "ANALOG" ? "AllStarLink nodes and VAFM servers: plain audio, no vocoder needed"
      : "Double-click to send this mode to the device";
    v.input.checked = t.on;
    v.input.disabled = !t.available && !t.on;
    v.tile.dataset.state = t.state;
    v.tile.classList.toggle("selected", s.selectedMode === t.mode);
    if (v.status.textContent !== t.status) v.status.textContent = t.status;
    v.call.textContent = t.lastCall || "—";
    const sc = shortcuts[t.mode];
    sc.disabled = !(t.on && s.ambeControlsEnabled);
    sc.classList.toggle("on", s.selectedMode === t.mode && t.on);
  }

  // activity (inverted display swaps labels and active bars)
  const inv = s.invertRxtxColors;
  const shown = s.activity === "listening" ? "listening" : inv ? (s.activity === "rx" ? "tx" : "rx") : s.activity;
  const act = $("#activity");
  act.dataset.state = shown;
  act.classList.toggle("colour", s.rxtxColors);
  setText("#state", shown.toUpperCase());
  $("#rx-slot").hidden = !s.rxSlot;
  setText("#rx-slot", s.rxSlot ? `TS${s.rxSlot}` : "");
  setText("#ber", s.ber || "BER");
  $("#ber").title = BER_SOURCE[s.berSource] || "";

  setText("#firmware", s.firmwareDetail ? `${s.firmware} · ${s.firmwareDetail}` : s.firmware);
  setText("#master", s.master);
  setText("#destination", s.station.destination);
  setText("#frequency", s.frequency);
  setText("#st-call", s.station.call || "—");
  $("#st-call").classList.toggle("live", !!s.station.call);
  setText("#st-name", s.station.name);
  setText("#st-city", s.station.city);
  setText("#st-country", s.station.country);
  setText("#st-info", s.station.info);
  setText("#st-mode", s.station.mode);
  setText("#st-codec", s.station.codec);

  renderLastheard(s, prev);

  // PTT and Reply
  const ptt = $("#ptt");
  ptt.disabled = !(s.pttEnabled || s.ptt);
  ptt.setAttribute("aria-pressed", String(s.ptt));
  // Where a key-up goes, worded as the browser console and the Android app say it.
  const dest = pttDestination(s);
  setText("#ptt-main", s.transmitting ? "ON AIR — release" : s.ptt ? "TX — release" : "PTT");
  setText("#ptt-sub", dest);
  ptt.title = dest ? `Push to talk to ${dest} (Space)` : "Push to talk (Space)";
  const reply = $("#reply");
  const replying = s.ptt && s.reply.replySession;
  reply.disabled = !(s.reply.enabled || replying);
  reply.setAttribute("aria-pressed", String(replying));
  reply.textContent = replying ? "Reply — release" : s.reply.target ? `Reply → ${s.reply.target}` : "Reply";
  reply.title = s.reply.target ? `Transmit on ${s.reply.target}, where the last call came in, and mute the other paths until ${s.reply.holdSecs} s after the QSO goes quiet (Shift+Space)` : "Reply on the path the last call came in on (Shift+Space). Nothing heard yet.";
  // The hold line keeps its space so PTT and Reply never move under the pointer.
  $("#hold").classList.toggle("off", !s.reply.holding);
  $("#hold-reset").disabled = !s.reply.holding;
  setText("#hold-text", s.reply.holding ? `Others muted ${s.reply.holdRemainingS} s` : "");
  $("#hold-text").title = s.reply.holding ? `${s.reply.replySession ? "Replying on" : "QSO on"} ${s.reply.holdLabel}: the other paths are muted for ${s.reply.holdRemainingS} s more (${s.reply.holdSecs} s after the last activity). Reset ends it now.` : "";
  $("#audio-note").textContent = s.audioError || (s.speakerDevice ? `Playing on ${s.speakerDevice}` : "");
  setText("#tx-timer", s.txTimer || "--:--:--");
  $("#mute").checked = s.speakerMute;
  for (const b of document.querySelectorAll("#nr-levels button")) {
    const on = b.dataset.level === s.noiseLevel;
    b.classList.toggle("on", on);
    b.setAttribute("aria-checked", String(on));
  }
  renderNoiseTest(s.noiseTest);
  const vocKey = JSON.stringify(s.vocoders);
  if ($("#codecs").dataset.key !== vocKey) {
    $("#codecs").dataset.key = vocKey;
    const SRC = { hardware: "hardware vocoder", software: "software vocoder", pending: "hardware vocoder, waiting for it to accept the codec", none: "no vocoder" };
    $("#codecs").replaceChildren(...s.vocoders.map((v) => {
      const who = v.provider ? `${v.provider} (${SRC[v.source]})` : SRC[v.source];
      return el("span", {
        className: `pill voc-${v.source}`,
        textContent: v.source === "pending" ? `${LABEL[v.mode]} …` : LABEL[v.mode],
        title: `${LABEL[v.mode]}: ${who}${v.note ? `. ${v.note}` : ""}`,
      });
    }));
    $("#codec-legend").hidden = !s.vocoders.length;
  }
  $("#dmr-bar").hidden = s.selectedMode !== "DMR";
  $("#mode-context").classList.toggle("dmr-compact", s.selectedMode === "DMR" && !s.link.showReflector);
  if (!focused(dial)) dial.value = s.dialText;
  dial.disabled = !s.dialEnabled;
  const hist = s.dialHistory.join(",");
  if ($("#dial-history").dataset.key !== hist) {
    $("#dial-history").replaceChildren(...s.dialHistory.map((h) => el("option", { value: h })));
    $("#dial-history").dataset.key = hist;
  }
  $$("[data-calltype]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.calltype === s.callType));
    b.disabled = !s.dialEnabled;
  });
  setText("#dial-name", s.dialName ? `${s.callType === "group" ? "TG" : "ID"} ${s.dialText} · ${s.dialName}` : "");
  const last = $("#dial-last");
  last.disabled = !s.dialEnabled || !s.reply.dialLast;
  last.title = s.reply.dialLast
    ? `Put ${s.reply.dialLast} in the dial: the last call heard${s.dualSlot ? ", on its slot" : ""} (Ctrl+Shift+L)`
    : "Put the last DMR call heard in the dial (Ctrl+Shift+L). No DMR call heard yet.";
  // Time slots
  $$("[data-txslot]").forEach((b) => {
    b.setAttribute("aria-checked", String(Number(b.dataset.txslot) === s.txSlot));
    b.disabled = !s.dualSlot;
  });
  if (!focused($("#rx-slots"))) $("#rx-slots").value = s.rxSlots;
  const bm = s.dmrNetwork === "BM";
  $("#unlink-row").hidden = !bm;
  const dmrUp = s.tiles[0].state === "linked";
  $$("[data-unlink]").forEach((b) => {
    const slot = Number(b.dataset.unlink);
    b.hidden = !s.dualSlot && slot === 2;
    b.textContent = s.dualSlot ? `Unlink TS${slot}` : "Unlink dynamic TGs";
    b.disabled = !dmrUp || s.unlinking || s.transmitting;
    b.title = s.bmApiKey
      ? "Drop the dynamic talkgroups through the BrandMeister API (no transmission)"
      : `Drop the dynamic talkgroups with a short group call to TG 4000 on TS${s.dualSlot ? slot : s.txSlot}`;
  });
  setText("#slot-note", s.dualSlot
    ? ""
    : `Simplex sign-in: one slot (TS${s.txSlot}). Turn on duplex sign-in in Setup › DMR to use TS1 and TS2.`);
  $("#vox").checked = s.voxEnabled;
  for (const [id, v] of [["vox-threshold", s.voxThreshold], ["vox-hang", s.voxHangMs]]) {
    if (!focused($(`#${id}`))) { $(`#${id}`).value = v; $(`#${id}-v`).value = v; }
  }
  for (const g of s.gains) {
    const gi = gainInputs[g.mode];
    if (!focused(gi.mic)) { gi.mic.value = g.mic; gi.micOut.value = g.mic; }
    if (!focused(gi.spk)) { gi.spk.value = g.spk; gi.spkOut.value = g.spk; }
    gi.mute.checked = g.mute;
  }

  // APRS
  $("#aprs").classList.toggle("off", !s.aprsEnabled);
  $("#aprs-off").hidden = s.aprsEnabled;
  $$("#aprs input").forEach((i) => (i.disabled = !s.aprsEnabled));
  setText("#aprs-status", s.aprsStatus);
  renderAprs(s);
  renderPlugins(s);

  // status bar
  setText("#general-status", s.generalStatus);
  $(".statusbar").classList.toggle("fault", s.generalFault);
  $(".statusbar").classList.toggle("live", s.deviceDetected);
}

// ------------------------------------------------------------------ plugins
const PLUGIN_STATE = { ready: "Running", starting: "Starting…", failed: "Failed", disabled: "Off" };
$("#plugins-rescan").addEventListener("click", () => send({ type: "rescanPlugins" }));
$("#plugin-add").addEventListener("click", () => {
  const path = $("#plugin-manifest").value.trim();
  if (path) send({ type: "addPluginManifest", path }).then(() => { if (!snap.generalFault) $("#plugin-manifest").value = ""; });
});
function renderPlugins(s) {
  const v = s.plugins;
  setText("#plugins-dir", v.dir);
  setText("#plugins-system-dir", v.systemDir);
  $("#plugins-system-row").hidden = !v.systemDir;
  $("#imbe-missing").hidden = !v.imbeMissing;
  // Rebuild only when something changed, and never under the operator's cursor.
  const key = JSON.stringify([v.problems, v.codecs, v.plugins.map((p) => [p.id, p.state, p.detail, p.enabled, p.codecs, p.log.length, Math.round(p.latencyMs * 10), p.dropped]), v.manifests]);
  const tab = $("#setup-plugins");
  if (tab.dataset.key === key || tab.contains(document.activeElement) && document.activeElement.tagName === "SELECT") return;
  tab.dataset.key = key;
  $("#plugins-problems").replaceChildren(...v.problems.map((t) => el("p", { className: "notice small", textContent: t })));
  $("#codec-table tbody").replaceChildren(...v.codecs.map((c) => {
    const use = el("select", { ariaLabel: `Provider for ${c.label}` },
      el("option", { value: "auto", textContent: "Auto" }),
      ...c.providers.map((p) => el("option", { value: p.id, textContent: p.label })));
    use.value = c.providers.some((p) => p.id === c.choice) ? c.choice : "auto";
    use.disabled = !c.known;
    use.addEventListener("change", () => send({ type: "setCodecProvider", codec: c.id, provider: use.value }));
    const chips = c.providers.length
      ? c.providers.map((p) => {
          const box = el("input", { type: "checkbox", checked: p.on });
          box.addEventListener("change", () => send({ type: "setProviderEnabled", codec: c.id, provider: p.id, on: box.checked }));
          const cls = `prov${c.active === p.id ? " active" : ""}${p.available ? "" : " down"}`;
          return el("label", { className: cls, title: p.available ? (c.active === p.id ? "In use" : "Available") : "Not running or not offering this codec" }, box, el("span", { textContent: p.label }));
        })
      : [el("span", { className: "muted", textContent: "No provider" })];
    const row = el("tr", {}, el("td", { textContent: c.label }), el("td", { textContent: c.known ? c.modes : "Not used by RedDV" }), el("td", {}, use), el("td", {}, el("div", { className: "provs" }, ...chips)));
    if (!c.active && c.known) row.classList.add("unplayed");
    return row;
  }));
  $("#plugin-list").replaceChildren(...v.plugins.map((p) => {
    const on = el("input", { type: "checkbox", checked: p.enabled });
    on.addEventListener("change", () => send({ type: "setPluginEnabled", id: p.id, on: on.checked }));
    const restart = el("button", { className: "btn", textContent: "Restart", disabled: !p.enabled });
    restart.addEventListener("click", () => send({ type: "restartPlugin", id: p.id }));
    const meta = [p.version && `v${p.version}`, p.vendor, p.license && `Licence: ${p.license}`].filter(Boolean).join(" · ");
    const status = `${PLUGIN_STATE[p.state] || p.state}${p.detail ? ` — ${p.detail}` : ""}${p.state === "ready" ? ` · ${p.latencyMs.toFixed(1)} ms` : ""}${p.dropped ? ` · ${p.dropped} frames dropped` : ""}`;
    const head = el("div", { className: "plugin-head" },
      el("label", { className: "check" }, on, el("b", { textContent: p.name })),
      el("span", { className: `pill plugin-${p.state}`, textContent: status }),
      restart);
    const src = p.source ? el("a", { href: p.source, textContent: "Source", target: "_blank", rel: "noopener" }) : null;
    const log = el("details", {}, el("summary", { textContent: `Log (${p.log.length})` }), el("pre", { className: "plugin-log", textContent: p.log.join("\n") || "(empty)" }));
    const removable = v.manifests.find((m) => p.path.startsWith(m.replace(/reddv-plugin\.json$/, "")));
    const remove = removable ? el("button", { className: "link", textContent: "Remove" }) : null;
    if (remove) remove.addEventListener("click", () => send({ type: "removePluginManifest", path: removable }));
    return el("div", { className: "card plugin" }, head,
      el("p", { className: "muted small", textContent: `${meta}${meta ? " · " : ""}Codecs: ${p.codecs.join(", ") || "—"}` }),
      el("p", { className: "muted small mono", textContent: p.path }),
      ...[src, remove].filter(Boolean), log);
  }));
}

function renderAprs(s) {
  const key = s.aprsLog.map((e) => e.time + e.text + e.acked).join("|");
  const tr = $("#transcript");
  if (tr.dataset.key !== key) {
    tr.dataset.key = key;
    const rows = s.aprsLog.map((e) => el("p", { className: e.outgoing ? "out" : "in" },
      el("span", { className: "muted small", textContent: `${e.time} ` }),
      el("b", { textContent: e.outgoing ? `→ ${e.to}` : e.from }),
      ` ${e.text}`,
      e.outgoing && e.acked != null ? el("span", { className: "muted small", textContent: e.acked ? " ✓" : " ✕" }) : ""));
    tr.replaceChildren(...(rows.length ? rows : [el("p", { className: "muted", textContent: "No messages." })]));
    tr.scrollTop = tr.scrollHeight;
  }
  const rk = s.aprsRecipients.join(",");
  if ($("#aprs-recipients").dataset.key !== rk) {
    $("#aprs-recipients").replaceChildren(...s.aprsRecipients.map((r) => el("option", { value: r })));
    $("#aprs-recipients").dataset.key = rk;
  }
  const onTab = !$("#tab-aprs").hidden;
  if (s.aprsUnread && onTab) send({ type: "aprsMarkRead" });
  $("#aprs-badge").hidden = !(s.aprsUnread && !onTab);
}
$("#aprs-msg").addEventListener("keydown", (e) => {
  if (e.key !== "Enter") return;
  const to = $("#aprs-to").value.trim();
  const text = $("#aprs-msg").value.trim();
  if (!to || !text) return;
  send({ type: "aprsSend", to, text }).then(() => { if (!snap.generalFault) $("#aprs-msg").value = ""; });
});

// Answer a listed call: start a reply session on its path (PTT then goes there).
function replyRowButton(r) {
  if (!r.route || !snap?.modes.includes(r.route.mode)) return "";
  const where = r.route.mode === "DMR" ? `${r.route.private ? "ID" : "TG"} ${r.route.tg}` : LABEL[r.route.mode] || r.route.mode;
  const b = el("button", { className: "btn row-reply", textContent: "↩", title: `Reply on ${where}: PTT and Reply transmit there, and the other paths are muted until the QSO goes quiet` });
  b.setAttribute("aria-label", `Reply on ${where}`);
  b.addEventListener("click", (e) => { e.stopPropagation(); send({ type: "replyTo", route: r.route }); });
  b.addEventListener("dblclick", (e) => e.stopPropagation());
  return b;
}
function renderLastheard(s, prev) {
  const rows = s.lastheard;
  const key = rows.map((r) => r.time + r.call + r.slot + r.played).join("|") + JSON.stringify(s.modes) + JSON.stringify(s.reply.holdRoute);
  const body = $("#lastheard tbody");
  $("#lastheard-empty").hidden = rows.length > 0;
  if (body.dataset.key === key) return;
  body.dataset.key = key;
  if (lhQuery) runLhSearch(lhQuery);
  const grew = prev && rows.length && JSON.stringify(rows.at(-1)) !== JSON.stringify(prev.lastheard.at(-1));
  // The session keeps rows oldest first; show the most recent at the top.
  body.replaceChildren(...rows.slice().reverse().map((r) => {
    const tr = el("tr", { title: r.played ? "Double-click to look up this station" : "Heard but not played (other slot busy or slot not selected). Double-click to look up this station." },
      el("td", { textContent: r.time }), el("td", { textContent: r.call }), el("td", { textContent: r.name }), el("td", { textContent: LABEL[r.mode] || r.mode }),
      el("td", { textContent: r.slot ? `TS${r.slot}${r.played ? "" : " · not played"}` : (r.played ? "" : "not played") }),
      el("td", { className: "reply-col" }, replyRowButton(r)));
    tr.classList.toggle("unplayed", !r.played);
    tr.classList.toggle("holding", sameRoute(r.route, s.reply.holdRoute));
    tr.addEventListener("dblclick", () => {
      $("#call-search").value = r.call;
      selectTab("bm");
      runCallSearch();
    });
    return tr;
  }));
  if (grew) {
    const first = body.firstElementChild;
    first.classList.add("fresh");
    first.scrollIntoView({ block: "nearest" });
  }
}

// ------------------------------------------------------------------ Lastheard search
// Empty: the live list. Otherwise every word must match a call in the call log.
let lhTimer = null;
let lhQuery = "";
$("#lh-search").addEventListener("input", () => {
  clearTimeout(lhTimer);
  lhTimer = setTimeout(() => runLhSearch($("#lh-search").value.trim()), 200);
});
$("#lh-search").addEventListener("keydown", (e) => {
  if (e.key === "Escape") { $("#lh-search").value = ""; runLhSearch(""); }
});
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
function whenText(local) {
  // "2026-11-28 13:45:02" -> "28 Nov 2026 13:45"
  const m = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})/.exec(local || "");
  return m ? `${+m[3]} ${MONTHS[+m[2] - 1]} ${m[1]} ${m[4]}:${m[5]}` : local;
}
function lengthText(ms) {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return s < 60 ? `${Math.max(1, s)} s` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
async function runLhSearch(q) {
  lhQuery = q;
  const searching = q !== "";
  $("#lh-results-wrap").hidden = !searching;
  $("#lh-live-wrap").hidden = searching;
  if (!searching) { setText("#lh-search-note", ""); return; }
  const rows = await invoke("search_calls", { query: q }).catch((e) => { toast(String(e), true); return []; });
  if (q !== lhQuery) return; // a newer search is on its way
  setText("#lh-search-note", rows.length >= 200 ? "Newest 200 shown" : `${rows.length} call${rows.length === 1 ? "" : "s"}`);
  $("#lh-results-empty").hidden = rows.length > 0;
  $("#lh-results tbody").replaceChildren(...rows.map((c) => {
    let route = null;
    try { route = c.route ? JSON.parse(c.route) : null; } catch { route = null; }
    const sent = c.direction === "tx";
    const tr = el("tr", { title: sent ? "Sent by you" : c.played ? "Double-click to look up this station" : "Heard but not played" },
      el("td", { textContent: whenText(c.local) }),
      el("td", {}, c.call, sent ? el("span", { className: "pill sent", textContent: "sent" }) : ""),
      el("td", { textContent: c.name }),
      el("td", { textContent: LABEL[c.mode] || c.mode }),
      el("td", { textContent: c.path || c.destination }),
      el("td", { className: "mono", textContent: lengthText(c.durationMs) }),
      el("td", { className: "reply-col" }, sent ? "" : replyRowButton({ route })));
    tr.classList.toggle("unplayed", !sent && !c.played);
    if (!sent) tr.addEventListener("dblclick", () => { $("#call-search").value = c.call; selectTab("bm"); runCallSearch(); });
    return tr;
  }));
}

// ------------------------------------------------------------------ remote control panel
// Setup › Remote control: status, certificate, authenticator and devices.
function panelDialog(title, body, buttons) {
  const d = $("#panel-dialog");
  setText("#panel-title", title);
  $("#panel-body").replaceChildren(body);
  $("#panel-footer").replaceChildren(...buttons.map(([value, label, primary]) => el("button", { className: `btn${primary ? " primary" : ""}`, value, textContent: label })));
  d.returnValue = "";
  return new Promise((resolve) => { d.onclose = () => resolve(d.returnValue); d.showModal(); });
}
const IDLE_CHOICES = [["", "Default"], ["0", "Never"], ["10", "10 min"], ["30", "30 min"], ["60", "1 h"], ["480", "8 h"], ["1440", "24 h"]];
const idleSelect = (value) => {
  const s = el("select", {}, ...IDLE_CHOICES.map(([v, l]) => el("option", { value: v, textContent: l })));
  s.value = value == null ? "" : String(value);
  return s;
};
const idleValue = (sel) => (sel.value === "" ? null : Number(sel.value));
const idleText = (m) => (m == null ? "default" : m === 0 ? "never" : m >= 60 && m % 60 === 0 ? `${m / 60} h` : `${m} min`);
const when = (ms) => (ms ? new Date(ms).toLocaleString() : "never");

function remotePanel() {
  const box = el("div", { className: "remote-panel" });
  const refresh = async () => {
    const [st, devices] = await Promise.all([invoke("remote_status"), invoke("remote_devices").catch(() => [])]);
    box.replaceChildren(
      el("h4", { textContent: "Status" }),
      el("p", { className: "small" }, st.on ? el("span", {}, "On at ", el("code", { textContent: st.url })) : "Off (turn on Serve remote access and Save).",
        st.error ? el("span", { className: "bad", textContent: ` ${st.error}` }) : ""),
      st.untrustedProxy ? el("p", { className: "notice small warning", textContent: `Requests are arriving through a proxy at ${st.untrustedProxy} that is not in Trusted proxies. They are treated as coming from the internet until you add it.` }) : "",
      st.sessions.length ? el("p", { className: "small muted", textContent: `Connected: ${st.sessions.map((x) => `${x.device || x.address} (${x.level}, ${x.mode === "http" ? "HTTP mode" : "WebSocket"})`).join(", ")}` }) : "",
      controlSection(st, refresh),
      certSection(st, refresh),
      devicesSection(devices, st, refresh),
    );
  };
  refresh().catch((e) => box.replaceChildren(el("p", { className: "bad", textContent: String(e) })));
  return box;
}

function certSection(st, refresh) {
  const c = st.certificate;
  const wrap = el("div", { className: "remote-section" }, el("h4", { textContent: "Certificate" }));
  if (st.tls === "http") { wrap.append(el("p", { className: "small muted", textContent: "Plain HTTP: no certificate here. Your HTTPS proxy holds it." })); return wrap; }
  wrap.append(c
    ? el("p", { className: "small" }, `${c.selfSigned ? "RedDV's own" : c.subject} · covers ${c.names.join(", ")} · valid until ${c.notAfter}`,
        c.daysLeft <= 14 ? el("b", { className: "bad", textContent: ` · ${c.expired ? "EXPIRED" : `expires in ${c.daysLeft} days`}` }) : "",
        el("br"), el("span", { className: "muted mono", textContent: `SHA-256 ${c.fingerprint}` }))
    : el("p", { className: "small muted", textContent: st.tls === "mine" ? "No certificate installed yet." : "Made when remote access starts." }));
  const act = el("div", { className: "row-actions left" });
  const run = (cmd, label) => { const b = el("button", { type: "button", className: "btn small", textContent: label }); b.addEventListener("click", async () => { try { const m = await invoke(cmd); if (m) toast(m); refresh(); } catch (e) { toast(String(e), true); } }); return b; };
  if (st.tls === "own") act.append(run("cert_export", "Export certificate…"), run("cert_new", "New certificate"));
  if (st.tls === "mine") act.append(run("cert_install", "Install certificate…"));
  wrap.append(act);
  if (st.tls === "mine") wrap.append(el("p", { className: "small muted", textContent: "Automatic renewal: have your renewal tool run  reddv --install-cert <fullchain.pem> <privkey.pem>  (exit code 0 installed, 1 invalid, 2 could not write). RedDV picks the new certificate up within 5 seconds." }));
  return wrap;
}

// Remote control: who controls now, a Take back control block, remembered sign-ins.
function controlSection(st, refresh) {
  const wrap = el("div", { className: "remote-section" }, el("h4", { textContent: "Remote control" }));
  wrap.append(el("p", { className: "small" }, "Instance ID ", el("code", { textContent: st.instanceId }), el("span", { className: "muted", textContent: " (the username for remote control; change it in the field above)" })));
  const c = st.controller;
  if (c) {
    const b = el("button", { type: "button", className: "btn small", textContent: "Take back control…" });
    b.addEventListener("click", async () => { await offerTakeBack(); refresh(); });
    wrap.append(el("p", { className: "small", textContent: `Controlled now by ${remoteWho(c)}${c.connected ? "" : " (connection lost, waiting)"}.` }), b);
  } else {
    wrap.append(el("p", { className: "small muted", textContent: "Nobody controls the station remotely now." }));
  }
  if (st.controlBlockedS) wrap.append(el("p", { className: "small notice", textContent: `Remote control is blocked for ${Math.ceil(st.controlBlockedS / 60)} more min.` }));
  if (st.slowed) wrap.append(el("p", { className: "small notice", textContent: "Many wrong sign-ins in the last 15 minutes: control sign-ins are slowed to 5 seconds each for everyone. See the security log in the Data manager." }));
  const forget = el("button", { type: "button", className: "btn small", textContent: "Forget remembered sign-ins", disabled: !st.remembered });
  forget.addEventListener("click", async () => {
    if (!(await askConfirm("Forget remembered sign-ins", "Every browser that ticked Remember me will need the full sign-in again. The current session carries on.", "Forget"))) return;
    try { await invoke("remote_forget_remembered"); toast("Remembered sign-ins forgotten"); refresh(); } catch (e) { toast(String(e), true); }
  });
  wrap.append(el("p", { className: "small muted", textContent: st.remembered ? `${st.remembered} browser${st.remembered === 1 ? "" : "s"} remembered (Remember me: 72 hours from the last use, 30 days at most).` : "No browser is remembered." }),
    el("div", { className: "row-actions left" }, forget));
  return wrap;
}

// The authenticator is saved at once; keep Setup's copy in step so Save does not undo it.
async function syncTotp() {
  const saved = await invoke("get_config");
  if (setupConfig) { setupConfig.listenTotp = saved.listenTotp; setupConfig.controlTotp = saved.controlTotp; }
}

// Setup's "Use MFA" tick under a password: ticked shows Set up… until an
// authenticator is on; unticking one that is on turns it off (saved at once).
function totpField(id, level, cfg) {
  const control = level === "control";
  const box = el("input", { type: "checkbox", id, checked: !!(control ? cfg.controlTotp : cfg.listenTotp) });
  const status = el("span", { className: "small muted" });
  const setup = el("button", { type: "button", className: "btn small", textContent: "Set up…" });
  const isOn = () => !!(control ? setupConfig?.controlTotp : setupConfig?.listenTotp);
  const render = () => {
    setup.hidden = !box.checked || isOn();
    status.textContent = !box.checked ? "" : isOn()
      ? `On: the ${level} password sign-in also asks for the code from an authenticator app.${control ? " Lost the phone? Untick, then set it up again." : ""}`
      : "Not on until you press Set up… and scan the code (Google Authenticator, Microsoft Authenticator, 1Password…).";
  };
  box.addEventListener("change", async () => {
    if (box.checked || !isOn()) { render(); return; }
    const ok = await askConfirm("Turn off the authenticator code", `Signing in to ${control ? "control the station" : "listen"} will need only the password. ${control ? "The controller is signed out and remembered sign-ins are forgotten." : "Listeners are signed out."}`, "Turn off");
    if (!ok) { box.checked = true; render(); return; }
    try { await invoke("totp_disable", { level }); await syncTotp(); toast("Authenticator code off"); } catch (e) { box.checked = true; toast(String(e), true); }
    render();
  });
  setup.addEventListener("click", async () => {
    try {
      const t = await invoke("totp_begin", { level });
      const qr = el("div", { className: "qr" }); qr.innerHTML = t.svg;
      const code = el("input", { inputMode: "numeric", maxLength: 6, placeholder: "123456", autocomplete: "one-time-code" });
      const msg = el("p", { className: "bad small" });
      const body = el("div", { className: "totp-enrol" }, el("p", { textContent: "Scan this with your authenticator app, then type the code it shows." }), qr,
        el("p", { className: "small muted" }, "Or enter this key by hand: ", el("code", { textContent: t.secret })), el("label", { className: "field" }, el("span", { textContent: "Code" }), code), msg);
      for (;;) {
        const v = await panelDialog("Set up the authenticator", body, [["cancel", "Cancel"], ["ok", "Turn on", true]]);
        if (v !== "ok") break;
        try { await invoke("totp_confirm", { level, secret: t.secret, code: code.value }); await syncTotp(); toast("Authenticator code on"); break; } catch (e) { msg.textContent = String(e); }
      }
    } catch (e) { toast(String(e), true); }
    render();
  });
  render();
  return el("div", { className: "totp-field" }, box, setup, status);
}

function devicesSection(devices, st, refresh) {
  const wrap = el("div", { className: "remote-section" }, el("h4", { textContent: "Devices" }),
    el("p", { className: "small muted", textContent: "Devices the station recognises, with their own idle timeout. Invite a device with a link, approve one that asks (from its Menu › Remember this device), or give an address range its own timeout." }));
  const kind = (d) => (d.kind === "ip" ? `addresses ${d.net}` : d.kind === "app" ? "control, RedDV app" : `${d.level === "control" ? "control" : "listen"}, ${d.kind === "invite" ? "invited" : "approved"}`);
  const rows = devices.map((d) => {
    const act = el("td", { className: "row-actions" });
    const btn = (label, fn) => { const b = el("button", { type: "button", className: "btn small", textContent: label }); b.addEventListener("click", async () => { try { await fn(); refresh(); } catch (e) { toast(String(e), true); } }); return b; };
    act.append(
      btn("Edit", async () => {
        const name = el("input", { value: d.name });
        const idle = idleSelect(d.idleMinutes);
        const net = el("input", { value: d.net });
        const body = el("div", { className: "dlg-fields" }, el("label", { className: "field" }, el("span", { textContent: "Name" }), name),
          d.kind === "ip" ? el("label", { className: "field" }, el("span", { textContent: "Addresses" }), net) : "",
          el("label", { className: "field" }, el("span", { textContent: "Idle timeout" }), idle));
        if ((await panelDialog(`Edit ${d.name}`, body, [["cancel", "Cancel"], ["ok", "Save", true]])) === "ok")
          await invoke("remote_device_update", { id: d.id, name: name.value, level: d.level, net: d.kind === "ip" ? net.value : "", idleMinutes: idleValue(idle) });
      }),
      d.kind === "ip" ? "" : btn(d.suspended ? "Enable" : "Suspend", () => invoke("remote_device_suspend", { id: d.id, suspended: !d.suspended })),
      btn("Revoke", async () => { if (await askConfirm(`Revoke ${d.name}`, "Its key stops working at once and it is signed out.", "Revoke")) await invoke("remote_device_revoke", { id: d.id }); }),
    );
    return el("tr", { className: d.suspended ? "unplayed" : "" }, el("td", { textContent: d.kind === "app" ? `${d.name} (app)` : d.name }), el("td", { textContent: kind(d) }), el("td", { textContent: idleText(d.idleMinutes) }),
      el("td", { textContent: d.suspended ? "suspended" : when(d.lastSeenMs) }), act);
  });
  wrap.append(devices.length
    ? el("table", { className: "grid" }, el("thead", {}, el("tr", {}, ...["Name", "Kind", "Idle timeout", "Last seen", ""].map((h) => el("th", { textContent: h })))), el("tbody", {}, ...rows))
    : el("p", { className: "small muted", textContent: "No devices yet." }));
  const invite = el("button", { type: "button", className: "btn small", textContent: "Invite a device…" });
  invite.addEventListener("click", async () => {
    const name = el("input", { placeholder: "e.g. Kitchen PC, Bob's phone" });
    const idle = idleSelect(null);
    const level = el("select", {}, el("option", { value: "listen", textContent: "Listen" }), el("option", { value: "control", textContent: "Control (and listen)" }));
    const body = el("div", { className: "dlg-fields" }, el("label", { className: "field" }, el("span", { textContent: "Name" }), name),
      el("label", { className: "field" }, el("span", { textContent: "Level" }), level),
      el("label", { className: "field" }, el("span", { textContent: "Idle timeout" }), idle));
    if ((await panelDialog("Invite a device", body, [["cancel", "Cancel"], ["ok", "Create link", true]])) !== "ok") return;
    try {
      const r = await invoke("remote_invite", { name: name.value, level: level.value, idleMinutes: idleValue(idle) });
      const link = el("input", { value: r.link, readOnly: true, className: "mono" });
      const copy = el("button", { type: "button", className: "btn small", textContent: "Copy" });
      copy.addEventListener("click", () => { link.select(); navigator.clipboard?.writeText(r.link); toast("Link copied"); });
      await panelDialog(`Invite for ${r.device.name}`, el("div", { className: "dlg-fields" }, el("p", { textContent: "Open this link on the device once. It is shown only now; create a new invite if it is lost." }), link, copy), [["ok", "Done", true]]);
      refresh();
    } catch (e) { toast(String(e), true); }
  });
  const rule = el("button", { type: "button", className: "btn small", textContent: "Add address rule…" });
  rule.addEventListener("click", async () => {
    const name = el("input", { placeholder: "e.g. Work network" });
    const net = el("input", { placeholder: "e.g. 10.20.0.0/16 or 192.168.1.50" });
    const idle = idleSelect(480);
    const body = el("div", { className: "dlg-fields" }, el("label", { className: "field" }, el("span", { textContent: "Name" }), name), el("label", { className: "field" }, el("span", { textContent: "Addresses" }), net), el("label", { className: "field" }, el("span", { textContent: "Idle timeout" }), idle));
    if ((await panelDialog("Add an address rule", body, [["cancel", "Cancel"], ["ok", "Add", true]])) !== "ok") return;
    try { await invoke("remote_ip_rule", { name: name.value, net: net.value, idleMinutes: idleValue(idle) }); refresh(); } catch (e) { toast(String(e), true); }
  });
  const phone = el("button", { type: "button", className: "btn small", textContent: "Add phone…" });
  phone.addEventListener("click", () => addPhone(refresh));
  const revokeApps = el("button", { type: "button", className: "btn small", textContent: "Revoke all app devices", hidden: !devices.some((d) => d.kind === "app") });
  revokeApps.addEventListener("click", async () => {
    if (!(await askConfirm("Revoke all app devices", "Every phone with the RedDV app loses access at once and must be enrolled again.", "Revoke all"))) return;
    try { const n = await invoke("remote_revoke_apps"); toast(`${n} app device${n === 1 ? "" : "s"} revoked`); refresh(); } catch (e) { toast(String(e), true); }
  });
  wrap.append(el("div", { className: "row-actions left" }, invite, rule, phone, revokeApps));
  return wrap;
}

// Add phone: a one-time code for the RedDV app, as a QR code, for 10 minutes.
async function addPhone(refresh) {
  let p;
  try { p = await invoke("remote_add_phone"); } catch (e) { toast(String(e), true); return; }
  const qr = el("div", { className: "qr" }); qr.innerHTML = p.svg;
  const left = el("p", { className: "small muted" });
  const tick = () => {
    const s = Math.max(0, Math.round((p.expiresMs - Date.now()) / 1000));
    left.textContent = s > 0 ? `This code works once and expires in ${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}.` : "This code has expired: close and press Add phone again.";
  };
  tick();
  const timer = setInterval(tick, 1000);
  const body = el("div", { className: "totp-enrol" }, el("p", { textContent: "Scan this with the RedDV app within 10 minutes." }), qr, left,
    el("p", { className: "small muted", textContent: "The phone then appears in Devices as an app device. It stays enrolled until you revoke or suspend it." }));
  await panelDialog("Add phone", body, [["ok", "Done", true]]);
  clearInterval(timer);
  refresh();
}

// A device asking to be remembered: ask at the station.
const askedRequests = new Set();
async function maybeAskApproval(requests) {
  const r = requests.find((x) => !askedRequests.has(x.id));
  if (!r || $("dialog[open]")) return;
  askedRequests.add(r.id);
  const name = el("input", { value: r.name });
  const idle = idleSelect(null);
  const body = el("div", { className: "dlg-fields" }, el("p", { textContent: `A device at ${r.address} asks this station to remember it for ${r.level === "control" ? "remote control" : "listening"}.` }),
    el("label", { className: "field" }, el("span", { textContent: "Name" }), name), el("label", { className: "field" }, el("span", { textContent: "Idle timeout" }), idle));
  const v = await panelDialog("Remember this device?", body, [["deny", "Deny"], ["ok", "Approve", true]]);
  if (v === "ok" || v === "deny") invoke("remote_answer", { id: r.id, approve: v === "ok", name: name.value, idleMinutes: idleValue(idle) }).catch((e) => toast(String(e), true));
}

// ------------------------------------------------------------------ remote control (local side)
const ago = (s) => (s < 60 ? `${s} s` : s < 3600 ? `${Math.floor(s / 60)} min` : `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`);
const remoteWho = (c) => (c.device ? `${c.device} (${c.address})` : c.address);

function renderRemoteBanner(s) {
  const c = s.remoteControl;
  const banner = $("#remote-banner");
  banner.hidden = !c;
  if (c) {
    banner.classList.toggle("lost", !c.connected);
    banner.classList.toggle("tx", !!c.ptt);
    setText("#rb-who", `Remote control: ${remoteWho(c)}`);
    const since = new Date(c.sinceMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    setText("#rb-detail", c.ptt ? `· transmitting · since ${since}`
      : c.connected ? `· since ${since} · idle ${ago(c.idleS)}`
      : `· connection lost, waiting ${c.graceS} s for it to return`);
    $("#rb-monitor").checked = !!s.localMonitor;
  }
  const blocked = s.controlBlockedS;
  $("#remote-blocked").hidden = !blocked || !!c;
  if (blocked) setText("#rb-blocked-text", `Remote control is blocked for ${Math.floor(blocked / 60)}:${String(blocked % 60).padStart(2, "0")} more (taken back at the station).`);
}

const BLOCK_CHOICES = [["0", "Don't block"], ["10", "10 min"], ["30", "30 min"], ["60", "1 h"], ["1440", "24 h"]];
let takingBack = false;
async function offerTakeBack() {
  const c = snap && snap.remoteControl;
  if (!c || takingBack) return;
  takingBack = true;
  try {
    const block = el("select", {}, ...BLOCK_CHOICES.map(([v, l]) => el("option", { value: v, textContent: l })));
    const state = c.ptt ? "transmitting now" : c.connected ? `idle ${ago(c.idleS)}` : "connection lost";
    const body = el("div", { className: "dlg-fields" },
      el("p", { textContent: `Remote session from ${remoteWho(c)}, ${state}. The controls here are view-only while it lasts.` }),
      el("p", { className: "small muted", textContent: "Taking control back stops any transmission first and ends that session. It does not reconnect by itself; its Reconnect button still works unless you block remote control for a while." }),
      el("label", { className: "field" }, el("span", { textContent: "Then block remote control for" }), block));
    if ((await panelDialog("Take back control?", body, [["cancel", "Cancel"], ["ok", "Take back control", true]])) === "ok") {
      await invoke("remote_take_back", { blockMinutes: Number(block.value) });
      toast("Control taken back");
    }
  } finally { takingBack = false; }
}
$("#rb-take-back").addEventListener("click", offerTakeBack);
$("#rb-monitor").addEventListener("change", (e) => invoke("remote_monitor", { on: e.target.checked }));
$("#rb-unblock").addEventListener("click", () => invoke("remote_unblock"));

// ------------------------------------------------------------------ confirm dialog
function askConfirm(title, text, okLabel = "OK") {
  const d = $("#confirm-dialog");
  setText("#confirm-title", title);
  setText("#confirm-text", text);
  setText("#confirm-ok", okLabel);
  d.returnValue = "";
  return new Promise((resolve) => {
    d.onclose = () => resolve(d.returnValue === "ok");
    d.showModal();
  });
}

// ------------------------------------------------------------------ TGIF token (Setup › DMR › TGIF)
// A secret field with Clear: kept unless typed anew or cleared.
function tgifTokenField(id, cfg) {
  const input = el("input", { id, type: "password", value: "", autocomplete: "off", spellcheck: false });
  const set = !!cfg.tgifApiToken;
  input.placeholder = set ? "Set (leave blank to keep it)" : "Not set";
  const clear = el("button", { type: "button", className: "btn", textContent: "Clear", hidden: !set });
  input.addEventListener("input", () => { delete input.dataset.clear; });
  clear.addEventListener("click", () => {
    input.value = "";
    input.dataset.clear = "1";
    input.placeholder = "Cleared: Save to remove the token";
  });
  return el("div", { className: "secret-wrap tgif-token" }, el("div", { className: "row" }, input, clear));
}

// ------------------------------------------------------------------ COM port pickers
// The ports the system reports now, plus the saved one when it is not plugged in.
let portCache = null;
async function systemPorts(again) {
  if (!portCache || again) portCache = await invoke("serial_ports").catch(() => []);
  return portCache;
}
function portPicker(id, current, onChange) {
  const sel = el("select", { id });
  // The saved value is there straight away, so nothing is lost before the list arrives.
  if (current) sel.append(el("option", { value: current, textContent: current }));
  const note = el("span", { className: "help port-note" });
  const fill = async (again) => {
    const ports = await systemPorts(again);
    const cur = sel.value || current || "";
    const opts = ports.map((p) => el("option", { value: p.name, textContent: p.description ? `${p.name} · ${p.description}` : p.name }));
    if (cur && !ports.some((p) => p.name === cur)) opts.unshift(el("option", { value: cur, textContent: `${cur} (not found now)` }));
    if (!opts.length) opts.push(el("option", { value: "", textContent: "No COM ports found" }));
    sel.replaceChildren(...opts);
    sel.value = cur || ports[0]?.name || "";
    note.textContent = ports.length ? "" : "No COM ports found. Plug the device in, then press Refresh.";
    if (!cur && sel.value) onChange?.(sel.value);
  };
  const refresh = el("button", { type: "button", className: "btn port-refresh", textContent: "Refresh", title: "Look for COM ports again" });
  refresh.addEventListener("click", () => fill(true));
  sel.addEventListener("change", () => onChange?.(sel.value));
  fill(false);
  return { box: el("div", { className: "port-picker" }, sel, refresh), note, sel };
}

// ------------------------------------------------------------------ BrandMeister master picker
// The masters from the downloaded master list, named by number and country,
// plus (unless `other` is false, as in the wizard) "Other address…" for a host
// name or a master not in the list. Always a drop-down. RedDV has a built-in
// copy of the list for the first start; should even that be missing, it says
// the list is not downloaded yet, looks again every 2 s for as long as it is
// on screen, and offers Try again when no download is running.
// The text box (id `id`) holds the address that is saved; it is shown only
// for "Other address…".
let bmMasterCache = null;
const regionName = (() => {
  try {
    const names = new Intl.DisplayNames(["en"], { type: "region" });
    return (code) => { try { return (code && names.of(code)) || code || "Unknown country"; } catch { return code; } };
  } catch { return (code) => code || "Unknown country"; }
})();
function bmMasterPicker(id, current, onChange, other = true) {
  const OTHER = "\u0000other";
  const sel = el("select", { id: `${id}-pick` });
  const input = el("input", { id, type: "text", value: current || "", autocomplete: "off", spellcheck: false, placeholder: "IP address or host name", hidden: true });
  const retry = el("button", { type: "button", className: "btn small", textContent: "Try again", hidden: true });
  const sync = () => { input.hidden = sel.value !== OTHER; };
  const otherOption = (cur, known) => el("option", { value: OTHER, textContent: cur && !known ? `Other address (${cur})` : "Other address…" });
  // No list yet: one disabled line saying why, plus "Other address…" in Setup
  const waiting = (text) => {
    const cur = input.value.trim();
    sel.replaceChildren(el("option", { value: "", disabled: true, textContent: text }), ...(other ? [otherOption(cur, false)] : []));
    sel.value = other && cur ? OTHER : "";
    sync();
  };
  const fill = () => {
    const masters = bmMasterCache.map((m) => ({ ...m, place: regionName(m.country) }))
      .sort((a, b) => a.place.localeCompare(b.place) || a.id - b.id);
    const cur = input.value.trim();
    const known = masters.some((m) => m.address === cur);
    const choose = !cur || (!other && !known);
    sel.replaceChildren(
      ...(choose ? [el("option", { value: "", textContent: "Choose your nearest master…" })] : []),
      ...masters.map((m) => el("option", { value: m.address, textContent: `${m.id} · ${m.place}` })),
      ...(other ? [otherOption(cur, known)] : []));
    sel.value = known ? cur : choose ? "" : OTHER;
    if (!other && !known && cur) { input.value = ""; onChange?.(""); }
    retry.hidden = true;
    sync();
  };
  (async () => {
    if (!bmMasterCache?.length) bmMasterCache = await invoke("bm_masters").catch(() => []);
    while (!bmMasterCache.length) {
      const running = (await invoke("update_progress").catch(() => null))?.running;
      waiting(running ? "Downloading the master list…" : "The master list is not downloaded yet");
      retry.hidden = !!running;
      await new Promise((r) => setTimeout(r, 2000));
      if (!sel.isConnected) return;
      bmMasterCache = await invoke("bm_masters").catch(() => []);
    }
    fill();
  })();
  retry.addEventListener("click", () => {
    retry.hidden = true;
    waiting("Downloading the master list…");
    invoke("update_start", { group: "dmr" }).catch((e) => toast(String(e), true));
  });
  sel.addEventListener("change", () => {
    if (sel.value === OTHER) { sync(); input.focus(); return; }
    input.value = sel.value;
    sync();
    onChange?.(sel.value);
  });
  input.addEventListener("input", () => onChange?.(input.value));
  return { box: el("div", { className: "master-picker" }, sel, input, retry), sel, input };
}

// ------------------------------------------------------------------ setup dialog
let setupConfig = null;

async function openSetup() {
  portCache = null; // look for ports again each time Setup opens
  setupConfig = await invoke("get_config");
  const info = await invoke("app_info");
  setText("#settings-path", info.settingsPath);
  buildSetup(setupConfig);
  $("#setup-messages").replaceChildren();
  $("#setup").showModal();
}

// The Plugins page is static markup (kept live by renderPlugins); buildSetup
// moves it into the page list after AMBE.
const pluginsPage = $("#setup-plugins");

function buildSetup(cfg) {
  const nav = $("#setup-nav");
  const pages = $("#setup-pages");
  nav.replaceChildren();
  pages.replaceChildren();
  const addPluginsPage = () => {
    pluginsPage.hidden = true;
    pages.append(pluginsPage);
    const b = el("button", { type: "button", textContent: t("setup.group.plugins", "Plugins") });
    b.addEventListener("click", () => showSetupPage("plugins"));
    b.dataset.page = "plugins";
    nav.append(b);
  };
  for (const group of window.SETUP_SCHEMA) {
    const page = el("div", { className: "setup-page", id: `setup-${group.id}`, hidden: true });
    for (const f of group.fields) {
      if (f.heading) { page.append(el("h4", { textContent: t(`setup.heading.${f.heading}`, f.heading) })); continue; }
      if (f.note) { page.append(el("p", { className: "note muted small", textContent: f.note })); continue; }
      if (f.type === "servers") { page.append(serverEditor(f, cfg[f.key] || [])); continue; }
      if (f.panel === "remote") { page.append(remotePanel()); continue; }
      if (f.action) {
        const b = el("button", { type: "button", className: "btn", textContent: f.label });
        b.addEventListener("click", async () => {
          if (f.confirm && !(await askConfirm(f.label, f.confirm, f.okLabel || f.label))) return;
          send({ type: f.action }).then(() => toast(f.done || "Done"));
        });
        page.append(el("span", { className: "lbl" }), el("div", { className: "ctl action-ctl" }, b, el("span", { className: "help", textContent: f.help || "" })));
        continue;
      }
      const id = `cfg-${f.key}`;
      let ctl;
      let portNote = null;
      if (f.type === "bool") {
        ctl = el("input", { type: "checkbox", id, checked: !!cfg[f.key] });
        if (f.warn) {
          const box = ctl;
          box.addEventListener("change", async () => {
            if (box.checked && !(await askConfirm(f.label, f.warn, "Allow"))) box.checked = false;
          });
        }
      } else if (f.type === "port") {
        const p = portPicker(id, cfg[f.key] || "");
        ctl = p.box;
        portNote = p.note;
      } else if (f.type === "totp") {
        ctl = totpField(id, f.level, cfg);
      } else if (f.type === "tgifToken") {
        ctl = tgifTokenField(id, cfg);
      } else if (f.type === "bmMaster") {
        ctl = bmMasterPicker(id, cfg[f.key] || "").box;
      } else if (f.type === "select" && !f.editable) {
        ctl = el("select", { id }, ...f.options.map((o) => el("option", { value: o.value, textContent: o.label })));
        ctl.value = String(cfg[f.key]);
      } else if (f.type === "range") {
        const r = el("input", { type: "range", id, min: f.min, max: f.max, value: cfg[f.key] });
        const o = el("output", { value: cfg[f.key] });
        r.addEventListener("input", () => (o.value = r.value));
        ctl = el("div", { className: "range" }, r, o);
      } else {
        const list = f.editable ? `${id}-list` : undefined;
        ctl = el("input", { id, type: f.type === "number" ? "number" : f.type === "password" ? "password" : "text", value: f.secret ? "" : cfg[f.key] ?? "" });
        if (f.secret) ctl.placeholder = cfg[f.key] ? "Set (leave blank to keep it)" : "Not set";
        if (f.strength) {
          const meter = el("span", { className: "strength" });
          const input = ctl;
          let t = null;
          input.addEventListener("input", () => {
            clearTimeout(t);
            t = setTimeout(async () => {
              if (!input.value) { meter.textContent = ""; meter.className = "strength"; return; }
              const r = await invoke("password_strength", { password: input.value }).catch(() => null);
              if (!r) return;
              meter.className = `strength ${r.strength}`;
              meter.textContent = { weak: "Weak", ok: "OK", strong: "Strong" }[r.strength] + (r.why.length ? `: ${r.why.join("; ")}` : "");
            }, 200);
          });
          ctl = el("div", { className: "secret-wrap" }, input, meter);
        }
        if (f.maxlength) ctl.maxLength = f.maxlength;
        if (f.inputmode) ctl.inputMode = f.inputmode;
        if (f.min !== undefined) ctl.min = f.min;
        if (f.max !== undefined) ctl.max = f.max;
        if (list) {
          ctl.setAttribute("list", list);
          page.append(el("datalist", { id: list }, ...f.options.map((o) => el("option", { value: o.value }))));
        }
        if (f.upper) ctl.addEventListener("input", () => (ctl.value = ctl.value.toUpperCase()));
        if (f.nospace) {
          ctl.addEventListener("keydown", (e) => {
            if (e.key === " ") {
              e.preventDefault();
              help.classList.add("flash");
              help.textContent = "Spaces are not allowed here. Enter the reflector and module together, e.g. DCS600A.";
            }
          });
        }
      }
      const help = el("span", { className: "help", textContent: f.help || "" });
      const wrap = el("div", { className: "ctl" }, ctl, help);
      if (portNote) wrap.append(portNote);
      const lbl = el("label", { className: "lbl", htmlFor: id, textContent: t(`setup.${f.key}`, f.label) });
      lbl.dataset.field = wrap.dataset.field = f.key;
      page.append(lbl, wrap);
    }
    pages.append(page);
    const b = el("button", { type: "button", textContent: t(`setup.group.${group.id}`, group.title) });
    if (group.sub) b.classList.add("sub");
    b.addEventListener("click", () => showSetupPage(group.id));
    b.dataset.page = group.id;
    nav.append(b);
    if (group.id === "ambe") addPluginsPage();
  }
  // Fields that depend on a toggle.
  for (const group of window.SETUP_SCHEMA) {
    for (const f of group.fields.filter((x) => x.dependsOn)) {
      const src = $(`#cfg-${f.dependsOn}`);
      // The whole control: a port picker's Refresh button too.
      const sync = () => $$("select, input, button", $(`#cfg-${f.key}`).closest(".ctl")).forEach((c) => (c.disabled = !src.checked));
      src.addEventListener("change", sync);
      sync();
    }
  }
  // Fields shown only for some values of another field (e.g. the port settings for the chosen device).
  for (const group of window.SETUP_SCHEMA) {
    for (const f of group.fields.filter((x) => x.showFor)) {
      const [srcKey, values] = Object.entries(f.showFor)[0];
      const src = $(`#cfg-${srcKey}`);
      const sync = () => {
        const show = values.includes(src.value);
        $$(`[data-field="${f.key}"]`).forEach((n) => (n.hidden = !show));
      };
      src.addEventListener("change", sync);
      sync();
    }
  }
  showSetupPage("general");
}

// Setup › DMR › Custom servers and Setup › Analogue › VAFM servers: editable lists.
const VAFM_COLS = [
  { key: "name", label: "Name", placeholder: "e.g. Club VAFM" },
  { key: "host", label: "Host", placeholder: "host name or IP" },
  { key: "port", label: "Port", placeholder: "43000", width: "80px", number: true },
  { key: "transport", label: "Transport", options: [["udp", "UDP"], ["tcp", "TCP"]] },
  { key: "passphrase", label: "Passphrase", type: "password", placeholder: "if the server has one" },
];
window.VAFM_COLS = VAFM_COLS;
const SERVER_COLS = [
  { key: "name", label: "Name", placeholder: "e.g. Club server" },
  { key: "host", label: "Host", placeholder: "host name or IP" },
  { key: "port", label: "Port", placeholder: "62031", width: "80px", number: true },
  { key: "password", label: "Password", type: "password" },
  { key: "options", label: "Options", placeholder: "optional" },
];
function serverColumns(f) {
  return f.columns === "vafm" ? VAFM_COLS : SERVER_COLS;
}
function serverEditor(f, list) {
  const cols = serverColumns(f);
  const body = el("tbody", { id: `cfg-${f.key}` });
  const addRow = (srv) => {
    const tr = el("tr");
    for (const c of cols) {
      const input = c.options
        ? el("select", {}, ...c.options.map(([v, t]) => el("option", { value: v, textContent: t, selected: (srv[c.key] || c.options[0][0]) === v })))
        : el("input", { type: c.type || "text", value: srv[c.key] ?? "", placeholder: c.placeholder || "", autocomplete: "off", spellcheck: false });
      input.dataset.col = c.key;
      if (c.width) input.style.width = c.width;
      tr.append(el("td", {}, input));
    }
    const rm = el("button", { type: "button", className: "btn", textContent: "Remove" });
    rm.addEventListener("click", () => { tr.remove(); empty.hidden = body.children.length > 0; });
    tr.append(el("td", {}, rm));
    body.append(tr);
    empty.hidden = true;
  };
  const empty = el("p", { className: "muted small", textContent: f.empty || "No custom servers yet." });
  const add = el("button", { type: "button", className: "btn", textContent: "Add server" });
  add.addEventListener("click", () => { addRow({ port: f.defaultPort || 62031 }); $("input", body.lastElementChild).focus(); });
  const table = el("table", { className: "grid servers" },
    el("thead", {}, el("tr", {}, ...cols.map((c) => el("th", { textContent: c.label })), el("th"))), body);
  list.forEach(addRow);
  empty.hidden = list.length > 0;
  return el("div", { className: "servers-editor" }, el("p", { className: "help", textContent: f.help }), table, empty, add);
}
function collectServers(f) {
  const cols = serverColumns(f);
  return $$(`#cfg-${f.key} tr`).map((tr) => {
    const row = {};
    for (const c of cols) {
      const v = $(`[data-col="${c.key}"]`, tr).value;
      row[c.key] = c.number ? Number(v) || 0 : c.type === "password" ? v : v.trim();
    }
    return row;
  }).filter((x) => x.name || x.host);
}

function showSetupPage(id) {
  $$(".setup-page").forEach((p) => (p.hidden = p.id !== `setup-${id}`));
  $$("#setup-nav button").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.page === id)));
}

function collectSetup() {
  const cfg = { ...setupConfig };
  for (const group of window.SETUP_SCHEMA) {
    for (const f of group.fields) {
      if (f.heading || f.note || f.action || f.panel || f.type === "totp") continue;
      if (f.type === "servers") { cfg[f.key] = collectServers(f); continue; }
      const c = $(`#cfg-${f.key}`);
      if (f.type === "tgifToken") {
        // The token is kept unless typed anew or cleared.
        const typed = c.value.trim();
        cfg.tgifApiToken = c.dataset.clear === "1" ? "" : typed || setupConfig.tgifApiToken || "";
        continue;
      }
      if (f.secret) { cfg[f.key] = c.value || setupConfig[f.key] || ""; continue; }
      if (f.type === "bool") cfg[f.key] = c.checked;
      else if (f.type === "number" || f.type === "range" || f.number) cfg[f.key] = Number(c.value) || 0;
      else cfg[f.key] = c.value;
    }
  }
  return cfg;
}

// Save and close (`keepOpen` false) or Save and apply (Setup stays open on the
// same page, showing the saved values).
async function saveSetup(keepOpen = false) {
  const out = await invoke("save_config", { config: collectSetup() });
  const msgs = $("#setup-messages");
  const showMessages = () => msgs.replaceChildren(
    ...out.errors.map((t) => el("p", { className: "error", textContent: t })),
    ...out.warnings.map((t) => el("p", { className: "warning", textContent: t })));
  showMessages();
  if (keepOpen) {
    if (out.saved) {
      // Show what was saved (secrets go back to "Set", derived values update).
      const shown = $$(".setup-page").find((p) => !p.hidden);
      const page = shown ? shown.id.slice("setup-".length) : "general";
      const pane = $("#setup-pages"), nav = $("#setup-nav");
      const top = pane.scrollTop, navTop = nav.scrollTop;
      setupConfig = await invoke("get_config");
      buildSetup(setupConfig);
      showSetupPage(page);
      pane.scrollTop = top;
      nav.scrollTop = navTop;
      showMessages();
      if (!out.errors.length && !out.warnings.length) toast("Saved and applied");
      if (out.reconnect.length) askReconnect(out.reconnect);
    }
    render(await invoke("snapshot"));
    return;
  }
  if (out.saved && out.reconnect.length) {
    $("#setup").close();
    askReconnect(out.reconnect);
  } else if (out.saved && !out.warnings.length) $("#setup").close();
  else if (out.saved) setTimeout(() => $("#setup").close(), 1800);
  render(await invoke("snapshot"));
}

function askReconnect(labels) {
  $("#reconnect-list").replaceChildren(...labels.map((t) => el("li", { textContent: t })));
  const d = $("#reconnect-dialog");
  d.returnValue = "";
  d.onclose = () => {
    if (d.returnValue === "now") send({ type: "reconnect" });
    else toast(`Saved. Changes to ${labels.join(", ")} take effect after you turn the device off and on.`);
  };
  d.showModal();
}
$("#reconnect-pending").addEventListener("click", () => snap?.pendingReconnect?.length && askReconnect(snap.pendingReconnect));
$("#setup-save").addEventListener("click", () => saveSetup(false));
$("#setup-apply").addEventListener("click", () => saveSetup(true));
$("#setup-cancel").addEventListener("click", () => $("#setup").close());

function openAbout() {
  setText("#about-version", `Version ${snap?.version ?? ""}${snap?.simulated ? " · simulated backend" : ""}`);
  $("#about").showModal();
}

// ------------------------------------------------------------------ keyboard
function isTextField(t) {
  return t && (t.tagName === "TEXTAREA" || (t.tagName === "INPUT" && !["checkbox", "range", "radio", "button"].includes(t.type)));
}

document.addEventListener("keydown", (e) => {
  const setupOpen = $("#setup").open;
  const ctrl = e.ctrlKey || e.metaKey;
  const combo = `${ctrl ? "C" : ""}${e.altKey ? "A" : ""}${e.shiftKey ? "S" : ""}+${e.code}`;
  const inText = isTextField(e.target);

  if (setupOpen) {
    if (combo === "C+KeyS") { e.preventDefault(); saveSetup(false); }
    else if (combo === "C+KeyX" && !inText) { e.preventDefault(); $("#setup").close(); }
    return;
  }
  if ($("#about").open || $("#wizard").open) return;
  if (!snap) return;

  const tile = (m) => snap.tiles.find((t) => t.mode === m);
  const proto = (m, on) => () => { const t = tile(m); if (t.available || t.on) send({ type: "setProtocol", mode: m, on }); };
  const dstarOn = () => tile("DSTAR").on && snap.selectedMode === "DSTAR";
  const fusionOn = () => tile("FUSION").on && snap.selectedMode === "FUSION";
  const fam = (cond, type, family) => () => cond() && send({ type, family });
  const actions = {
    "C+KeyS": () => openSetup(),
    "C+KeyR": () => $("#linkbar").hidden || $("#reflector").focus(),
    "C+KeyM": () => $("#mode").focus(),
    "C+KeyP": () => send({ type: "setSerial", on: true }),
    "CS+KeyP": () => send({ type: "setSerial", on: false }),
    "C+KeyC": proto("DMR", true),
    "C+KeyD": proto("DMR", false),
    "CAS+KeyD": proto("DSTAR", true),
    "CAS+KeyX": proto("DSTAR", false),
    "C+KeyF": proto("FUSION", true),
    "CAS+KeyF": proto("FUSION", false),
    "C+KeyN": proto("NXDN", true),
    "CAS+KeyN": proto("NXDN", false),
    "C+KeyZ": fam(dstarOn, "selectDStarFamily", "REF"),
    "C+KeyX": fam(dstarOn, "selectDStarFamily", "DCS"),
    "C+KeyJ": fam(dstarOn, "selectDStarFamily", "XRF"),
    "C+KeyW": fam(dstarOn, "selectDStarFamily", "XLX"),
    "C+KeyY": fam(fusionOn, "selectFusionFamily", "YSF"),
    "CA+KeyF": fam(fusionOn, "selectFusionFamily", "FCS"),
    "C+KeyL": () => snap.link.canLink && send({ type: "link" }),
    "C+KeyU": () => snap.link.canLink && send({ type: "unlink" }),
    "C+KeyG": () => snap.dialEnabled && setCallType("group"),
    "CS+KeyG": () => snap.dialEnabled && setCallType("private"),
    "CS+KeyL": dialLastHeard,
    "+F2": () => send({ type: "stepNoiseLevel", up: true }),
    "+F3": () => send({ type: "stepNoiseLevel", up: false }),
  };
  // Keep clipboard keys working inside text fields.
  if (inText && ["C+KeyC", "C+KeyX", "C+KeyZ", "C+KeyY"].includes(combo)) return;
  if (combo === "+Space" || combo === "S+Space") {
    if (inText || e.target.tagName === "SELECT" || e.target.tagName === "BUTTON" || e.repeat) return;
    e.preventDefault();
    if (combo === "S+Space") toggleReply(); else togglePtt();
    return;
  }
  const act = actions[combo];
  if (act) { e.preventDefault(); act(); }
});

// ------------------------------------------------------------------ start
invoke("get_config").then((c) => window.setLanguage(window.LANGUAGE_CODES[c.language] || "en"));
T.event.listen("snapshot", (e) => render(e.payload));
T.event.listen("meters", (e) => { meters = e.payload; });
invoke("snapshot").then(render);


// Links to web pages (About credits, plugin sources) open in the browser,
// not inside RedDV's window.
document.addEventListener("click", (e) => {
  const a = e.target.closest?.('a[target="_blank"]');
  if (!a || !/^https?:/.test(a.href) || !T?.opener) return;
  e.preventDefault();
  T.opener.openUrl(a.href).catch(() => {});
});
