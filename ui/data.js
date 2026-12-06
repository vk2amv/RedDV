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

// RedDV Data manager: call log, lists and raw settings.
"use strict";

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];
function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  Object.assign(e, props);
  for (const k of kids) if (k !== null && k !== undefined && k !== "") e.append(k);
  return e;
}
const LABEL = { DMR: "DMR", "D-STAR": "D-STAR", Fusion: "Fusion", NXDN: "NXDN", P25: "P25", M17: "M17" };
let statusTimer = null;
function status(text, error = false) {
  const s = $("#dm-status");
  s.textContent = text;
  s.classList.toggle("error", error);
  clearTimeout(statusTimer);
  if (!error) statusTimer = setTimeout(() => { if (s.textContent === text) s.textContent = ""; }, 12000);
}
const fail = (e) => status(String(e), true);

function askConfirm(title, text, okLabel = "OK") {
  const d = $("#confirm-dialog");
  $("#confirm-title").textContent = title;
  $("#confirm-text").textContent = text;
  $("#confirm-ok").textContent = okLabel;
  d.returnValue = "";
  return new Promise((resolve) => {
    d.onclose = () => resolve(d.returnValue === "ok");
    d.showModal();
  });
}

// ------------------------------------------------------------------ tabs
function selectTab(name) {
  for (const b of $$(".tabs button")) b.setAttribute("aria-selected", String(b.dataset.tab === name));
  for (const t of $$(".dm-tab")) t.hidden = t.id !== `tab-${name}`;
  if (name === "calls") loadCalls(true);
  if (name === "lists") loadLists();
  if (name === "settings") loadSettings();
  if (name === "security") loadSecurity();
}
for (const b of $$(".tabs button")) b.addEventListener("click", () => selectTab(b.dataset.tab));

