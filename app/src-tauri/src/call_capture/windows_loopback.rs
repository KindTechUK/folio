//! SPIKE S8. The call's sound on Windows: WASAPI loopback of the output
//! endpoint other apps are playing on (cpal opens a capture stream on a render
//! endpoint with `AUDCLNT_STREAMFLAGS_LOOPBACK`).
//!
//! Not process loopback: new Teams gives all-zero buffers there
//! (`fastrepl/anarlog` PR #7590, `OpenWhispr/openwhispr` #2233, #3624).
//!
//! Ported from Anarlog (`fastrepl/anarlog@2fab7ca5fd75c7e0fc12b638f16df45f3a62c692`),
//! using the `windows` crate where Anarlog uses `wasapi`:
//! - Which endpoint (`crates/audio-actual/src/speaker/windows.rs`,
//!   `open_render_device`, `render_device_in_use`, `has_foreign_active_session`):
//!   the default output, unless no other process has an active session on it;
//!   then the first output that has one.
//! - When to switch (`EndpointFollower`): asked every 2 s, and only after two
//!   answers in a row name the same other endpoint. The new capture opens
//!   before the old one closes, and the old one stays if the new one fails.
//! - Headphones (`crates/audio-device/src/windows.rs` `is_headphone`, with
//!   `name_suggests_speaker` from `device.rs`): named like headphones, or
//!   Bluetooth unless named like a speaker. The transport comes from the
//!   adapter's enumerator (`BTH…` is Bluetooth), else from the name.
//!
//! Anarlog's code is MIT-licensed (Copyright (c) 2023-present Fastrepl, Inc.;
//! the full notice is in `dedup.rs`).

use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IDeviceTopology,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// `PKEY_Device_FriendlyName`, as Anarlog reads it (defined here so the
/// `windows` crate needs no new feature).
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

const ENDPOINT_SWITCH_CONFIRMATIONS: u8 = 2;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Endpoint {
    /// The endpoint id, which is also cpal's device id.
    pub id: String,
    pub name: String,
    pub transport: &'static str,
    pub headphones: bool,
    /// For the spike's report only: other apps playing on it, e.g. `ms-teams.exe`.
    pub apps: Vec<String>,
    pub why: &'static str,
}

/// Anarlog's `EndpointFollower`: switch only when two polls in a row name the
/// same other endpoint.
pub struct EndpointFollower {
    current: String,
    pending: Option<(String, u8)>,
}

impl EndpointFollower {
    pub fn new(current: String) -> Self {
        Self { current, pending: None }
    }

    pub fn observe(&mut self, observed: String) -> Option<String> {
        if observed == self.current {
            self.pending = None;
            return None;
        }
        let count = match &self.pending {
            Some((id, count)) if *id == observed => count.saturating_add(1),
            _ => 1,
        };
        if count >= ENDPOINT_SWITCH_CONFIRMATIONS {
            self.pending = None;
            Some(observed)
        } else {
            self.pending = Some((observed, count));
            None
        }
    }

    pub fn reset(&mut self) {
        self.pending = None;
    }
}

fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(handle);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit('\\').next().unwrap_or(&path).to_lowercase())
    }
}

/// Anarlog's `has_foreign_active_session`, also naming the processes for the
/// report: other processes (not PID 0, not Folio) with an active session.
fn foreign_active_sessions(device: &IMMDevice) -> Vec<String> {
    let me = std::process::id();
    let mut apps = Vec::new();
    unsafe {
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return apps };
        let Ok(sessions) = manager.GetSessionEnumerator() else { return apps };
        let Ok(count) = sessions.GetCount() else { return apps };
        for i in 0..count {
            let Ok(control) = sessions.GetSession(i) else { continue };
            if control.GetState().ok() != Some(AudioSessionStateActive) {
                continue;
            }
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
            let pid = control2.GetProcessId().unwrap_or(0);
            if pid == 0 || pid == me {
                continue;
            }
            apps.push(process_name(pid).unwrap_or_else(|| format!("pid {pid}")));
        }
    }
    apps
}

