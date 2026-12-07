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

// First-start wizard: walks a new user through the settings needed to get on
// air, then saves them through the same path as Setup. It opens by itself
// while there is no settings file, and from Menu › Setup wizard.
"use strict";

// Values the packaged defaults carry in place of the user's own; the wizard shows them empty.
const WIZ_PLACEHOLDERS = { myCall: ["NOCALL"], ambeDmrId: [2043000], dmrId: [2040000], dmrIdSimple: [2040000], nxdnId: [9999], dmrMaster: ["213.222.29.197"] };
// The modes the user wants to set up: the wizard asks for the settings of
// the ticked ones only. They are not saved, and nothing turns on by itself.
const WIZ_MODES = [
  { key: "wantDmr", mode: "DMR", label: "DMR", help: "BrandMeister, DMR+, TGIF and other DMR networks. Needs a DMR ID." },
  { key: "wantDstar", mode: "DSTAR", label: "D-STAR", help: "REF, DCS, XRF and XLX reflectors. Uses your callsign." },
  { key: "wantFusion", mode: "FUSION", label: "Fusion (C4FM)", help: "YSF and FCS reflectors. Uses your callsign." },
  { key: "wantNxdn", mode: "NXDN", label: "NXDN", help: "NXDN reflectors. Needs an NXDN ID." },
  { key: "wantP25", mode: "P25", label: "P25", help: "P25 reflectors. Needs the IMBE vocoder plugin, installed separately." },
  { key: "wantM17", mode: "M17", label: "M17", help: "M17 reflectors. Uses your callsign. Needs the Codec2 vocoder plugin, installed separately." },
];
const DEVICE_OPTS = [
  { value: "ambeSerial", label: "AMBE vocoder on a USB/COM port (ThumbDV, BAO3000…)" },
  { value: "ambeServer", label: "AMBE vocoder on the network (AMBEserver)" },
  { value: "plugins", label: "No hardware: vocoder plugins only" },
];
const DMR_NETS = [
  { value: "BM", label: "BrandMeister" }, { value: "TGIF", label: "TGIF" }, { value: "FREEDMR", label: "FreeDMR" },
  { value: "DMRPLUS", label: "DMR+" }, { value: "VKDMR", label: "VK-DMR" }, { value: "SYSTEMX", label: "SystemX" },
  { value: "ADNSYSTEMS", label: "ADN Systems" }, { value: "XLXDMR", label: "XLX" }, { value: "URF", label: "URF" },
];
const DIGITS = (n) => (v) => !v || !/^\d+$/.test(String(v)) || String(v).length > n;

