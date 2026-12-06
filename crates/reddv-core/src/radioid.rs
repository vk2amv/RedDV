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

//! On-demand caller lookup against the public RadioID API, for callers not
//! in the downloaded call database. Results are kept in `lists.db`.

use crate::catalog::Subscriber;
use serde_json::Value;
use std::time::Duration;

/// Parse a `/api/dmr/user/?id=` reply.
pub fn parse_user(body: &str) -> Option<Subscriber> {
    let v: Value = serde_json::from_str(body).ok()?;
    let r = v.get("results")?.as_array()?.first()?;
    let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let id = r.get("id").and_then(Value::as_u64).or_else(|| r.get("radio_id").and_then(Value::as_u64))?;
    let name = if s("fname").is_empty() { s("name") } else { s("fname") };
    Some(Subscriber { id: id as u32, call: s("callsign"), name, city: s("city"), country: s("country") })
}

/// Look one ID up. `Ok(None)` means RadioID has no such ID.
pub fn lookup(id: u32) -> Result<Option<Subscriber>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .user_agent(crate::USER_AGENT)
        .build();
    let body = agent
        .get(&format!("https://radioid.net/api/dmr/user/?id={id}"))
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())?;
    Ok(parse_user(&body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reply() {
        let body = r#"{"count":1,"results":[{"callsign":"N0TEST","city":"Testville","country":"Nowhere","fname":"Avery","id":3109901,"surname":"S"}]}"#;
        let s = parse_user(body).unwrap();
        assert_eq!((s.id, s.call.as_str(), s.name.as_str()), (3109901, "N0TEST", "Avery"));
        assert!(parse_user(r#"{"count":0,"results":[]}"#).is_none());
    }
}