fn take_co_task_string(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = unsafe { p.to_string().ok() };
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

fn id_of(device: &IMMDevice) -> Option<String> {
    unsafe { take_co_task_string(device.GetId().ok()?) }
}

fn name_of(device: &IMMDevice) -> String {
    unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .ok()
            .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
            .and_then(|value| windows::core::BSTR::try_from(&value).ok())
            .map(|name| name.to_string())
            .unwrap_or_default()
    }
}

// Anarlog's `get_adapter_device_id`, `adapter_enumerator`,
// `transport_type_from_enumerator` and `get_transport_type_from_name`.
fn adapter_device_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).ok()?;
        let connector = topology.GetConnector(0).ok()?;
        take_co_task_string(connector.GetDeviceIdConnectedTo().ok()?)
    }
}

fn adapter_enumerator(device_id: &str) -> Option<&str> {
    let path = &device_id[device_id.find("\\\\?\\")? + 4..];
    path.split('#').next().filter(|enumerator| !enumerator.is_empty())
}

fn transport_from_enumerator(enumerator: &str) -> Option<&'static str> {
    match enumerator.to_ascii_lowercase().as_str() {
        bus if bus.starts_with("bth") => Some("bluetooth"),
        "usb" => Some("usb"),
        "hdaudio" | "intelaudio" => Some("built-in"),
        "pci" => Some("pci"),
        "swd" | "root" => Some("virtual"),
        _ => None,
    }
}

fn transport_from_name(name: &str) -> &'static str {
    let name_lower = name.to_lowercase();
    if name_lower.contains("bluetooth") || name_lower.contains("hands-free") {
        "bluetooth"
    } else if name_lower.contains("usb") {
        "usb"
    } else if name_lower.contains("hdmi") || name_lower.contains("displayport") {
        "hdmi"
    } else if name_lower.contains("realtek") || name_lower.contains("high definition") {
        "built-in"
    } else {
        "unknown"
    }
}

fn transport(device: &IMMDevice, name: &str) -> &'static str {
    adapter_device_id(device)
        .as_deref()
        .and_then(adapter_enumerator)
        .and_then(transport_from_enumerator)
        .unwrap_or_else(|| transport_from_name(name))
}

fn name_suggests_speaker(name: &str) -> bool {
    const SPEAKER_MARKERS: &[&str] = &[
        "speaker", "soundbar", "sound bar", "soundlink", "boombox", "homepod", "sonos", "megaboom", "wonderboom",
        "jbl flip", "jbl charge", "jbl clip", "jbl go", "jbl xtreme",
    ];
    let name_lower = name.to_lowercase();
    SPEAKER_MARKERS.iter().any(|marker| name_lower.contains(marker))
}

fn is_headphone_from_name(name: &str) -> bool {
    let name_lower = name.to_lowercase();
    name_lower.contains("headphone")
        || name_lower.contains("headset")
        || name_lower.contains("earphone")
        || name_lower.contains("airpods")
}

fn is_headphone(name: &str, transport: &str) -> bool {
    is_headphone_from_name(name) || (transport == "bluetooth" && !name_suggests_speaker(name))
}

fn endpoint(device: &IMMDevice, apps: Vec<String>, why: &'static str) -> Option<Endpoint> {
    let id = id_of(device)?;
    let name = name_of(device);
    let transport = transport(device, &name);
    Some(Endpoint { headphones: is_headphone(&name, transport), id, name, transport, apps, why })
}

/// Anarlog's `open_render_device`: the default output, unless no other
/// process plays on it and another output has one that does.
pub fn pick() -> Option<Endpoint> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let default = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let default_apps = foreign_active_sessions(&default);
        if !default_apps.is_empty() {
            return endpoint(&default, default_apps, "default output, in use");
        }
        if let Ok(all) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            for i in 0..all.GetCount().unwrap_or(0) {
                let Ok(device) = all.Item(i) else { continue };
                let apps = foreign_active_sessions(&device);
                if !apps.is_empty() {
                    return endpoint(&device, apps, "another output, in use");
                }
            }
        }
        endpoint(&default, Vec::new(), "default output, idle")
    }
}