// Each field: key (Config field), label, help (shown under the box), type, and optional
// show(w) / need(w) / bad(v, w) → message.
const WIZARD_STEPS = [
  {
    id: "welcome", title: "Welcome to RedDV", short: "Welcome",
    intro: "This wizard asks for the few settings RedDV needs to get you on air: your callsign and IDs, your hardware, and the modes you want to use. " +
      "It takes a couple of minutes. Everything here can be changed later in <b>Menu › Setup</b>, which also holds the less common settings.",
  },
  {
    id: "modes", title: "Modes", short: "Modes",
    intro: "Tick the modes you want to set up now. The next pages ask for each one's settings; modes left unticked can be set up later in Setup. Nothing turns on or links by itself: you turn modes on and link reflectors from the main screen.",
    modes: true,
  },
  {
    id: "station", title: "Your station", short: "Station",
    intro: "These identify you on every network.",
    fields: [
      { key: "myCall", label: "Callsign", type: "text", upper: true, maxlength: 8, placeholder: "e.g. VK2ABC",
        help: "Your amateur radio callsign, without any suffix. Sent with every transmission and shown to other stations.",
        bad: (v) => String(v).trim().length < 3 && "Enter your callsign." },
      { key: "ambeDmrId", label: "DMR ID", type: "number", placeholder: "e.g. 5051234",
        help: "Your personal 7-digit radio ID from radioid.net (free registration). Used as the caller ID on DMR, and on Fusion and P25 links. Leave empty if you will not use DMR or P25.",
        need: (w) => w.wantDmr || w.wantP25,
        bad: (v) => DIGITS(9)(v) && "Enter your DMR ID from radioid.net (digits only)." },
    ],
  },
  {
    id: "hardware", title: "Your hardware", short: "Hardware",
    intro: "How RedDV turns your voice into digital audio. With a vocoder, you talk through the PC's microphone and speaker.",
    fields: [
      { key: "device", label: "Hardware", type: "select", options: DEVICE_OPTS,
        help: "Pick what is plugged in. Without hardware, modes are only available if a vocoder plugin covers them (see Setup › Plugins)." },
      { key: "ambeComport", label: "Vocoder COM port", type: "port", show: (w) => w.device === "ambeSerial",
        help: "The COM port Windows gave the vocoder. The list shows the ports present now; USB adapters show their name. Plug the vocoder in and press Refresh if it is missing." },
      { key: "ambeSpeed", label: "Vocoder serial speed", type: "select", options: [230400, 460800, 921600], number: true, show: (w) => w.device === "ambeSerial",
        help: "ThumbDV and BAO3000 use 460800." },
      { key: "ambeServerHost", label: "AMBEserver address", type: "text", show: (w) => w.device === "ambeServer",
        help: "IP address or host name of the PC or Raspberry Pi running AMBEserver.",
        bad: (v, w) => w.device === "ambeServer" && !String(v).trim() && "Enter the AMBEserver address." },
      { key: "ambeServerPort", label: "AMBEserver port", type: "number", show: (w) => w.device === "ambeServer",
        help: "The UDP port AMBEserver listens on (often 2460)." },
      { key: "comport", label: "Radio modem COM port", type: "port", show: (w) => w.device === "radio",
        help: "The COM port Windows gave the DVMEGA or MMDVM board. Plug it in and press Refresh if it is missing." },
      { key: "frequency", label: "Frequency (Hz)", type: "text", inputmode: "numeric", show: (w) => w.device === "radio",
        help: "The radio modem's RF frequency in hertz, digits only, e.g. 434300000 for 434.300 MHz. Pick a simplex digital-voice frequency allowed by your licence.",
        bad: (v) => !/^\d{9,}$/.test(String(v).trim()) && "Enter the frequency in hertz, at least nine digits." },
    ],
  },
  {
    id: "dmr", title: "DMR", short: "DMR", when: (w) => w.wantDmr,
    intro: "Your DMR network and how your hotspot signs in to it.",
    fields: [
      { key: "dmrNetwork", label: "Network", type: "select", options: DMR_NETS,
        help: "The DMR network to start with. BrandMeister is the largest. More networks can be turned on later in Setup › DMR; the main screen lists the ones turned on." },
      { key: "dmrId", label: "Hotspot ID", type: "number", placeholder: "e.g. 505123401",
        help: "The ID RedDV signs in with: your DMR ID plus a two-digit suffix (01–99), e.g. 5051234 → 505123401. Each hotspot or app you run at the same time needs a different suffix.",
        bad: (v) => DIGITS(9)(v) && "Enter the hotspot ID (digits only)." },
      { key: "dmrIdSimple", label: "Simple-mode ID", type: "number", placeholder: "Usually your DMR ID",
        help: "The ID used as the caller in DMR+ simple mode. Normally the same as your DMR ID.",
        bad: (v) => String(v) !== "" && DIGITS(9)(String(v)) && "Digits only." },
      { key: "dmrMaster", label: "BrandMeister master", type: "bmMaster", show: (w) => w.dmrNetwork === "BM",
        help: "Your nearest BrandMeister master, e.g. 5051 for Australia.",
        bad: (v, w) => w.dmrNetwork === "BM" && !String(v).trim() && "Choose a master." },
      { key: "dmrPassword", label: "Hotspot password", type: "password", show: (w) => w.dmrNetwork === "BM",
        help: "Set in BrandMeister SelfCare › Hotspot security. RedDV cannot sign in without it." },
      { key: "bmApiKey", label: "API key (optional)", type: "password", show: (w) => w.dmrNetwork === "BM",
        help: "From BrandMeister SelfCare › Profile › API keys. Lets the Talkgroups tab link talkgroups without transmitting. Can be added later." },
      { key: "dmrplusPassword", label: "DMR+ password (optional)", type: "password", show: (w) => w.dmrNetwork === "DMRPLUS",
        help: "Leave empty to use PASSWORD, the usual DMR+ password. You pick the master on the main screen." },
      { key: "vkdmrPassword", label: "VK-DMR password (optional)", type: "password", show: (w) => w.dmrNetwork === "VKDMR",
        help: "Leave empty to use PASSWORD, VK-DMR's published hotspot password. You pick the master on the main screen." },
      { key: "tgifPassword", label: "TGIF password", type: "password", show: (w) => w.dmrNetwork === "TGIF",
        help: "Your hotspot password from the TGIF website." },
      { key: "adnPassword", label: "ADN Systems password", type: "password", show: (w) => w.dmrNetwork === "ADNSYSTEMS",
        help: "The password ADN Systems gave you for your hotspot." },
    ],
  },
  {
    id: "dstar", title: "D-STAR", short: "D-STAR", when: (w) => w.wantDstar,
    intro: "D-STAR identifies you by callsign, so it needs no ID.",
    fields: [
      { key: "dstarModule", label: "Local module", type: "select", options: ["A", "B", "C", "D", "E"],
        help: "The module letter of your own station, sent after your callsign. D is the usual choice for a hotspot or DV dongle." },
      { key: "dstarSlowText", label: "Status text", type: "text", maxlength: 20,
        help: "Up to 20 characters other stations' radios show with your callsign, e.g. your name and town." },
    ],
  },
  {
    id: "fusion", title: "Fusion", short: "Fusion", when: (w) => w.wantFusion,
    intro: "Fusion identifies you by callsign, so it needs no ID.",
    fields: [
      { key: "fusionQth", label: "Locator", type: "text", upper: true, maxlength: 6,
        help: "Your 6-character Maidenhead locator, e.g. QF56od. Optional." },
    ],
  },
  {
    id: "nxdn", title: "NXDN", short: "NXDN", when: (w) => w.wantNxdn,
    intro: "NXDN uses its own short ID.",
    fields: [
      { key: "nxdnId", label: "NXDN ID", type: "number", placeholder: "1–65535",
        help: "Your NXDN radio ID from radioid.net (a separate registration from your DMR ID).",
        bad: (v) => (DIGITS(5)(v) || Number(v) < 1 || Number(v) > 65535) && "Enter your NXDN ID (1–65535)." },
    ],
  },
  {
    id: "p25", title: "P25", short: "P25", when: (w) => w.wantP25,
    intro: "P25 needs the IMBE vocoder plugin, which is installed separately into the RedDV plugins folder (Setup › Plugins).",
    fields: [
      { key: "p25Id", label: "P25 ID", type: "number", placeholder: "0 = use your DMR ID",
        help: "Your P25 radio ID. Leave it at 0 to use your DMR ID, which is what most people do.",
        bad: (v) => String(v) !== "" && (DIGITS(8)(String(v)) || Number(v) > 16777215) && "Enter a number up to 16777215, or 0." },
    ],
  },
  {
    id: "done", title: "Ready", short: "Finish",
    intro: "Check the summary below, then press <b>Finish</b> to save. Afterwards, plug in your hardware, switch the device on with the switch at the top left, then turn on the mode you want and link a reflector or talkgroup.",
    summary: true,
  },
];