// --------------------------------------------------------------- call log
const PAGE = 300;
let calls = [];
let callsTotal = 0;
const ticked = new Set();
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
function whenText(local) {
  const m = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2}):(\d{2})/.exec(local || "");
  return m ? `${+m[3]} ${MONTHS[+m[2] - 1]} ${m[1]} ${m[4]}:${m[5]}:${m[6]}` : local;
}
function lengthText(ms) {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return s < 60 ? `${Math.max(1, s)} s` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
function filter() {
  return { text: $("#f-text").value.trim(), from: $("#f-from").value, to: $("#f-to").value, mode: $("#f-mode").value, direction: $("#f-dir").value };
}
async function loadCalls(fresh) {
  if (fresh) { calls = []; ticked.clear(); }
  try {
    const page = await invoke("dm_calls", { filter: filter(), offset: calls.length, limit: PAGE });
    calls = calls.concat(page.rows);
    callsTotal = page.total;
    renderCalls();
  } catch (e) { fail(e); }
}
function renderCalls() {
  $("#calls-count").textContent = callsTotal ? `${calls.length.toLocaleString()} of ${callsTotal.toLocaleString()} call${callsTotal === 1 ? "" : "s"} shown` : "";
  $("#calls-empty").hidden = calls.length > 0;
  $("#calls-more").hidden = calls.length >= callsTotal;
  $("#calls tbody").replaceChildren(...calls.map((c) => {
    const box = el("input", { type: "checkbox", checked: ticked.has(c.id) });
    box.setAttribute("aria-label", `Tick ${c.call} ${whenText(c.local)}`);
    box.addEventListener("change", () => { box.checked ? ticked.add(c.id) : ticked.delete(c.id); syncTicks(); });
    const sent = c.direction === "tx";
    const tr = el("tr", {},
      el("td", { className: "check-col" }, box),
      el("td", { textContent: whenText(c.local) }),
      el("td", {}, sent ? el("span", { className: "pill sent", textContent: "sent" }) : (c.played ? "" : el("span", { className: "pill", textContent: "not played" }))),
      el("td", { textContent: c.call }),
      el("td", { textContent: c.name }),
      el("td", { textContent: LABEL[c.mode] || c.mode }),
      el("td", { textContent: c.path || c.destination }),
      el("td", { textContent: lengthText(c.durationMs) }));
    tr.addEventListener("click", (e) => { if (e.target !== box) { box.checked = !box.checked; box.dispatchEvent(new Event("change")); } });
    return tr;
  }));
  syncTicks();
}
function syncTicks() {
  $("#calls-delete").disabled = ticked.size === 0;
  $("#calls-delete").textContent = ticked.size ? `Delete ${ticked.size} ticked` : "Delete selected";
  const all = $("#calls-all");
  all.checked = calls.length > 0 && calls.every((c) => ticked.has(c.id));
  all.indeterminate = !all.checked && calls.some((c) => ticked.has(c.id));
}
$("#calls-all").addEventListener("change", (e) => {
  for (const c of calls) e.target.checked ? ticked.add(c.id) : ticked.delete(c.id);
  renderCalls();
});
let filterTimer = null;
for (const id of ["#f-text", "#f-from", "#f-to", "#f-mode", "#f-dir"]) {
  $(id).addEventListener(id === "#f-text" ? "input" : "change", () => { clearTimeout(filterTimer); filterTimer = setTimeout(() => loadCalls(true), 200); });
}
$("#calls-more").addEventListener("click", () => loadCalls(false));
$("#calls-delete").addEventListener("click", async () => {
  const n = ticked.size;
  if (!n || !(await askConfirm("Delete calls", `Delete ${n} call${n === 1 ? "" : "s"} from the call log? This cannot be undone.`, "Delete"))) return;
  try {
    const gone = await invoke("dm_delete_calls", { ids: [...ticked] });
    status(`${gone} call${gone === 1 ? "" : "s"} deleted`);
    loadCalls(true);
  } catch (e) { fail(e); }
});
async function exportCalls(format, which) {
  try {
    const msg = await invoke("dm_export_calls", { filter: filter(), format, which, ids: [...ticked] });
    if (msg) status(msg);
  } catch (e) { fail(e); }
}
$("#calls-csv").addEventListener("click", () => exportCalls("csv", ticked.size ? "selected" : "all"));
$("#calls-adif").addEventListener("click", () => exportCalls("adif", $("#adif-which").value));

// ------------------------------------------------------------------ lists
let lists = [];
let currentList = null;
let entries = [];
function listInfo() { return lists.find((l) => l.file === currentList); }
async function loadLists() {
  try {
    lists = await invoke("dm_lists");
    if (!currentList) currentList = lists[0]?.file;
    $("#list-nav").replaceChildren(...lists.map((l) => {
      const b = el("button", { type: "button" }, el("span", { textContent: l.label }), el("span", { className: "muted small", textContent: `${l.rows}${l.own ? ` · ${l.own} yours` : ""}` }));
      b.classList.toggle("active", l.file === currentList);
      b.addEventListener("click", () => { currentList = l.file; loadLists(); });
      return b;
    }));
    await loadEntries();
  } catch (e) { fail(e); }
}
async function loadEntries() {
  const info = listInfo();
  if (!info) return;
  $("#list-title").textContent = info.label;
  const when = info.fetchedAt ? new Date(info.fetchedAt * 1000).toLocaleString() : "never";
  $("#list-meta").textContent = `${info.rows} downloaded (updated ${when})`;
  for (const [cls, on] of [["col-port", info.port], ["col-password", info.password], ["col-modules", info.modules]]) {
    $$(`#entries .${cls}`).forEach((c) => (c.hidden = !on));
  }
  entries = await invoke("dm_list_entries", { list: info.file }).catch((e) => { fail(e); return []; });
  renderEntries();
}
function renderEntries() {
  const info = listInfo();
  const q = $("#list-filter").value.trim().toUpperCase();
  const rows = entries.filter((e) => !q || e.name.toUpperCase().includes(q) || e.host.toUpperCase().includes(q));
  $("#entries-empty").hidden = rows.length > 0;
  $("#entries tbody").replaceChildren(...rows.slice(0, 2000).map((e) => {
    const tag = e.hidden ? "hidden" : e.replaces ? "yours (replaces download)" : e.own ? "yours" : "";
    const actions = el("td", { className: "row-actions" });
    if (e.own) {
      const edit = el("button", { className: "btn small", type: "button", textContent: "Edit" });
      edit.addEventListener("click", () => openEntry(e));
      const del = el("button", { className: "btn small", type: "button", textContent: e.replaces ? "Use download" : "Delete" });
      del.addEventListener("click", () => removeEntry(e));
      actions.append(edit, del);
    } else if (e.hidden) {
      const show = el("button", { className: "btn small", type: "button", textContent: "Show" });
      show.addEventListener("click", () => removeEntry(e));
      actions.append(show);
    } else {
      const hide = el("button", { className: "btn small", type: "button", textContent: "Hide" });
      hide.addEventListener("click", () => saveEntry({ list: info.file, name: e.name, host: "", hidden: true }));
      const edit = el("button", { className: "btn small", type: "button", textContent: "Edit" });
      edit.title = "Make your own copy of this entry";
      edit.addEventListener("click", () => openEntry(e));
      actions.append(edit, hide);
    }
    const tr = el("tr", {},
      el("td", { textContent: e.name }),
      el("td", { textContent: e.host }),
      el("td", { className: "col-port", hidden: !info.port, textContent: e.port ?? "" }),
      el("td", { className: "col-password", hidden: !info.password, textContent: e.password ?? "" }),
      el("td", { className: "col-modules", hidden: !info.modules, textContent: e.modules }),
      el("td", {}, tag ? el("span", { className: `pill ${e.hidden ? "" : "ok"}`, textContent: tag }) : ""),
      actions);
    tr.classList.toggle("unplayed", e.hidden);
    return tr;
  }));
}
$("#list-filter").addEventListener("input", renderEntries);
async function saveEntry(entry) {
  try {
    await invoke("dm_save_entry", { entry });
    status(entry.hidden ? `${entry.name} hidden` : `${entry.name} saved`);
    await loadLists();
    return true;
  } catch (e) {
    return String(e);
  }
}
async function removeEntry(e) {
  try {
    await invoke("dm_delete_entry", { list: currentList, name: e.name });
    status(e.hidden ? `${e.name} shown again` : e.replaces ? `${e.name}: the downloaded entry is used again` : `${e.name} deleted`);
    await loadLists();
  } catch (err) { fail(err); }
}
function openEntry(e) {
  const info = listInfo();
  const d = $("#entry-dialog");
  $("#entry-title").textContent = e ? `Edit ${e.name}` : `Add to ${info.label}`;
  $("#e-name").value = e?.name ?? "";
  $("#e-name").readOnly = !!e;
  $("#e-host").value = e?.host ?? "";
  $("#e-port").value = e?.port ?? "";
  $("#e-password").value = e?.password ?? "";
  $("#e-modules").value = e?.modules ?? "";
  $("#e-port-wrap").hidden = !info.port;
  $("#e-password-wrap").hidden = !info.password;
  $("#e-modules-wrap").hidden = !info.modules;
  $("#entry-error").hidden = true;
  d.showModal();
}
$("#entry-add").addEventListener("click", () => openEntry(null));
$("#entry-save").addEventListener("click", async (ev) => {
  ev.preventDefault();
  const port = parseInt($("#e-port").value, 10);
  const r = await saveEntry({
    list: currentList,
    name: $("#e-name").value.trim(),
    host: $("#e-host").value.trim(),
    port: Number.isFinite(port) ? port : null,
    password: $("#e-password").value || null,
    modules: $("#e-modules").value.trim(),
    hidden: false,
  });
  if (r === true) $("#entry-dialog").close();
  else { $("#entry-error").textContent = r; $("#entry-error").hidden = false; }
});

// ------------------------------------------------------------- security log
async function loadSecurity() {
  try {
    const rows = await invoke("security_log", { limit: 1000 });
    $("#seclog-empty").hidden = rows.length > 0;
    $("#seclog tbody").replaceChildren(...rows.map((r) => el("tr", { className: /Failed|blocked|Suspended|refused/.test(r.event) ? "unplayed" : "" },
      el("td", { textContent: new Date(r.utcMs).toLocaleString() }), el("td", { textContent: r.level }), el("td", { textContent: r.event }),
      el("td", { textContent: r.address }), el("td", { textContent: r.device }), el("td", { textContent: r.detail }))));
  } catch (e) { fail(e); }
}

// --------------------------------------------------------------- settings
const SECRET = /password|apikey/i;
async function loadSettings() {
  try {
    const s = await invoke("dm_settings");
    $("#settings-path").textContent = s.path;
    $("#settings tbody").replaceChildren(...s.config.map(([k, v]) => settingRow(k, v)));
    $("#state tbody").replaceChildren(...s.state.map(([k, v]) => el("tr", {}, el("td", { textContent: k }), el("td", { className: "dm-value", textContent: v }))));
  } catch (e) { fail(e); }
}
function settingRow(key, value) {
  const secret = SECRET.test(key) && value !== '""';
  const shown = el("td", { className: "dm-value", textContent: secret ? "•••••• (hidden)" : value });
  const edit = el("button", { className: "btn small", type: "button", textContent: "Edit" });
  const tr = el("tr", {}, el("td", { textContent: key }), shown, el("td", { className: "row-actions" }, edit));
  edit.addEventListener("click", () => {
    const input = el("input", { value, spellcheck: false });
    const save = el("button", { className: "btn small primary", type: "button", textContent: "Save" });
    const cancel = el("button", { className: "btn small", type: "button", textContent: "Cancel" });
    shown.replaceChildren(input);
    tr.lastChild.replaceChildren(save, cancel);
    input.focus();
    const done = () => tr.replaceWith(settingRow(key, value));
    cancel.addEventListener("click", done);
    const commit = async () => {
      try {
        const out = await invoke("dm_set_setting", { key, value: input.value.trim() });
        if (!out.saved) { fail(out.errors.join(" ")); return; }
        let msg = `${key} saved`;
        if (out.reconnect.length) msg += `; ${out.reconnect.join(", ")} take${out.reconnect.length === 1 ? "s" : ""} effect when you reconnect`;
        if (out.warnings.length) msg += `. ${out.warnings.join(" ")}`;
        status(msg);
        loadSettings();
      } catch (e) { fail(e); }
    };
    save.addEventListener("click", commit);
    input.addEventListener("keydown", (e) => { if (e.key === "Enter") commit(); if (e.key === "Escape") done(); });
  });
  return tr;
}
$("#settings-export").addEventListener("click", async () => {
  try { const m = await invoke("dm_export_settings"); if (m) status(m); } catch (e) { fail(e); }
});
$("#settings-import").addEventListener("click", async () => {
  if (!(await askConfirm("Import settings", "Replace all of RedDV's settings, selections and your own list entries with those in a settings file?", "Choose file…"))) return;
  try { const m = await invoke("dm_import_settings"); if (m) { status(m); loadSettings(); } } catch (e) { fail(e); }
});

// Coming back to the window shows calls logged meanwhile (unless some are ticked).
window.addEventListener("focus", () => {
  if (!$("#tab-calls").hidden && ticked.size === 0 && !$("dialog[open]")) loadCalls(true);
});
loadCalls(true);
