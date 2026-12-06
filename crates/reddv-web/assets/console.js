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

/* RedDV remote console (docs/REMOTE-CONSOLE-UI.md, wire contract in
 * docs/REMOTE-API.md). One page for both levels: /listen/ watches and
 * hears, /control/ also changes the station and transmits. */
'use strict';
(function () {
  var $ = function (s, root) { return (root || document).querySelector(s); };
  var $$ = function (s, root) { return Array.prototype.slice.call((root || document).querySelectorAll(s)); };
  var body = document.body;

  // ------------------------------------------------------------ basics
  // The level is in the path; everything before it is the station's base path (behind a proxy).
  var level = /\/control(\/|$)/.test(location.pathname) ? 'control' : 'listen';
  var control = level === 'control';
  var base = location.pathname.replace(/\/(listen|control)(\/.*)?$/, '');
  var url = function (p) { return base + '/' + level + p; };
  var prefix = 'reddv:' + location.host + base + ':';
  function local(name, perLevel) {
    var k = prefix + (perLevel ? level + ':' : '') + name;
    return {
      get: function () { try { return localStorage.getItem(k) || ''; } catch (e) { return ''; } },
      set: function (v) { try { if (v) localStorage.setItem(k, v); else localStorage.removeItem(k); } catch (e) { /* private mode */ } },
    };
  }
  var deviceKey = local('deviceKey', true);
  var instanceStore = local('instanceId');
  var rememberedStore = local('remembered');
  var nameStore = local('clientName');
  var layoutStore = local('layout');
  var sectionStore = local('section', true);
  var tabStore = local('tab', true);
  var volumeStore = local('volume');
  var gainStore = local('micGain');
  var processingStore = local('deviceProcessing');
  var formatStore = local('format');
  // What this browser can do with Opus (WebCodecs): decode received audio, encode the microphone.
  var opusRx = false, opusMic = false, codec = 'pcm';
  var OPUS_MIC = { codec: 'opus', sampleRate: 16000, numberOfChannels: 1, bitrate: 24000, opus: { frameDuration: 20000 } };
  function wantCodecs() { return formatStore.get() !== 'pcm' && opusRx ? ['opus', 'pcm'] : ['pcm']; }

  var MODES = { DMR: 'DMR', DSTAR: 'D-STAR', FUSION: 'Fusion', NXDN: 'NXDN', P25: 'P25', M17: 'M17', ANALOG: 'Analogue' };
  var label = function (m) { return MODES[m] || m || ''; };

  body.classList.remove('level-listen', 'level-control');
  body.classList.add('level-' + level);
  document.title = 'RedDV · ' + level;

  function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text !== undefined) e.textContent = text; return e; }
  function setText(sel, t) { var e = typeof sel === 'string' ? $(sel) : sel; t = t == null ? '' : String(t); if (e && e.textContent !== t) e.textContent = t; }
  function focused(e) { return document.activeElement === e; }
  function json(r) { return r.json().catch(function () { return {}; }).then(function (b) { b._status = r.status; return b; }); }
  function post(p, b) { return fetch(url(p), { method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b || {}) }).then(json); }
  function fmt(s) { return Math.floor(s / 60) + ':' + ('0' + (s % 60)).slice(-2); }

  function screen(name) { body.dataset.screen = name; if (player) showPlay(); }  // player: set up further down
  var toastTimer = null;
  function toast(text, error) {
    var t = $('#toast');
    t.textContent = text; t.className = 'toast' + (error ? ' error' : ''); t.hidden = !text;
    clearTimeout(toastTimer); toastTimer = setTimeout(function () { t.hidden = true; }, error ? 7000 : 4000);
  }

  // An inline prompt: never a modal over the PTT button.
  function ask(text, opts) {
    opts = opts || {};
    return new Promise(function (resolve) {
      var p = $('#prompt'), input = $('#prompt-input');
      setText('#prompt-text', text);
      input.hidden = !opts.input; input.value = opts.value || ''; input.placeholder = opts.placeholder || '';
      setText('#prompt-ok', opts.ok || 'OK');
      p.hidden = false;
      if (opts.input) input.focus();
      function done(v) { p.hidden = true; $('#prompt-ok').onclick = $('#prompt-cancel').onclick = input.onkeydown = null; resolve(v); }
      $('#prompt-ok').onclick = function () { done(opts.input ? input.value.trim() : true); };
      $('#prompt-cancel').onclick = function () { done(null); };
      input.onkeydown = function (e) { if (e.key === 'Enter') $('#prompt-ok').click(); if (e.key === 'Escape') done(null); };
    });
  }

  // An invite link: keep its device key (and the Instance ID), then continue at the level's page.
  if (/\/invite$/.test(location.pathname)) {
    var k = /(?:^|[#&])k=([^&]+)/.exec(location.hash), id = /(?:^|[#&])id=(\d{8})/.exec(location.hash);
    if (k) deviceKey.set(decodeURIComponent(k[1]));
    if (id) instanceStore.set(id[1]);
    history.replaceState(null, '', url('/'));
  }

  // ------------------------------------------------------------ layout
  // Wide ≥ 1000 px, medium 640–999, phone < 640; the menu can force one.
  var layout = '';
  var section = sectionStore.get() || (control ? 'station' : 'heard');
  var wideTab = tabStore.get() || 'heard';
  if (!control && section === 'station') section = 'heard';
  if (!control) $('#p-tiles').dataset.section = 'heard';

  // A short screen (a phone on its side) keeps the phone layout and its bottom bar.
  function wantedLayout() {
    var pick = layoutStore.get() || 'auto', w = window.innerWidth, h = window.innerHeight;
    if (pick === 'wide') return 'wide';
    if (pick === 'phone') return 'phone';
    if (h < 480) return 'phone';
    return w >= 1000 ? 'wide' : w >= 640 ? 'medium' : 'phone';
  }
  function applyLayout() {
    // Never move the PTT button while it is held: wait for the release.
    if (keyed) { layoutPending = true; return; }
    layoutPending = false;
    var want = wantedLayout();
    if (want !== layout) {
      body.classList.remove('layout-wide', 'layout-medium', 'layout-phone');
      body.classList.add('layout-' + want);
      layout = want;
      var row = $('#bottom-row');
      if (want === 'phone') {
        if (control) { $('#bottom').prepend($('#hold')); row.append($('#reply'), $('#ptt')); }
        else row.append($('#play'));
      } else {
        $('#p-ptt').insertBefore($('#ptt'), $('#tx-note'));
        $('#p-ptt').insertBefore($('#reply'), $('#tx-note'));
        $('#p-ptt').insertBefore($('#hold'), $('#tx-note'));
        $('#top').insertBefore($('#play'), $('#conn'));
      }
    }
    $$('[data-section]').forEach(function (p) { if (p.tagName !== 'BUTTON') p.classList.toggle('in-section', p.dataset.section === section); });
    $$('.phone-tabs button').forEach(function (b) { b.setAttribute('aria-selected', String(b.dataset.section === section)); });
    $$('.tab').forEach(function (p) { p.classList.toggle('current', p.dataset.tab === wideTab); });
    $$('.wide-tabs button').forEach(function (b) { b.setAttribute('aria-selected', String(b.dataset.tab === wideTab)); });
    $$('#menu [data-layout]').forEach(function (b) { b.setAttribute('aria-checked', String(b.dataset.layout === (layoutStore.get() || 'auto'))); });
    if (welcome && !lostAt && !ended) connected();
    bottomHeight();
    tgMaybeFetch();
  }
  var layoutPending = false;
  function bottomHeight() {
    var h = layout === 'phone' && body.dataset.screen === 'console' ? $('#bottom').offsetHeight : 0;
    document.documentElement.style.setProperty('--bottom-h', h + 'px');
  }
  window.addEventListener('resize', applyLayout);
  if (window.ResizeObserver) new ResizeObserver(bottomHeight).observe($('#bottom'));
  $$('.phone-tabs button').forEach(function (b) { b.addEventListener('click', function () { section = b.dataset.section; sectionStore.set(section); applyLayout(); window.scrollTo(0, 0); }); });
  $$('.wide-tabs button').forEach(function (b) { b.addEventListener('click', function () { wideTab = b.dataset.tab; tabStore.set(wideTab); applyLayout(); }); });
  $('#station-line').addEventListener('click', function () { if (control) { section = 'station'; sectionStore.set(section); applyLayout(); } });

  // ------------------------------------------------------------ menu
  function closeMenu() { $('#menu').hidden = true; $('#menu-btn').setAttribute('aria-expanded', 'false'); }
  $('#menu-btn').addEventListener('click', function (e) {
    e.stopPropagation();
    var open = $('#menu').hidden;
    $('#menu').hidden = !open; $('#menu-btn').setAttribute('aria-expanded', String(open));
    $('#remember-btn').hidden = !!deviceKey.get() || body.dataset.screen !== 'console';
    $('#signout-btn').hidden = body.dataset.screen !== 'console';
  });
  $('#menu').addEventListener('click', function (e) { e.stopPropagation(); });
  document.addEventListener('click', closeMenu);
  $$('#menu [data-layout]').forEach(function (b) {
    b.addEventListener('click', function () { layoutStore.set(b.dataset.layout === 'auto' ? '' : b.dataset.layout); applyLayout(); });
  });
  var other = $('#other-level');
  other.textContent = control ? 'Listen only' : 'Control the station';
  other.href = base + '/' + (control ? 'listen' : 'control') + '/';
  // Control → Listen only: give control back first. Just leaving would hold
  // the station for this browser through the 60 s reconnect grace.
  other.addEventListener('click', function (e) {
    if (!control || body.dataset.screen !== 'console') return;
    e.preventDefault(); closeMenu(); release(); ended = leaving = true;
    var go = function () { location.href = other.href; };
    post('/api/release').then(go, go);
  });
  $$('#menu [data-update]').forEach(function (b) {
    b.addEventListener('click', function () { closeMenu(); command({ type: 'update', group: b.dataset.update }, function (r) { if (r.ok) toast('Update started at the station'); }); });
  });
  $('#signout-btn').addEventListener('click', function () {
    closeMenu(); release(); rememberedStore.set('');
    post('/api/logout').then(function () { endWith('Signed out', 'You signed out of this station.', true); });
  });
  $('#remember-btn').addEventListener('click', function () {
    closeMenu();
    ask('Ask the station to remember this device. Name it so the station knows which one it is:', { input: true, value: nameStore.get(), placeholder: 'e.g. Kitchen PC', ok: 'Ask' }).then(function (name) {
      if (!name) return;
      nameStore.set(name);
      post('/api/device/request', { name: name }).then(function (r) {
        if (!r.id) { toast(r.message || 'The request was refused.', true); return; }
        toast('Waiting for approval at the station…');
        var poll = setInterval(function () {
          fetch(url('/api/device/request/' + r.id), { credentials: 'same-origin' }).then(json).then(function (p) {
            if (p.state === 'pending') return;
            clearInterval(poll);
            if (p.state === 'approved') { deviceKey.set(p.deviceKey); toast('The station now remembers this device.'); }
            else toast(p.state === 'denied' ? 'The station declined.' : 'The request expired.', true);
          });
        }, 3000);
      });
    });
  });

  // ------------------------------------------------------------ connection
  var info = null, state = {}, sock = null, es = null, audioAbort = null, mode = '', bufferMs = 150, stationBuffer = 150;
  var retries = 0, ended = false, leaving = false, reqId = 0, pending = {}, welcome = null, lostAt = 0, graceS = 60, retryTimer = null;

  function conn(text, cls) { var c = $('#conn'); setText(c, text); c.className = 'chip ' + (cls || ''); }
  // The phone's top bar has room for the mode only.
  function connected() { conn(layout === 'phone' ? mode : mode + ' · ' + (codec === 'opus' ? 'Opus' : 'PCM') + ' · ' + bufferMs + ' ms', 'ok'); }

  function start() {
    ended = false;
    clearTimeout(retryTimer);
    if (!lostAt) conn('Connecting…');
    fetch(url('/api/info'), { credentials: 'same-origin' }).then(json).then(function (i) {
      if (i._status === 403) return endWith('Not allowed', i.message || 'This station does not allow connections from your address.', false);
      info = i;
      setText('#station', i.station || '');
      setText('#signin-station', (i.station || '') + (control ? ' · remote control' : ' · listening'));
      if (control && i.enabled === false) return endWith('Remote control is off', 'This station does not allow remote control. Listening may still be available.', true);
      // Already signed in? A ping to /send answers noSession (409) when signed in.
      return post('/send', { type: 'ping' }).then(function (r) {
        if (r.error === 'noSession') return connect();
        if (r.error === 'controlBusy') return endWith('In use', r.message, true);
        if (r.error === 'deviceRevoked') { deviceKey.set(''); return endWith('Not registered', r.message, false); }
        lostAt = 0;
        signIn(false);
      });
    }).catch(function () { retry(); });
  }

  function signIn(fromForm) {
    var a = info.auth || 'open';
    var b = { deviceKey: deviceKey.get() || null, clientName: nameStore.get() || null };
    // A remembered control sign-in (its cookie is HttpOnly, so we keep a note): no typing.
    if (!fromForm && control && rememberedStore.get()) {
      return post('/api/login', b).then(function (r) {
        if (r._status === 200) return loggedIn(r);
        rememberedStore.set('');
        if (r.error === 'controlBusy' || r.error === 'remoteBlocked') return loggedIn(r);
        signIn(false);
        if (r.error === 'rememberExpired') setText('#signin-msg', r.message);
      });
    }
    if (!fromForm && !control && (a === 'open' || a === 'devices')) return post('/api/login', b).then(loggedIn);
    if (!fromForm) {
      setText('#signin-title', control ? 'Sign in to control the station' : 'Sign in to listen');
      $('#instance-row').hidden = !control;
      $('#remember-row').hidden = !control;
      $('#name-row').hidden = !control || !!deviceKey.get();
      if (!$('#instance').value) $('#instance').value = info.instanceId || instanceStore.get();
      if (!$('#client-name').value) $('#client-name').value = nameStore.get();
      $('#pin-row').hidden = a.indexOf('pin') < 0;
      $('#password-row').hidden = a.indexOf('password') < 0;
      $('#totp-row').hidden = true;
      if (!$('#signin-msg').textContent) {
        setText('#signin-msg', control && a.indexOf('device') === 0 && !deviceKey.get() ? 'This station needs a registered device for control: open your invite link first, or use Menu › Remember this device on the listen page.'
          : control && info.pinHere === false ? 'Control by PIN alone is limited to private networks at this station.' : '');
      }
      screen('signin');
      conn('Not signed in');
      var first = ['#instance', '#pin', '#password', '#client-name'].map(function (s) { return $(s); }).filter(function (x) { return !x.closest('label').hidden && !x.value; })[0];
      if (first) first.focus();
      return;
    }
    b.pin = $('#pin').value || null; b.password = $('#password').value || null; b.totp = $('#totp').value.trim() || null;
    if (control) {
      b.instanceId = $('#instance').value.trim(); b.remember = $('#remember-me').checked;
      var n = $('#client-name').value.trim(); if (n) { nameStore.set(n); b.clientName = n; }
    }
    $('#signin-btn').disabled = true;
    return post('/api/login', b).then(loggedIn).finally(function () { $('#signin-btn').disabled = false; });
  }

  function loggedIn(r) {
    if (r._status === 200) {
      if (r.forgetDeviceKey) deviceKey.set('');   // a revoked device's key: signed in without it
      $('#pin').value = $('#password').value = $('#totp').value = '';
      setText('#signin-msg', '');
      if (control) { instanceStore.set($('#instance').value.trim() || instanceStore.get()); if (r.remembered) rememberedStore.set('1'); }
      connect();
      return;
    }
    if (r.error === 'totpRequired') { $('#totp-row').hidden = false; $('#totp').focus(); setText('#signin-msg', r.message); screen('signin'); return; }
    if (r.error === 'deviceRevoked') deviceKey.set('');
    if (r.error === 'controlBusy') return endWith('In use', r.message, true);
    if (r.error === 'remoteBlocked') return endWith('Remote control blocked', 'The station took control back and blocked remote control for a while.', true, r.retryAfterS);
    if (r._status === 401 || r._status === 423 || r._status === 429 || r.error === 'deviceRequired') { setText('#signin-msg', r.message); screen('signin'); return; }
    endWith(control ? 'Cannot control' : 'Cannot listen', r.message || 'The station refused the connection.', r._status !== 403);
  }
  $('#signin-form').addEventListener('submit', function (e) { e.preventDefault(); signIn(true); });

  function hello() { return { type: 'hello', api: 1, client: { name: 'RedDV console', version: '4', platform: 'browser' }, codecs: wantCodecs(), audio: playing }; }

  function connect() {
    var proto = location.protocol === 'https:' ? 'wss://' : 'ws://';
    var opened = false;
    try { sock = new WebSocket(proto + location.host + url('/ws')); } catch (e) { return httpMode(); }
    sock.binaryType = 'arraybuffer';
    sock.onopen = function () { opened = true; mode = 'WebSocket'; sock.send(JSON.stringify(hello())); };
    sock.onmessage = function (e) { if (typeof e.data === 'string') onMessage(JSON.parse(e.data)); else if (playing) player.push(e.data); };
    sock.onclose = function (e) {
      sock = null;
      release();
      if (ended) return;
      if (e.code >= 4000 && e.code < 4500 && e.code !== 4010) return; // the `ending` message said why
      if (!opened) return httpMode();      // no WebSocket through this path: fall back
      lost();
    };
  }

  // HTTP mode: an event stream, a streaming audio download and posted messages.
  function httpMode() {
    mode = 'HTTP mode';
    es = new EventSource(url('/events?api=1&codecs=' + wantCodecs().join(',') + '&audio=' + (playing ? 1 : 0)), { withCredentials: true });
    es.onopen = function () { if (playing) startAudioStream(); };
    es.onmessage = function (e) { onMessage(JSON.parse(e.data)); };
    es.onerror = function () { es.close(); es = null; stopAudioStream(); release(); if (!ended) lost(); };
  }
  function startAudioStream() {
    stopAudioStream();
    var ctl = new AbortController(); audioAbort = ctl;
    fetch(url('/audio'), { credentials: 'same-origin', signal: ctl.signal }).then(function (r) {
      var reader = r.body.getReader(), rest = new Uint8Array(0);
      function pump() {
        return reader.read().then(function (c) {
          if (c.done) return;
          var b = new Uint8Array(rest.length + c.value.length); b.set(rest); b.set(c.value, rest.length);
          var at = 0;
          while (b.length - at >= 2) {
            var n = (b[at] << 8) | b[at + 1];
            if (b.length - at - 2 < n) break;
            if (playing) player.push(b.slice(at + 2, at + 2 + n).buffer);
            at += 2 + n;
          }
          rest = b.slice(at);
          return pump();
        });
      }
      return pump();
    }).catch(function () {});
  }
  function stopAudioStream() { if (audioAbort) { audioAbort.abort(); audioAbort = null; } }

  // The link dropped (not ended): reconnect with backoff; the session waits out the grace period.
  function lost() {
    if (!lostAt) lostAt = Date.now();
    retry();
  }
  function retry() {
    retries++;
    var wait = Math.min(8, Math.pow(2, Math.min(retries - 1, 3)));
    retryTimer = setTimeout(function () { if (!ended) start(); }, wait * 1000);
  }
  setInterval(function () {
    if (!lostAt || ended) return;
    var left = Math.max(0, Math.round(graceS - (Date.now() - lostAt) / 1000));
    conn('Reconnecting… ' + left + ' s', 'warn');
  }, 500);

  function send(msg) {
    if (sock && sock.readyState === 1) { sock.send(JSON.stringify(msg)); return true; }
    if (es) { post('/send', msg); return true; }
    return false;
  }
  function request(msg, cb) { msg.id = ++reqId; if (cb) pending[msg.id] = cb; if (!send(msg) && cb) { delete pending[msg.id]; cb({ ok: false, message: 'Not connected.' }); } return msg.id; }
  function command(cmd, cb) {
    request({ type: 'command', command: cmd }, function (r) { if (!r.ok) toast(r.message || r.error, true); if (cb) cb(r); });
  }

  // `blockedS`: remote control is blocked at the station for this long; count it down.
  var blockTimer = null;
  function endWith(title, msg, canReconnect, blockedS) {
    ended = true; lostAt = 0;
    release();
    if (sock) { try { sock.close(); } catch (e) {} sock = null; }
    if (es) { es.close(); es = null; }
    stopAudioStream();
    setText('#ended-title', title); setText('#ended-msg', msg);
    $('#reconnect').hidden = !canReconnect;
    clearInterval(blockTimer); setText('#ended-countdown', '');
    if (blockedS > 0) {
      var until = Date.now() + blockedS * 1000;
      var tick = function () {
        var left = Math.max(0, Math.ceil((until - Date.now()) / 1000));
        $('#reconnect').disabled = left > 0;
        setText('#ended-countdown', left > 0 ? 'Blocked for ' + Math.floor(left / 60) + ':' + String(left % 60).padStart(2, '0') + ' more' : 'The block has ended: you can reconnect.');
        if (!left) clearInterval(blockTimer);
      };
      tick(); blockTimer = setInterval(tick, 1000);
    } else $('#reconnect').disabled = false;
    conn('Disconnected');
    screen('ended');
    bottomHeight();
  }
  $('#reconnect').addEventListener('click', function () { retries = 0; start(); });

  function onMessage(m) {
    switch (m.type) {
      case 'welcome':
        welcome = m; retries = 0; lostAt = 0;
        stationBuffer = bufferMs = m.bufferMs || 150; player.setBuffer(bufferMs);
        codec = m.codec === 'opus' ? 'opus' : 'pcm';
        setText('#format-note', codec === 'opus' ? 'Opus now' + (control ? (opusMic ? ', both ways.' : '; the microphone goes as PCM (this browser cannot encode Opus).') : '.') : (opusRx ? 'PCM now.' : 'PCM: this browser cannot decode Opus.'));
        graceS = (m.session && m.session.graceS) || 60;
        connected();
        screen('console');
        fillBuffers();
        applyLayout();
        break;
      case 'state': state = m.state || {}; render(); break;
      case 'patch': state = mergePatch(state, m.patch); render(); break;
      case 'calls': if (m.id === searchId) renderRows(m.rows || [], true); break;
      case 'result': { var cb = pending[m.id]; delete pending[m.id]; if (cb) cb(m); break; }
      case 'notice': toast(m.text, m.level === 'error'); break;
      case 'ending':
        release();
        if (m.reason === 'signedOut' || m.reason === 'maxLifetime') { rememberedStore.set(m.reason === 'signedOut' ? '' : rememberedStore.get()); ended = true; setText('#signin-msg', m.message); start(); return; }
        if (m.reason === 'stationStopping') { lostAt = Date.now(); return; }
        if (leaving) return;  // gave control back on the way to Listen only
        endWith(m.reason === 'idle' ? 'Signed out' : 'Session ended', m.message || '', ['deviceRevoked', 'deviceSuspended', 'badHello'].indexOf(m.reason) < 0, m.retryAfterS);
        break;
    }
  }

  function mergePatch(target, patch) {
    if (patch === null || typeof patch !== 'object' || Array.isArray(patch)) return patch;
    var t = (target && typeof target === 'object' && !Array.isArray(target)) ? Object.assign({}, target) : {};
    Object.keys(patch).forEach(function (k) { if (patch[k] === null) delete t[k]; else t[k] = mergePatch(t[k], patch[k]); });
    return t;
  }

  // ------------------------------------------------------------ rendering
  // `groups`: a heading per value (an <optgroup>), empty for none.
  function options(sel, values, labels, current, groups) {
    var key = JSON.stringify([values, labels, groups]);
    if (sel.dataset.key !== key) {
      sel.dataset.key = key;
      var out = [], group = null;
      values.forEach(function (v, i) {
        var o = el('option', '', (labels && labels[i]) || v); o.value = v;
        var g = (groups && groups[i]) || '';
        if (!g) { group = null; out.push(o); return; }
        if (!group || group.label !== g) { group = el('optgroup'); group.label = g; out.push(group); }
        group.appendChild(o);
      });
      sel.replaceChildren.apply(sel, out);
    }
    if (!focused(sel)) sel.value = current == null ? '' : current;
  }
  function seg(selector, attr, current, disabled) {
    $$(selector).forEach(function (b) { b.setAttribute('aria-checked', String(b.dataset[attr] === String(current))); b.disabled = !!disabled; });
  }

  // Where PTT transmits, in words.
  function destination(s) {
    var r = s.reply || {}, d = s.dmr || {}, l = s.link || {};
    if (r.replySession && r.holdLabel) return r.holdLabel;
    if (s.selectedMode === 'DMR') return 'TG ' + (d.callType === 'private' ? 'P' : '') + (d.dialText || '–') + (d.dialName ? ' ' + d.dialName : '') + (r.replySession ? '' : ' · TS' + d.txSlot);
    if (!s.selectedMode) return '';
    return label(s.selectedMode) + (l.reflector ? ' ' + l.reflector + (l.module ? ' ' + l.module : '') : '');
  }

  var lastUpdateFinished = null;
  function render() {
    var s = state;
    setText('#station', s.station || (info && info.station) || '');
    setText('#listeners', s.listeners ? 'Listening: ' + s.listeners : '');
    renderTiles(s);
    renderActivity(s);
    if (!searchQuery) renderRows((s.lastheard || []).slice().reverse(), false);
    if (control) { renderControls(s); renderPtt(s); renderAudio(s); }
    tgWatch(s);
    var u = s.update || {};
    // A finished batch moves the count on, even one too quick to be seen running.
    if (lastUpdateFinished != null && u.finished != null && u.finished !== lastUpdateFinished && !u.running && u.summary) toast('Update: ' + u.summary);
    if (u.finished != null) lastUpdateFinished = u.finished;
    $$('#menu [data-update]').forEach(function (b) { b.disabled = !!u.running; });
  }

  function renderTiles(s) {
    var box = $('#p-tiles'), mutes = (s.audio && s.audio.modeMute) || {};
    (s.tiles || []).forEach(function (t) {
      var tile = box.querySelector('[data-mode="' + t.mode + '"]');
      if (!tile) {
        tile = el('div', 'tile'); tile.dataset.mode = t.mode;
        var head = el('div', 'tile-head'); head.append(el('span', 'tile-name', label(t.mode)));
        if (control) {
          var sw = el('label', 'switch'), input = el('input'); input.type = 'checkbox'; input.setAttribute('aria-label', label(t.mode) + ' on or off');
          input.addEventListener('change', function () { command({ type: 'setProtocol', mode: t.mode, on: input.checked }); });
          sw.append(input, el('i')); head.append(sw);
        }
        tile.append(head);
        if (t.mode === 'DMR') tile.append(dmrTilePickers());
        tile.append(el('div', 'tile-status'), el('div', 'tile-last'));
        box.append(tile);
      }
      if (t.mode === 'DMR') renderDmrPickers(s);
      tile.dataset.state = t.state;
      tile.hidden = !control && !t.on;
      tile.classList.toggle('selected', s.selectedMode === t.mode && t.on);
      tile.classList.toggle('muted-mode', !!mutes[t.mode]);
      var inp = tile.querySelector('input');
      if (inp) { inp.checked = !!t.on; inp.disabled = !t.available && !t.on; }
      setText(tile.querySelector('.tile-status'), t.status);
      var last = tile.querySelector('.tile-last');
      if (last.dataset.v !== (t.lastCall || '')) { last.dataset.v = t.lastCall || ''; last.replaceChildren('Last ', el('b', '', t.lastCall || '–')); }
    });
  }

  // The DMR tile: the network (and server) DMR signs in to, chosen before
  // turning it on. While DMR is on, a change asks first in a
  // strip inside the tile, never a dialog over PTT. Listeners see the names.
  var dmrPending = null;
  function dmrTilePickers() {
    var box = el('div', 'tile-pickers');
    if (!control) { box.append(el('div', 'tile-net muted small')); return box; }
    var net = el('select'); net.id = 'c-dmr-network'; net.setAttribute('aria-label', 'DMR network');
    var srv = el('select'); srv.id = 'c-dmr-server'; srv.setAttribute('aria-label', 'DMR server');
    var nf = el('label', 'tile-field'); nf.append(el('span', '', 'Network'), net);
    var sf = el('label', 'tile-field'); sf.id = 'c-dmr-server-field'; sf.append(el('span', '', 'Server'), srv);
    var strip = el('div', 'inline-confirm'); strip.id = 'c-dmr-confirm'; strip.hidden = true; strip.setAttribute('role', 'alertdialog');
    var text = el('span'); text.id = 'c-dmr-confirm-text';
    var no = el('button', '', 'Cancel'), yes = el('button', 'danger', 'Change'); no.type = yes.type = 'button';
    var btns = el('span', 'btns'); btns.append(no, yes); strip.append(text, btns);
    box.append(nf, sf, strip);
    function ask(cmd, msg) {
      var p = (state.dmr || {}).picker || {};
      if (!p.on) { command(cmd); return; }
      dmrPending = cmd; setText(text, msg); strip.hidden = false;
    }
    net.addEventListener('change', function () {
      var p = (state.dmr || {}).picker || {}, v = net.value;
      var name = function (k) { var i = (p.networks || []).indexOf(k); return (p.labels || [])[i] || k; };
      var cmd = v.indexOf('OTHER:') === 0 ? { type: 'selectDmrNetwork', network: 'OTHER', other: v.slice(6) } : { type: 'selectDmrNetwork', network: v };
      ask(cmd, 'DMR is on: disconnect from ' + name(p.network) + ' and sign in to ' + name(v) + '?');
    });
    srv.addEventListener('change', function () {
      var p = (state.dmr || {}).picker || {};
      var cmd = { type: 'selectDmrServer', name: srv.value };
      if (!p.server) { command(cmd); return; }
      ask(cmd, 'DMR is on: disconnect from ' + p.server + ' and sign in to ' + srv.value + '?');
    });
    no.addEventListener('click', function () { dmrPending = null; strip.hidden = true; renderDmrPickers(state, true); });
    yes.addEventListener('click', function () { var c = dmrPending; dmrPending = null; strip.hidden = true; if (c) command(c); });
    return box;
  }
  function renderDmrPickers(s, force) {
    var p = (s.dmr || {}).picker;
    if (!p) return;
    if (!control) {
      var i = (p.networks || []).indexOf(p.network);
      setText($('#p-tiles .tile-net'), [(p.labels || [])[i] || '', p.showServer ? p.server : ''].filter(Boolean).join(' › '));
      return;
    }
    if (dmrPending && !force) return;
    options($('#c-dmr-network'), p.networks || [], p.labels, p.network, p.groups);
    $('#c-dmr-network').disabled = (p.networks || []).length < 2;
    $('#c-dmr-server-field').hidden = !p.showServer;
    if (p.showServer) {
      var names = p.server ? p.servers : [''].concat(p.servers || []);
      options($('#c-dmr-server'), names, names.map(function (n) { return n || 'Choose a server…'; }), p.server);
    }
    if (force) { $('#c-dmr-network').value = p.network; $('#c-dmr-server').value = p.server || ''; }
  }

  function renderActivity(s) {
    var a = s.activity || {}, c = s.caller || {}, d = s.dmr || {}, l = s.link || {};
    body.dataset.activity = a.state || 'listening';
    setText('#act-state', (a.state || 'listening').toUpperCase());
    stationTxLevel = a.txLevel || 0;
    setText('#ber', a.ber || '');
    $('#ber').title = a.berSource === 'hotspot' ? 'Reported by the sending hotspot' : a.berSource === 'frames' ? 'From the received voice frames' : '';
    setText('#rx-slot', a.rxSlot ? 'TS' + a.rxSlot : '');
    setText('#caller-call', c.call || '—');
    setText('#caller-name', c.name || '');
    setText('#caller-where', [c.city, c.country].filter(Boolean).join(', '));
    setText('#caller-info', [c.mode, c.destination, c.info, c.codec].filter(Boolean).join(' · '));
    var where = s.selectedMode === 'DMR' ? [d.networkLabel, (d.callType === 'private' ? 'ID ' : 'TG ') + (d.dialText || '–')] : [l.reflector ? l.reflector + (l.module ? ' ' + l.module : '') : ''];
    setText('#station-line', s.selectedMode ? [label(s.selectedMode)].concat(where).filter(Boolean).join(' · ') : ((s.status && s.status.text) || ''));
    // A station fault shows on its own red line while status.fault is true.
    var st = s.status || {};
    var fault = st.fault && s.selectedMode ? (st.text || '') : '';
    $('#station-fault').hidden = !fault;
    setText('#station-fault', fault);
  }

  function renderControls(s) {
    var dev = s.device || {}, l = s.link || {}, d = s.dmr || {};
    if (!confirmingOff) $('#c-device').checked = !!dev.on;
    setText('#device-label', dev.problem ? dev.label + ' · ' + dev.problem : (dev.label || ''));
    var modes = s.modes || [];
    options($('#c-mode'), modes.length ? modes : [''], modes.map(label), s.selectedMode || '');
    $('#c-mode').disabled = !s.modeSelectEnabled || !modes.length;
    var dmr = s.selectedMode === 'DMR';
    var fams = l.families || [];
    // DMR's network is in the DMR tile; its bar has only XLX/URF/VEX reflectors.
    $('#c-family-row').hidden = !l.visible || fams.length < 2;
    setText('#c-family-label', 'Type');
    options($('#c-family'), fams, l.familyLabels, l.family, l.familyGroups);
    $('#c-link-row').hidden = !l.visible || !l.showReflector;
    var analog = s.selectedMode === 'ANALOG';
    setText('#c-ref-label', analog ? (l.family === 'ASL' ? 'Node' : 'Server') : 'Reflector');
    $('#c-ref').inputMode = l.freeText ? 'numeric' : 'text';
    $('#c-ref').placeholder = l.freeText ? 'Node number, e.g. 2002' : '';
    $('#c-ref-info').hidden = !l.reflectorInfo;
    setText('#c-ref-info', l.reflectorInfo || '');
    combo.items = l.reflectors || [];
    combo.current = l.reflector || '';
    if (!focused($('#c-ref'))) $('#c-ref').value = combo.current;
    $('#c-mod-row').hidden = !(l.modules || []).length;
    options($('#c-mod'), l.modules || [], null, l.module);
    $('#c-link').disabled = $('#c-unlink').disabled = !l.canLink;
    // M17 destination: All / Parrot, or a callsign.
    $('#c-to-row').hidden = !l.visible || !l.to;
    if (l.to) {
      Array.prototype.forEach.call(document.querySelectorAll('#c-to-quick button'), function (b) { b.setAttribute('aria-checked', String(b.dataset.to === l.to)); });
      if (!focused($('#c-to'))) $('#c-to').value = l.to;
    }
    $('#c-dial-row').hidden = !dmr;
    $('#c-dial-name').hidden = !dmr;
    if (dmr) {
      if (!focused($('#c-dial'))) $('#c-dial').value = d.dialText || '';
      $('#c-dial').disabled = $('#c-dial-set').disabled = !d.dialEnabled;
      var last = (s.reply || {}).dialLast || '';
      $('#c-dial-last').disabled = !d.dialEnabled || !last;
      $('#c-dial-last').title = last ? 'Put ' + last + ' in the dial: the last call heard' + (d.dualSlot ? ', on its slot' : '') : 'No DMR call heard yet.';
      setText('#c-dial-label', d.callType === 'private' ? 'Private call ID' : 'Talkgroup');
      var hist = (d.dialHistory || []).join(',');
      if ($('#c-dial-list').dataset.key !== hist) {
        $('#c-dial-list').dataset.key = hist;
        $('#c-dial-list').replaceChildren.apply($('#c-dial-list'), (d.dialHistory || []).map(function (h) { var o = el('option'); o.value = h; return o; }));
      }
      seg('[data-calltype]', 'calltype', d.callType, !d.dialEnabled);
      seg('[data-txslot]', 'txslot', d.txSlot, !d.dualSlot);
      $('#c-txslot-row').title = d.dualSlot ? '' : 'One time slot: the hotspot is simplex (Setup › DMR › Duplex for two).';
      if (!focused($('#c-rxslots'))) $('#c-rxslots').value = d.rxSlots || 'both';
      setText('#c-dial-name', d.dialName ? (d.callType === 'private' ? 'ID ' : 'TG ') + d.dialText + ' · ' + d.dialName : '');
    }
  }

  function renderPtt(s) {
    var tx = s.tx || {}, r = s.reply || {};
    var on = !!tx.ptt;
    var replying = on && r.replySession;
    var b = $('#ptt');
    b.setAttribute('aria-pressed', String(on && !replying));
    var deaf = control ? deafHere() : '';
    b.disabled = !on && (!tx.pttEnabled || !!deaf) && !keyed;
    var dest = destination(s);
    if (on) {
      setText('#ptt-main', 'TX' + (tx.remainingS != null ? ' · ' + fmt(tx.remainingS) + ' left' : ''));
      setText('#ptt-sub', (tx.transmitting ? 'On air · ' : '') + dest);
    } else {
      setText('#ptt-main', 'PTT');
      setText('#ptt-sub', dest);
    }
    b.title = latched ? 'Transmitting: tap to release (or Space)' : 'Hold to talk, or tap to start and tap again to release (hold Space; Ctrl+Space stays on)';
    var rb = $('#reply');
    rb.disabled = !((r.enabled && !deaf) || replying);
    rb.setAttribute('aria-pressed', String(!!replying));
    setText(rb, replying ? 'Reply — release' : r.target ? 'Reply → ' + r.target : 'Reply');
    rb.title = r.target ? 'Transmit on ' + r.target + ', where the last call came in, and mute the other paths until the QSO goes quiet (hold Shift+Space; Ctrl+Shift+Space stays on)' : 'Nothing heard yet to reply to.';
    $('#hold').classList.toggle('off', !r.holding);
    $('#hold-reset').disabled = !r.holding;
    setText('#hold-text', r.holding ? 'Others muted ' + r.holdRemainingS + ' s' : '');
    $('#hold-text').title = r.holding ? (r.replySession ? 'Replying on ' : 'QSO on ') + r.holdLabel : '';
    setText('#tx-note', on ? '' : (tx.note || deaf || tx.warning || ''));
    // The station released PTT (time limit, refused): stop sending.
    if (!on && keyed && Date.now() - keyedAt > 1500) stopTx();
  }

  // Lastheard and call log search
  var searchQuery = '', searchId = 0, lastTop = '';
  function renderRows(rows, searched) {
    var s = state, hold = s.reply && s.reply.holdRoute;
    var key = JSON.stringify(rows) + JSON.stringify(hold) + JSON.stringify(s.modes) + JSON.stringify((s.audio || {}).modeMute);
    var tbody = $('#heard');
    if (tbody.dataset.key === key) return;
    tbody.dataset.key = key;
    $('#heard-empty').hidden = rows.length > 0;
    setText('#heard-empty', searched ? 'No calls match.' : 'No stations heard yet.');
    var mutes = (s.audio && s.audio.modeMute) || {};
    var top = rows[0] ? JSON.stringify(rows[0]) : '';
    var fresh = !searched && lastTop && top !== lastTop;
    if (!searched) lastTop = top;
    tbody.replaceChildren.apply(tbody, rows.map(function (r, i) {
      var tr = el('tr', r.played === false ? 'unplayed' : '');
      var sent = r.direction === 'tx';
      var time = r.time || (r.local || '').slice(5, 16);
      var slot = r.slot ? 'TS' + r.slot : '';
      tr.append(el('td', '', time), el('td', '', r.call + (sent ? ' (sent)' : '')), el('td', '', r.name || ''), el('td', '', label(r.mode) + (mutes[r.mode] ? ' · muted' : '')),
        el('td', 'col-dest', r.destination || r.path || ''), el('td', '', slot));
      var rc = el('td', 'col-reply control-only');
      if (control && r.route && (s.modes || []).indexOf(r.route.mode) >= 0) {
        var where = r.route.mode === 'DMR' ? (r.route.private ? 'ID ' : 'TG ') + r.route.tg : label(r.route.mode);
        var b = el('button', 'row-reply', '↩'); b.type = 'button';
        b.title = 'Reply on ' + where + ': PTT and Reply transmit there, and the other paths are muted until the QSO goes quiet';
        b.setAttribute('aria-label', 'Reply on ' + where);
        b.addEventListener('click', function () { request({ type: 'replyTo', route: r.route }, function (x) { if (!x.ok) toast(x.message, true); }); });
        rc.append(b);
      }
      tr.append(rc);
      if (hold && r.route && sameRoute(r.route, hold)) tr.classList.add('holding');
      if (fresh && i === 0) tr.classList.add('fresh');
      return tr;
    }));
  }
  function sameRoute(a, b) { return !!a && !!b && a.mode === b.mode && (a.mode !== 'DMR' || (a.tg === b.tg && a.private === b.private)); }
  var searchTimer = null;
  $('#search').addEventListener('input', function () {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(function () {
      searchQuery = $('#search').value.trim();
      if (!searchQuery) { $('#heard').dataset.key = ''; render(); return; }
      searchId = ++reqId; send({ type: 'searchCalls', id: searchId, query: searchQuery });
    }, 250);
  });
  $('#search').addEventListener('keydown', function (e) { if (e.key === 'Escape') { $('#search').value = ''; $('#search').dispatchEvent(new Event('input')); } });

  // ------------------------------------------------------------ Talkgroups panel
  // Built by the station for whichever DMR network is in use:
  // fetched when the panel shows, on Refresh, after a change and when the
  // network changes while it shows; never on a timer (TGIF forbids polling).
  var tgPanel = null, tgNet = null, tgShown = false, tgBusy = false, tgPending = null;
  var KIND = { static: 'Static', dynamic: 'Dynamic', timed: 'Timed', autoStatic: 'Auto-static' };
  function tgVisible() { var p = $('#p-talkgroups'); return !!p && p.offsetParent !== null; }
  function tgMaybeFetch() {
    var v = tgVisible();
    if (v && !tgShown) tgRequest({ type: 'tgRefresh' });
    tgShown = v;
  }
  function tgWatch(s) {
    var n = ((s.dmr || {}).picker || {}).network || '';
    if (tgNet !== null && n !== tgNet && tgVisible()) tgRequest({ type: 'tgRefresh' });
    tgNet = n;
    if (!tgShown) tgMaybeFetch();
  }
  function tgRequest(cmd, doing, done) {
    if (tgBusy) return;
    tgBusy = true; $('#tg-refresh').disabled = true;
    setText('#tg-msg', doing || 'Checking…');
    request({ type: 'command', command: cmd }, function (r) {
      tgBusy = false; $('#tg-refresh').disabled = false;
      if (!r.ok) { setText('#tg-msg', r.message || r.error); $('#tg-msg').className = 'small error'; return; }
      var t = r.talkgroups || {};
      drawTalkgroups(t.panel || {});
      $('#tg-msg').className = 'muted small';
      setText('#tg-msg', (t.message ? t.message + ' · ' : '') + 'Updated ' + (t.panel || {}).updated);
      if (done) done();
    });
  }
  function tgSlot() { var p = tgPanel || {}; return Number($('#tg-slot').value) || (p.slots || [2]).slice(-1)[0]; }
  function tgAsk(text, okLabel, cmd, doing) {
    if (!text) { tgRequest(cmd, doing); return; }
    tgPending = [cmd, doing]; setText('#tg-confirm-text', text); setText('#tg-confirm-yes', okLabel); $('#tg-confirm').hidden = false;
  }
  function drawTalkgroups(p) {
    tgPanel = p;
    var slots = p.slots || [], rows = p.rows || [];
    setText('#tg-title', p.title || 'Talkgroups');
    setText('#tg-info', p.info || '');
    $('#tg-note').hidden = !p.note; setText('#tg-note', p.note || '');
    $('#tg-error').hidden = !p.error; setText('#tg-error', p.error || '');
    $('#tg-tools').hidden = !control || !p.canAdd;
    $('#tg-slot-field').hidden = slots.length < 2;
    $('#tg-simplex').hidden = slots.length > 1 || !p.simplex;
    options($('#tg-slot'), slots.map(String), slots.map(function (n) { return 'TS' + n; }), $('#tg-slot').value || String(slots[slots.length - 1] || ''));
    $('#tg-limit').hidden = !p.limit;
    setText('#tg-limit', p.limit ? 'Static talkgroups: ' + slots.map(function (n) {
      return rows.filter(function (r) { return r.slot === n && r.kind === 'static'; }).length + ' of ' + p.limit + ' on TS' + n;
    }).join(', ') + '.' : '');
    var list = (p.source === 'api' || p.source === 'options') && !(p.error && !rows.length);
    $('#tg-table').hidden = !list || !rows.length;
    $('#tg-empty').hidden = !list || rows.length > 0;
    $('#tg-rows').replaceChildren.apply($('#tg-rows'), rows.map(function (r) {
      var tr = el('tr'), td = el('td', 'control-only');
      if (control && r.remove) {
        var b = el('button', 'small-btn', 'Remove'); b.type = 'button'; b.title = r.removeTitle || '';
        b.addEventListener('click', function () {
          if (r.remove.type === 'tgDropAll') tgAsk(r.removeTitle + '?', 'Disconnect', r.remove, 'Dropping dynamic talkgroups…');
          else tgRequest(r.remove, 'Removing TG ' + r.talkgroup + '…');
        });
        td.append(b);
      }
      tr.append(el('td', '', String(r.talkgroup)), el('td', '', r.name || ''), el('td', '', KIND[r.kind] || r.kind), el('td', '', 'TS' + r.slot), td);
      return tr;
    }));
    $('#tg-keyed').hidden = !p.lastKeyed; setText('#tg-keyed', p.lastKeyed || '');
    $('#tg-actions').replaceChildren.apply($('#tg-actions'), control ? (p.actions || []).map(function (a) {
      var b = el('button', a.transmits ? 'warn' : '', a.label); b.type = 'button'; b.title = a.title || ''; b.disabled = !a.enabled;
      b.addEventListener('click', function () {
        tgAsk(a.confirm, a.transmits ? 'Transmit' : 'OK', { type: a.id === 'dropAll' ? 'tgDropAll' : 'tgStopCall', slot: tgSlot() }, a.label + '…');
      });
      return b;
    }) : []);
    tgInputNote();
  }
  function tgInputNote() {
    var p = tgPanel || {}, tg = Number($('#tg-input').value.replace(/\D/g, '')), prot = p.protected || [];
    var full = p.limit && (p.rows || []).filter(function (r) { return r.slot === tgSlot() && r.kind === 'static'; }).length >= p.limit;
    setText('#tg-input-note', tg && prot.indexOf(tg) >= 0 ? (p.networkLabel || '') + ' does not allow TG ' + tg + ' as a static.' : full ? 'The limit of ' + p.limit + ' static talkgroups on TS' + tgSlot() + ' is reached.' : '');
    $('#tg-link').disabled = !tg || !p.canAdd || prot.indexOf(tg) >= 0 || !!full;
  }
  $('#tg-refresh').addEventListener('click', function () { tgRequest({ type: 'tgRefresh' }); });
  $('#tg-input').addEventListener('input', function (e) { e.target.value = e.target.value.replace(/\D/g, ''); tgInputNote(); });
  $('#tg-slot').addEventListener('change', tgInputNote);
  $('#tg-link').addEventListener('click', function () {
    var tg = Number($('#tg-input').value);
    if (tg) tgRequest({ type: 'tgLink', talkgroup: tg, slot: tgSlot() }, 'Adding TG ' + tg + '…', function () { $('#tg-input').value = ''; tgInputNote(); });
  });
  $('#tg-confirm-no').addEventListener('click', function () { tgPending = null; $('#tg-confirm').hidden = true; });
  $('#tg-confirm-yes').addEventListener('click', function () {
    var p = tgPending; tgPending = null; $('#tg-confirm').hidden = true;
    if (p) tgRequest(p[0], p[1]);
  });

  function renderAudio(s) {
    var a = s.audio || {};
    seg('[data-noise]', 'noise', a.noiseLevel || 'off');
    var mm = a.modeMute || {}, keys = Object.keys(mm), box = $('#mutes');
    if (box.dataset.key !== keys.join(',')) {
      box.dataset.key = keys.join(',');
      box.replaceChildren.apply(box, keys.map(function (m) {
        var lab = el('label'), i = el('input'); i.type = 'checkbox'; i.dataset.mode = m;
        i.addEventListener('change', function () { command({ type: 'setModeMute', mode: m, on: i.checked }); });
        lab.append(i, label(m)); return lab;
      }));
    }
    $$('input', box).forEach(function (i) { i.checked = !!mm[i.dataset.mode]; });
  }

  // ------------------------------------------------------------ controls
  $('#c-mode').addEventListener('change', function (e) { command({ type: 'selectMode', mode: e.target.value }); });
  $('#c-family').addEventListener('change', function (e) {
    var f = e.target.value, m = state.selectedMode;
    if (m === 'DSTAR') command({ type: 'selectDStarFamily', family: f });
    else if (m === 'FUSION') command({ type: 'selectFusionFamily', family: f });
    else command({ type: 'selectModeFamily', family: f });
  });
  // Reflector picker, as on the desktop: opening it shows the whole list (the
  // current reflector highlighted and scrolled into view); typing filters it,
  // names that start with the typed text first. A name that is not in the list
  // can still be typed.
  var combo = { input: $('#c-ref'), menu: $('#c-ref-menu'), list: $('#c-ref-options'), items: [], current: '', shown: [], active: -1 };
  function comboOpen(filter) {
    var q = filter.trim().toLowerCase(), all = combo.items;
    combo.shown = q
      ? all.filter(function (n) { return n.toLowerCase().indexOf(q) === 0; })
          .concat(all.filter(function (n) { var x = n.toLowerCase(); return x.indexOf(q) > 0; }))
      : all;
    combo.list.replaceChildren.apply(combo.list, combo.shown.map(function (n, i) {
      var li = el('li', n === combo.current ? 'current' : '', n);
      li.setAttribute('role', 'option');
      li.dataset.i = i;
      return li;
    }));
    setText('#c-ref-count', q
      ? combo.shown.length + ' of ' + all.length + ' match "' + filter.trim() + '"'
      : all.length + ' reflector' + (all.length === 1 ? '' : 's') + ' · type to filter');
    combo.menu.hidden = false;
    combo.input.setAttribute('aria-expanded', 'true');
    comboActivate(q ? (combo.shown.length ? 0 : -1) : combo.shown.indexOf(combo.current), true);
  }
  function comboClose() {
    combo.menu.hidden = true;
    combo.input.setAttribute('aria-expanded', 'false');
    combo.active = -1;
  }
  function comboActivate(i, center) {
    Array.prototype.forEach.call(combo.list.querySelectorAll('li.active'), function (n) { n.classList.remove('active'); });
    combo.active = i;
    var li = combo.list.children[i];
    if (!li) return;
    li.classList.add('active');
    if (center) combo.list.scrollTop = li.offsetTop - combo.list.clientHeight / 2 + li.offsetHeight / 2;
    else li.scrollIntoView({ block: 'nearest' });
  }
  function comboChoose(name) {
    var v = (state.selectedMode === 'DSTAR' ? name.toUpperCase() : name).trim();
    comboClose();
    combo.input.value = v || combo.current;
    if (v && v !== combo.current) command({ type: 'selectReflector', name: v });
  }
  combo.input.addEventListener('focus', function () { combo.input.select(); comboOpen(''); });
  combo.input.addEventListener('click', function () { if (combo.menu.hidden) comboOpen(''); });
  combo.input.addEventListener('input', function () { comboOpen(combo.input.value); });
  combo.input.addEventListener('keydown', function (e) {
    var open = !combo.menu.hidden, n = combo.shown.length;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open) return comboOpen('');
      if (n) comboActivate(Math.max(0, Math.min(n - 1, combo.active + (e.key === 'ArrowDown' ? 1 : -1))));
    } else if (e.key === 'PageDown' || e.key === 'PageUp') {
      e.preventDefault();
      if (open && n) comboActivate(Math.max(0, Math.min(n - 1, combo.active + (e.key === 'PageDown' ? 10 : -10))));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      comboChoose(open && combo.active >= 0 ? combo.shown[combo.active] : combo.input.value);
      combo.input.blur();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      comboClose();
      combo.input.value = combo.current;
      combo.input.blur();
    }
  });
  combo.input.addEventListener('blur', function () {
    if (combo.menu.hidden) return;
    // Typed but not chosen: take the typed name, as the plain field did.
    var v = combo.input.value.trim();
    if (v && v !== combo.current) comboChoose(v);
    else { comboClose(); combo.input.value = combo.current; }
  });
  // mousedown, so the choice lands before the field loses focus.
  combo.list.addEventListener('mousedown', function (e) {
    var li = e.target.closest('li');
    if (!li) return;
    e.preventDefault();
    comboChoose(combo.shown[+li.dataset.i]);
    combo.input.blur();
  });
  $('#c-ref-toggle').addEventListener('mousedown', function (e) {
    e.preventDefault();
    if (combo.menu.hidden) { combo.input.focus(); comboOpen(''); } else { comboClose(); combo.input.blur(); }
  });
  $('#c-mod').addEventListener('change', function (e) { command({ type: 'selectModule', module: e.target.value }); });
  $('#c-link').addEventListener('click', function () { command({ type: 'link' }); });
  $('#c-unlink').addEventListener('click', function () { command({ type: 'unlink' }); });
  Array.prototype.forEach.call(document.querySelectorAll('#c-to-quick button'), function (b) {
    b.addEventListener('click', function () { command({ type: 'setM17Destination', to: b.dataset.to }); });
  });
  $('#c-to').addEventListener('change', function (e) { command({ type: 'setM17Destination', to: e.target.value }); });
  $('#c-to').addEventListener('keydown', function (e) { if (e.key === 'Enter') e.target.blur(); });
  function setDial() {
    var v = $('#c-dial').value.replace(/\D/g, '');
    if (v && v !== (state.dmr || {}).dialText) command({ type: 'setDial', text: v });
    $('#c-dial').blur();
  }
  $('#c-dial-set').addEventListener('click', setDial);
  $('#c-dial-last').addEventListener('click', function () { command({ type: 'dialLastHeard' }); });
  $('#c-dial').addEventListener('keydown', function (e) { if (e.key === 'Enter') setDial(); });
  $('#c-dial').addEventListener('input', function (e) { e.target.value = e.target.value.replace(/\D/g, ''); });
  $('#c-dial').addEventListener('change', setDial);
  $$('[data-calltype]').forEach(function (b) { b.addEventListener('click', function () { command({ type: 'setCallType', callType: b.dataset.calltype }); }); });
  $$('[data-txslot]').forEach(function (b) { b.addEventListener('click', function () { command({ type: 'setTxSlot', slot: Number(b.dataset.txslot) }); }); });
  $('#c-rxslots').addEventListener('change', function (e) { command({ type: 'setRxSlots', slots: e.target.value }); });
  $('#hold-reset').addEventListener('click', function () { command({ type: 'resetQso' }); });
  $$('[data-noise]').forEach(function (b) { b.addEventListener('click', function () { command({ type: 'setNoiseLevel', level: b.dataset.noise }); }); });

  // Device off asks first (inline, never over the PTT button).
  var confirmingOff = false;
  $('#c-device').addEventListener('change', function (e) {
    if (e.target.checked) { command({ type: 'setSerial', on: true }); return; }
    e.target.checked = true; confirmingOff = true; $('#confirm-off').hidden = false;
  });
  $('#confirm-off-no').addEventListener('click', function () { confirmingOff = false; $('#confirm-off').hidden = true; });
  $('#confirm-off-yes').addEventListener('click', function () {
    confirmingOff = false; $('#confirm-off').hidden = true;
    command({ type: 'setSerial', on: false });
  });

  // ------------------------------------------------------------ PTT and Reply
  // Hold to talk, or a quick tap to start and another tap to stop. Keying
  // sends a heartbeat every 250 ms (300 in HTTP mode) and streams the
  // microphone; letting go, the finger leaving the button, a cancelled
  // touch, the page going to the background or losing focus all release.
  var TAP_MS = 300;
  var keyed = false, keyedKind = '', keyedAt = 0, latched = false, pressAt = 0, heartbeat = null, micFlush = null;

  function key(kind) {
    if (keyed) return;
    // This device cannot hear the station: no transmit.
    var deaf = deafHere();
    if (deaf) { toast(deaf, true); render(); return; }
    keyed = true; keyedKind = kind; keyedAt = Date.now(); latched = false;
    openMic();
    heartbeat = setInterval(function () { send({ type: 'heartbeat' }); }, mode === 'HTTP mode' ? 300 : 250);
    // HTTP mode posts the microphone every 150 ms (REMOTE-API.md section 7).
    if (mode === 'HTTP mode') micFlush = setInterval(flushMic, 150);
    request(kind === 'reply' ? { type: 'reply', on: true } : { type: 'ptt', on: true }, function (r) {
      if (!r.ok) { toast(r.message || r.error, true); stopTx(); }
    });
    render();
  }
  function stopTx() {
    if (!keyed) return;
    keyed = false; latched = false;
    clearInterval(heartbeat); heartbeat = null;
    clearInterval(micFlush); micFlush = null;
    flushMic(); micBatch = [];
    closeMicLater();
    if (layoutPending) applyLayout();
    render();
  }
  function release() {
    if (!keyed) return;
    var kind = keyedKind;
    stopTx();
    send(kind === 'reply' ? { type: 'reply', id: ++reqId, on: false } : { type: 'ptt', id: ++reqId, on: false });
  }
  function pressable(btn, kind) {
    var down = false;
    btn.addEventListener('pointerdown', function (e) {
      if (e.button !== 0 || btn.disabled) return;
      e.preventDefault();
      if (keyed) { release(); down = false; return; }  // a tap releases
      down = true; pressAt = Date.now();
      key(kind);
    });
    function up(e) {
      if (!down) return;
      down = false;
      // A quick tap keeps transmitting until the next tap; a hold ends here.
      if (e.type === 'pointerup' && Date.now() - pressAt < TAP_MS && keyed) { latched = true; render(); return; }
      release();
    }
    btn.addEventListener('pointerup', up);
    btn.addEventListener('pointercancel', up);
    btn.addEventListener('pointerleave', up);
    // Touch pointers stay captured by the button they started on, so no
    // pointerleave comes when the finger slides off: check each move instead.
    btn.addEventListener('pointermove', function (e) {
      if (!down) return;
      var r = btn.getBoundingClientRect();
      if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) up(e);
    });
    btn.addEventListener('contextmenu', function (e) { e.preventDefault(); });
    btn.addEventListener('click', function (e) { e.preventDefault(); });
    // Keyboard: Enter toggles.
    btn.addEventListener('keydown', function (e) { if (e.key === 'Enter') { e.preventDefault(); if (keyed) release(); else { key(kind); latched = true; } } });
  }
  pressable($('#ptt'), 'ptt');
  pressable($('#reply'), 'reply');
  // Space holds PTT, Shift+Space holds Reply; with Ctrl they latch like a
  // quick tap (stay on). While transmitting, Space or Ctrl+Space releases.
  // Not while typing.
  document.addEventListener('keydown', function (e) {
    if (e.code !== 'Space' || e.repeat || !control || body.dataset.screen !== 'console') return;
    if (e.target.closest('input, select, textarea, button, a')) return;
    e.preventDefault();
    if (keyed) { release(); return; }
    var kind = e.shiftKey ? 'reply' : 'ptt';
    if ($('#' + kind).disabled) return;
    key(kind);
    if (e.ctrlKey) { latched = true; render(); } else spaceHeld = true;
  });
  var spaceHeld = false;
  document.addEventListener('keyup', function (e) { if (e.code === 'Space' && spaceHeld) { spaceHeld = false; release(); } });
  document.addEventListener('visibilitychange', function () { if (document.hidden) release(); });
  window.addEventListener('blur', release);
  window.addEventListener('pagehide', release);

  // ------------------------------------------------------------ microphone
  // 16 kHz PCM, 20 ms frames (320 samples), streamed only while keyed.
  var mic = null, micSeq = 0, micBatch = [], micClose = null, micMeter = new RedLevelMeter();
  var micGain = Number(gainStore.get() || 0);
  $('#mic-gain').value = micGain; setText('#mic-gain-v', (micGain > 0 ? '+' : '') + micGain + ' dB');
  $('#mic-gain').addEventListener('input', function (e) { micGain = Number(e.target.value); gainStore.set(String(micGain)); setText('#mic-gain-v', (micGain > 0 ? '+' : '') + micGain + ' dB'); });
  $('#device-processing').checked = processingStore.get() === '1';
  $('#device-processing').addEventListener('change', function (e) { processingStore.set(e.target.checked ? '1' : ''); if (!keyed) closeMic(); });

  function openMic() {
    clearTimeout(micClose);
    if (mic || !navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      if (!navigator.mediaDevices) toast('No microphone here: browsers allow it only on HTTPS pages.', true);
      return;
    }
    var proc = processingStore.get() === '1';
    mic = { opening: true };
    navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: proc, noiseSuppression: proc, autoGainControl: proc } }).then(function (stream) {
      var Ctx = window.AudioContext || window.webkitAudioContext;
      var ctx = new Ctx({ sampleRate: 16000 });
      var src = ctx.createMediaStreamSource(stream);
      var node = ctx.createScriptProcessor(1024, 1, 1);
      var acc = new Float32Array(320), n = 0, step = ctx.sampleRate / 16000, pos = 0;
      node.onaudioprocess = function (ev) {
        if (!keyed) { pos = 0; n = 0; return; }
        var x = ev.inputBuffer.getChannelData(0), g = Math.pow(10, micGain / 20);
        for (; pos < x.length; pos += step) {
          var v = Math.max(-1, Math.min(1, x[Math.floor(pos)] * g));
          acc[n++] = v;
          if (n === 320) { micMeter.push(RedLevelMeter.rmsDb(acc), performance.now() / 1000); sendMic(acc); n = 0; }
        }
        pos -= x.length;
      };
      src.connect(node); node.connect(ctx.destination);
      mic = { ctx: ctx, stream: stream };
      if (!keyed) closeMicLater();
    }).catch(function (e) {
      mic = null;
      toast('Microphone: ' + (e.message || e.name) + (location.protocol !== 'https:' ? ' (browsers allow the microphone on HTTPS pages only)' : ''), true);
    });
  }
  function closeMic() {
    if (mic && mic.stream) { mic.stream.getTracks().forEach(function (t) { t.stop(); }); mic.ctx.close(); }
    if (mic && !mic.opening) mic = null;
    if (micEnc) { try { micEnc.close(); } catch (e) { /* closed */ } micEnc = null; }
  }
  // The microphone in Opus (WebCodecs) when the session is on Opus and the browser can encode it.
  var micEnc = null, micTs = 0;
  function opusEncoder() {
    if (micEnc && micEnc.state === 'configured') return micEnc;
    micEnc = new AudioEncoder({
      output: function (chunk) {
        // Encoded after the release: not sent, and no sequence number used up.
        if (!keyed) return;
        var f = new Uint8Array(4 + chunk.byteLength);
        var s = micSeq++ & 0xffff;
        f[0] = 2; f[1] = 1; f[2] = s >> 8; f[3] = s & 255;
        chunk.copyTo(f.subarray(4));
        sendFrame(f);
      },
      error: function (e) { micEnc = null; opusMic = false; toast('Opus microphone failed (' + e.message + '): using PCM.', true); },
    });
    micEnc.configure(OPUS_MIC);
    return micEnc;
  }
  // Kept open for a minute after a transmission so the next one starts at once.
  function closeMicLater() { clearTimeout(micClose); micClose = setTimeout(function () { if (!keyed) closeMic(); }, 60000); }
  function sendMic(samples) {
    if (codec === 'opus' && opusMic) {
      try {
        var data = new AudioData({ format: 'f32', sampleRate: 16000, numberOfFrames: 320, numberOfChannels: 1, timestamp: micTs, data: samples.slice() });
        micTs += 20000;
        opusEncoder().encode(data);
        data.close();
        return;
      } catch (e) { opusMic = false; }
    }
    var f = new ArrayBuffer(4 + 640), v = new DataView(f);
    v.setUint8(0, 2); v.setUint8(1, 0); v.setUint16(2, micSeq++ & 0xffff);
    for (var i = 0; i < 320; i++) v.setInt16(4 + i * 2, Math.round(samples[i] * 32767), true);
    sendFrame(new Uint8Array(f));
  }
  function sendFrame(f) {
    if (!keyed) return;
    if (sock && sock.readyState === 1) sock.send(f);
    else if (es) micBatch.push(f);
  }
  function flushMic() {
    if (!micBatch.length || !es) { micBatch = []; return; }
    var total = micBatch.reduce(function (t, f) { return t + 2 + f.length; }, 0), out = new Uint8Array(total), at = 0;
    micBatch.forEach(function (f) { out[at] = f.length >> 8; out[at + 1] = f.length & 255; out.set(f, at + 2); at += 2 + f.length; });
    micBatch = [];
    fetch(url('/mic'), { method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/octet-stream' }, body: out }).catch(function () {});
  }
  // The meters, redrawn every 50 ms (RedLevelMeter in player.js: RMS dBFS,
  // VU-like fall-back). RX: the audio as it plays here. TX: while this device
  // transmits, its microphone (as sent, after the gain); otherwise the
  // station's TX level. The Audio section's microphone level is the same
  // meter, while keyed.
  var stationTxLevel = 0;
  setInterval(function () {
    var t = performance.now() / 1000;
    if (!keyed) micMeter.reset();
    var micPct = keyed ? Math.round(micMeter.position(t) * 100) : 0;
    $('#rx-bar').style.width = Math.round((player ? player.meterPosition() : 0) * 100) + '%';
    $('#tx-bar').style.width = (keyed ? micPct : stationTxLevel) + '%';
    $('#mic-bar').style.width = micPct + '%';
  }, 50);

  // ------------------------------------------------------------ playback
  // The station's audio plays whenever the page is open. Browsers only start
  // sound after a click, tap or key press on the page, so any of those
  // unlocks it (signing in counts); until then the sound button asks for a tap.
  // The button turns this device's sound off and on (and stops the audio
  // stream while off).
  var player = new RedPlayer(), playing = true, muteHere = false;
  // The controlling device talks through the station: never play its own transmission back.
  player.skipOwnTx = control;
  var volume = Number(volumeStore.get() || 80);
  $('#volume').value = volume; player.setVolume(volume / 100);
  function audioLocked() { return playing && (!player.ctx || player.ctx.state !== 'running'); }
  function showPlay() {
    var locked = audioLocked();
    $('#play').classList.toggle('needs-tap', locked);
    $('#play').setAttribute('aria-pressed', String(playing && !locked));
    setText('#play-label', locked ? 'Tap for sound' : playing ? 'Sound on' : 'Sound off');
    $('#play').title = locked ? 'Your browser starts sound after a tap or click on the page' : playing ? 'Turn the station audio off on this device' : 'Turn the station audio on on this device';
    // The whole console is covered until sound starts, so nothing is pressed by mistake meanwhile.
    $('#tap-overlay').hidden = !(locked && body.dataset.screen === 'console');
  }
  function startPlayer() {
    var fresh = !player.ctx;
    player.enable(); player.setBuffer(bufferMs); player.setVolume(muteHere ? 0 : volume / 100);
    if (fresh && player.ctx) player.ctx.onstatechange = showPlay;
    showPlay();
  }
  function setPlaying(on) {
    playing = on;
    if (on) startPlayer(); else player.disable();
    showPlay();
    deafChanged();
    send({ type: 'audio', on: on });
    if (es) { if (on) startAudioStream(); else stopAudioStream(); }
  }
  function unlockAudio() { if (playing) startPlayer(); }
  ['pointerdown', 'keydown', 'touchend'].forEach(function (ev) { document.addEventListener(ev, unlockAudio, true); });
  $('#tap-overlay').addEventListener('click', function (e) { e.preventDefault(); e.stopPropagation(); startPlayer(); });
  $('#play').addEventListener('click', function () {
    if (audioLocked()) { startPlayer(); return; }   // the tap itself unlocks the sound
    setPlaying(!playing);
  });
  startPlayer();
  $('#volume').addEventListener('input', function (e) { volume = Number(e.target.value); volumeStore.set(String(volume)); if (!muteHere) player.setVolume(volume / 100); deafChanged(); });
  $('#mute-here').addEventListener('change', function (e) { muteHere = e.target.checked; player.setVolume(muteHere ? 0 : volume / 100); deafChanged(); });

  // If this device cannot hear the station (Mute, Sound off, volume at 0),
  // it cannot transmit: you would not hear whether the channel is in use
  // (the same reason as a muted mode at the station).
  function deafHere() {
    var why = muteHere ? 'This device is muted (Mute under Audio)'
      : !playing ? 'Sound is off on this device'
      : volume === 0 ? 'The volume on this device is at 0' : '';
    return why ? why + ', so transmit is off: you cannot hear whether the channel is in use.' : '';
  }
  function deafChanged() {
    if (keyed && deafHere()) release();   // going deaf during an over ends it
    if (state.tx) render();
  }

  // The session's smoothing buffer: the station's value or more, both directions, not saved.
  function fillBuffers() {
    var vals = [];
    for (var v = stationBuffer; v <= 300; v += 50) vals.push(v);
    if (vals[vals.length - 1] !== 300) vals.push(300);
    options($('#buffer'), vals.map(String), vals.map(function (v) { return v + ' ms' + (v === stationBuffer ? ' (station)' : ''); }), String(bufferMs));
    setText('#buffer-note', 'For this session only, both directions. Raise it if the audio stutters.');
  }
  function setBuffer(ms, cb) {
    request({ type: 'buffer', ms: ms }, function (r) {
      if (r.ok) { bufferMs = r.bufferMs || ms; player.setBuffer(bufferMs); connected(); fillBuffers(); }
      if (cb) cb(r);
    });
  }
  $('#buffer').addEventListener('change', function (e) { setBuffer(Number(e.target.value)); });
  // Playback keeps running dry (3 times in 10 s while audio flows): raise the buffer for this session.
  player.onstutter = function () {
    if (bufferMs >= 300 || !playing) return;
    var ms = Math.min(300, bufferMs + 50);
    setBuffer(ms, function (r) { if (r.ok) toast('The audio was stuttering: the smoothing buffer is now ' + bufferMs + ' ms for this session.'); });
  };
  // The audio format applies from the next connection: reconnect now (within the grace period).
  $('#format').value = formatStore.get() || 'auto';
  $('#format').addEventListener('change', function (e) {
    formatStore.set(e.target.value === 'auto' ? '' : e.target.value);
    if (sock) { release(); sock.close(); } else if (es) { es.close(); es = null; release(); lost(); }
  });

  // Activity for the idle timeout (watching alone is not activity; touching is).
  var lastActive = 0;
  ['pointerdown', 'keydown'].forEach(function (ev) {
    document.addEventListener(ev, function () { var n = Date.now(); if (n - lastActive > 30000 && body.dataset.screen === 'console') { lastActive = n; send({ type: 'active' }); } }, { passive: true });
  });

  applyLayout();
  // Find out what this browser can do with Opus, then connect.
  var probes = [RedPlayer.opusSupported().then(function (ok) { opusRx = ok; })];
  if (window.AudioEncoder && window.AudioData) {
    probes.push(AudioEncoder.isConfigSupported(OPUS_MIC).then(function (r) { opusMic = !!r.supported; }, function () { opusMic = false; }));
  }
  Promise.all(probes).then(start, start);
})();