let wiz = null; // { base, values, step, touched }
let wizardOffered = false;

async function openWizard() {
  portCache = null;
  const base = await invoke("get_config");
  const values = {};
  for (const s of WIZARD_STEPS) {
    for (const f of s.fields || []) values[f.key] = (WIZ_PLACEHOLDERS[f.key] || []).includes(base[f.key]) ? "" : base[f.key];
  }
  for (const m of WIZ_MODES) values[m.key] = false;
  if (!DEVICE_OPTS.some((o) => o.value === values.device)) values.device = "ambeSerial";
  wiz = { base, values, step: 0, touched: new Set(), tried: false };
  renderWizard();
  $("#wizard").showModal();
}

// Open by itself once on a first start, after the first-run list download has finished.
function maybeOfferWizard(s) {
  if (wizardOffered || !window.__firstRun) return;
  if (s.update?.running || $("#update").open || $("dialog[open]")) return;
  wizardOffered = true;
  openWizard();
}

const wizSteps = () => WIZARD_STEPS.filter((s) => !s.when || s.when(wiz.values));
const wizShown = (f) => !f.show || f.show(wiz.values);

function wizError(f) {
  if (!wizShown(f)) return "";
  const v = wiz.values[f.key];
  if (f.need && f.need(wiz.values) && (v === "" || v === undefined)) return `${f.label} is needed for the modes you picked.`;
  if (f.need && !f.need(wiz.values) && (v === "" || v === undefined)) return "";
  return (f.bad && f.bad(v ?? "", wiz.values)) || "";
}

