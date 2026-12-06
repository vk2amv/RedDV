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

// Translation lookup. Static text is tagged with data-i18n="key" in index.html;
// scripts call t(key, fallback). English is built in; other languages are
// separate files registering window.REDDV_I18N.<code> and fall back to English.
"use strict";
(function () {
  const all = window.REDDV_I18N || {};
  let lang = "en";
  window.setLanguage = (code) => {
    lang = all[code] ? code : "en";
    document.documentElement.lang = lang;
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const v = (all[lang] || {})[el.dataset.i18n] ?? all.en[el.dataset.i18n];
      if (v != null && el.childElementCount === 0) el.textContent = v;
    });
  };
  window.t = (key, fallback) => ((all[lang] || {})[key] ?? all.en?.[key] ?? fallback ?? key);
  window.LANGUAGE_CODES = { English: "en", Japanese: "ja", Chinese: "zh", Korean: "ko" };
})();
