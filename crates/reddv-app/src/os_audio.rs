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

//! What the operating system reports for RedDV's speaker and microphone:
//! muted, or at volume 0. Only the device RedDV uses is
//! checked (the one chosen in the Audio menu, or the system default when
//! none is chosen or it is missing, as `audio::pick` does), never the other
//! devices on the PC. The result is advice: RedDV warns but does not block,
//! because the OS can be wrong (drivers, virtual devices, headsets with
//! their own volume). Windows only for now; elsewhere it reports nothing.

use reddv_core::session::OsEndpoint;

/// The speaker (`output`) or microphone RedDV uses, by its device name
/// (empty for the system default). `None` when the OS cannot tell.
pub fn endpoint(output: bool, name: &str) -> Option<OsEndpoint> {
    imp::endpoint(output, name)
}

#[cfg(windows)]
mod imp {
    use super::OsEndpoint;
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eCapture, eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
    use windows::Win32::System::Variant::VT_LPWSTR;

    /// The endpoint's friendly name, as cpal names devices.
    unsafe fn friendly_name(d: &IMMDevice) -> Option<String> {
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let mut pv = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let inner = &pv.Anonymous.Anonymous;
        let name = if inner.vt == VT_LPWSTR { inner.Anonymous.pwszVal.to_string().ok() } else { None };
        let _ = PropVariantClear(&mut pv);
        name
    }

    pub fn endpoint(output: bool, name: &str) -> Option<OsEndpoint> {
        unsafe {
            // This thread may already be in a COM apartment; either way is fine.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let flow = if output { eRender } else { eCapture };
            let mut found = None;
            if !name.is_empty() {
                let all = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE).ok()?;
                for i in 0..all.GetCount().ok()? {
                    if let Ok(d) = all.Item(i) {
                        if friendly_name(&d).as_deref() == Some(name) {
                            found = Some(d);
                            break;
                        }
                    }
                }
            }
            let dev = match found {
                Some(d) => d,
                None => en.GetDefaultAudioEndpoint(flow, eConsole).ok()?,
            };
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            let muted = vol.GetMute().ok()?.as_bool();
            let level = vol.GetMasterVolumeLevelScalar().ok()?;
            Some(OsEndpoint { name: friendly_name(&dev).unwrap_or_default(), muted, volume_zero: level <= 0.0 })
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::OsEndpoint;

    pub fn endpoint(_output: bool, _name: &str) -> Option<OsEndpoint> {
        None
    }
}