function wizField(f) {
  const id = `wiz-${f.key}`;
  const v = wiz.values[f.key];
  let ctl;
  const opts = (f.options || []).map((o) => (typeof o === "object" ? o : { value: o, label: String(o) }));
  if (f.type === "port") {
    const p = portPicker(id, v || "", (val) => { wiz.values[f.key] = val; wiz.touched.add(f.key); });
    const wrap = el("div", { className: "wiz-field" }, el("label", { htmlFor: id, textContent: f.label }), p.box,
      el("span", { className: "help", textContent: f.help || "" }), p.note);
    wrap.dataset.key = f.key;
    return wrap;
  }
  if (f.type === "bmMaster") {
    const why = el("span", { className: "why" });
    let wrap;
    const p = bmMasterPicker(id, v || "", (val) => { wiz.values[f.key] = val.trim(); wiz.touched.add(f.key); if (wrap) wizMark(wrap, f); }, false);
    wrap = el("div", { className: "wiz-field" }, el("label", { htmlFor: p.sel.id, textContent: f.label }), p.box,
      el("span", { className: "help", textContent: f.help || "" }), why);
    wrap.dataset.key = f.key;
    if (wiz.tried) wizMark(wrap, f);
    return wrap;
  }
  if (f.type === "select" && !f.editable) {
    ctl = el("select", { id }, ...opts.map((o) => el("option", { value: o.value, textContent: o.label })));
    ctl.value = String(v);
  } else {
    ctl = el("input", { id, type: f.type === "password" ? "password" : "text", value: v ?? "", autocomplete: "off", spellcheck: false });
    if (f.type === "number") ctl.inputMode = "numeric";
    if (f.inputmode) ctl.inputMode = f.inputmode;
    if (f.maxlength) ctl.maxLength = f.maxlength;
    if (f.placeholder) ctl.placeholder = f.placeholder;
    if (f.editable) ctl.setAttribute("list", `${id}-list`);
  }
  const why = el("span", { className: "why" });
  const wrap = el("div", { className: "wiz-field" }, el("label", { htmlFor: id, textContent: f.label }), ctl,
    el("span", { className: "help", textContent: f.help || "" }), why);
  if (f.editable) wrap.append(el("datalist", { id: `${id}-list` }, ...opts.map((o) => el("option", { value: o.value }))));
  const update = () => {
    let x = ctl.value;
    if (f.upper && ctl.tagName === "INPUT") { x = x.toUpperCase(); if (f.nospace) x = x.replace(/\s/g, ""); ctl.value = x; }
    wiz.values[f.key] = f.number ? Number(x) : x;
    wiz.touched.add(f.key);
    wizSuggest(f.key);
    if (ctl.tagName === "SELECT") renderWizard(); // other fields may appear or disappear
    else wizMark(wrap, f);
  };
  ctl.addEventListener(ctl.tagName === "SELECT" ? "change" : "input", update);
  wrap.dataset.key = f.key;
  if (wiz.tried) wizMark(wrap, f);
  return wrap;
}

function wizMark(wrap, f) {
  const msg = wiz.tried ? wizError(f) : "";
  wrap.classList.toggle("invalid", !!msg);
  $(".why", wrap).textContent = msg;
}

// Fill the derived IDs from the DMR ID while the user has not typed their own.
function wizSuggest(key) {
  const v = wiz.values;
  if (key !== "ambeDmrId" || !/^\d{7}$/.test(String(v.ambeDmrId))) return;
  if (!wiz.touched.has("dmrId") && (v.dmrId === "" || /^\d{9}$/.test(String(v.dmrId)))) v.dmrId = `${v.ambeDmrId}01`;
  if (!wiz.touched.has("dmrIdSimple")) v.dmrIdSimple = String(v.ambeDmrId);
}

function wizModes() {
  return el("div", { className: "wizard-modes" }, ...WIZ_MODES.map((m) => {
    const id = `wiz-${m.key}`;
    const box = el("input", { type: "checkbox", id, checked: !!wiz.values[m.key] });
    box.addEventListener("change", () => {
      wiz.values[m.key] = box.checked;
      renderWizard();
    });
    return el("div", { className: "wiz-check" }, box, el("label", { htmlFor: id, textContent: m.label }), el("span", { className: "help", textContent: m.help }));
  }));
}

function wizSummary() {
  const v = wiz.values;
  const on = WIZ_MODES.filter((m) => v[m.key]);
  const dev = DEVICE_OPTS.find((o) => o.value === v.device)?.label ?? v.device;
  const port = v.device === "ambeSerial" ? ` on ${v.ambeComport}` : v.device === "ambeServer" ? ` at ${v.ambeServerHost}:${v.ambeServerPort}` : v.device === "radio" ? ` on ${v.comport}` : "";
  const rows = [
    ["Callsign", v.myCall || "—"],
    ["DMR ID", v.ambeDmrId || "—"],
    ["Hardware", dev + port],
    ["Modes set up", on.length ? on.map((m) => m.label).join(", ") : "None (set modes up later in Setup)"],
  ];
  if (v.wantDmr) rows.push(["DMR", `${DMR_NETS.find((n) => n.value === v.dmrNetwork)?.label ?? v.dmrNetwork} · hotspot ID ${v.dmrId || "—"}`]);
  if (v.wantDstar) rows.push(["D-STAR", `${v.myCall} ${v.dstarModule}`]);
  if (v.wantFusion) rows.push(["Fusion", v.fusionQth ? `Locator ${v.fusionQth}` : "Callsign only"]);
  if (v.wantNxdn) rows.push(["NXDN", `ID ${v.nxdnId || "—"}`]);
  if (v.wantP25) rows.push(["P25", `ID ${Number(v.p25Id) ? v.p25Id : "from DMR ID"} · needs the IMBE plugin`]);
  if (v.wantM17) rows.push(["M17", "Callsign only · needs the Codec2 plugin"]);
  return el("dl", { className: "wiz-summary" }, ...rows.flatMap(([k, x]) => [el("dt", { textContent: k }), el("dd", { textContent: String(x) })]));
}

function renderWizard() {
  const steps = wizSteps();
  wiz.step = Math.min(wiz.step, steps.length - 1);
  const step = steps[wiz.step];
  setText("#wizard-title", step.title);
  setText("#wizard-step", `Step ${wiz.step + 1} of ${steps.length}`);
  $("#wizard-progress").replaceChildren(...steps.map((s, i) => {
    const b = el("button", { type: "button", textContent: s.short, title: s.title === s.short ? "" : s.title });
    if (i === wiz.step) b.setAttribute("aria-current", "step");
    b.addEventListener("click", () => wizGo(i));
    return el("li", { className: i === wiz.step ? "current" : i < wiz.step ? "done" : "" }, b);
  }));
  const body = $("#wizard-body");
  const focused = document.activeElement?.id;
  body.replaceChildren();
  if (step.intro) body.append(el("p", { className: "intro", innerHTML: step.intro }));
  if (step.modes) body.append(wizModes());
  for (const f of (step.fields || []).filter(wizShown)) body.append(wizField(f));
  if (step.summary) body.append(wizSummary());
  if (focused && $(`#${focused}`, body)) $(`#${focused}`, body).focus();
  $("#wizard-back").hidden = wiz.step === 0;
  setText("#wizard-next", wiz.step === steps.length - 1 ? "Finish" : wiz.step === 0 ? "Start" : "Next");
  $("#wizard-messages").replaceChildren();
}

function wizStepErrors(i = wiz.step) {
  const step = wizSteps()[i];
  return (step.fields || []).filter((f) => wizError(f));
}

// Jump straight to a step from the progress bar; problems are shown on Finish.
function wizGo(i) {
  if (i === wiz.step) return;
  wiz.step = i;
  wiz.tried = false;
  renderWizard();
}

async function wizardNext() {
  const steps = wizSteps();
  const bad = wizStepErrors();
  if (bad.length) {
    wiz.tried = true;
    renderWizard();
    $(`#wiz-${bad[0].key}`)?.focus();
    return;
  }
  wiz.tried = false;
  if (wiz.step < steps.length - 1) { wiz.step++; renderWizard(); $("#wizard-body input, #wizard-body select")?.focus(); return; }
  // Steps can be skipped from the progress bar: take the user to the first one with a problem.
  const badStep = steps.findIndex((_, i) => wizStepErrors(i).length);
  if (badStep >= 0) {
    wiz.step = badStep;
    wiz.tried = true;
    renderWizard();
    $(`#wiz-${wizStepErrors(badStep)[0].key}`)?.focus();
    return;
  }
  const cfg = { ...wiz.base };
  for (const [k, x] of Object.entries(wiz.values)) {
    if (WIZ_MODES.some((m) => m.key === k)) continue; // the wizard's own ticks: not settings
    if (x === "" && typeof wiz.base[k] === "number") continue; // left empty: keep the stored value
    cfg[k] = typeof wiz.base[k] === "number" ? Number(x) || 0 : x;
  }
  if (wiz.values.dmrIdSimple === "" && wiz.values.ambeDmrId !== "") cfg.dmrIdSimple = Number(wiz.values.ambeDmrId);
  // BrandMeister's master list has no port: the wizard sets RedDV's default
  // (Setup › DMR › BrandMeister can change the address and port).
  if (wiz.values.wantDmr && cfg.dmrNetwork === "BM") {
    const info = await invoke("app_info").catch(() => null);
    if (info?.bmDefaultPort) cfg.dmrPort = info.bmDefaultPort;
  }
  // The network picked here is offered on the main screen.
  if (wiz.values.wantDmr) {
    const USE = { BM: "dmrUseBm", TGIF: "dmrUseTgif", FREEDMR: "dmrUseFreedmr", DMRPLUS: "dmrUseDmrplus", VKDMR: "dmrUseVkdmr", SYSTEMX: "dmrUseSystemx", ADNSYSTEMS: "dmrUseAdn", XLXDMR: "dmrUseXlx", URF: "dmrUseUrf" };
    if (USE[cfg.dmrNetwork]) cfg[USE[cfg.dmrNetwork]] = true;
  }
  cfg.backend = "hardware";
  const out = await invoke("save_config", { config: cfg });
  if (!out.saved) {
    $("#wizard-messages").replaceChildren(...out.errors.map((t) => el("p", { className: "error", textContent: t })));
    return;
  }
  window.__firstRun = false;
  $("#wizard").close();
  toast(out.warnings.length ? `Saved. ${out.warnings.join(" ")}` : "Saved. Switch the device on, then turn on a mode to get on air. Menu › Setup holds every other setting.");
  if (out.reconnect.length) askReconnect(out.reconnect);
  render(await invoke("snapshot"));
}

$("#wizard-next").addEventListener("click", wizardNext);
$("#wizard-back").addEventListener("click", () => { wiz.step = Math.max(0, wiz.step - 1); wiz.tried = false; renderWizard(); });
$("#wizard-cancel").addEventListener("click", () => {
  $("#wizard").close();
  toast("Nothing saved. Run the wizard any time from Menu › Setup wizard.");
});
$("#wizard").addEventListener("close", () => { if (snap?.update?.running) renderUpdate(snap.update); });
$("#wizard").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && e.target.tagName === "INPUT") { e.preventDefault(); wizardNext(); }
});
invoke("app_info").then((i) => { window.__firstRun = !!i.firstRun; if (snap) { maybeOfferWizard(snap); maybeOfferStaleLists(snap); } });
