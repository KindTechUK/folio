//! SPIKE S8. The call's sound on Windows: WASAPI loopback of the output
//! endpoint the call app is actually playing on (cpal opens a capture stream
//! on a render endpoint with `AUDCLNT_STREAMFLAGS_LOOPBACK`).
//!
//! Not process loopback: new Teams gives all-zero buffers there
//! (`fastrepl/anarlog` PR #7590, `OpenWhispr/openwhispr` #2233, #3624).
//!
//! Which endpoint: the default output, unless no other app has an active
//! session on it and another endpoint has one; then that endpoint, preferring
//! a call app's (Anarlog's rule, `fastrepl/anarlog@2fab7ca:crates/audio-actual/
//! src/speaker/windows.rs#L394-L435`). The capture thread asks every 2 s and
//! switches after two answers agree.

use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE, PKEY_AudioEndpoint_FormFactor,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Call apps, by executable name (lower case).
const CALL_APPS: [&str; 10] = [
    "ms-teams.exe", "teams.exe", "zoom.exe", "chrome.exe", "msedge.exe", "firefox.exe", "webex.exe",
    "slack.exe", "msedgewebview2.exe", "brave.exe",
];

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Endpoint {
    /// cpal's device id string (the endpoint id).
    pub id: String,
    pub name: String,
    pub headphones: bool,
    /// Other apps playing on it, e.g. `ms-teams.exe`.
    pub apps: Vec<String>,
    pub why: &'static str,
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

/// Other processes with an active session on `device`.
fn playing(device: &IMMDevice) -> Vec<String> {
    let me = std::process::id();
    let mut apps = Vec::new();
    unsafe {
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return apps };
        let Ok(sessions) = manager.GetSessionEnumerator() else { return apps };
        let count = sessions.GetCount().unwrap_or(0);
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

fn id_of(device: &IMMDevice) -> Option<String> {
    unsafe { device.GetId().ok()?.to_string().ok() }
}

/// Headphones (3), headset (5) or handset (6) form factor, or a name that says so.
fn headphones(device: &IMMDevice, name: &str) -> bool {
    let form = unsafe {
        device.OpenPropertyStore(STGM_READ).ok().and_then(|store| {
            let key: PROPERTYKEY = PKEY_AudioEndpoint_FormFactor;
            let value = store.GetValue(&key).ok()?;
            u32::try_from(&value).ok()
        })
    };
    let lower = name.to_lowercase();
    matches!(form, Some(3) | Some(5) | Some(6))
        || ["headphone", "headset", "earbud", "airpods", "buds", "hands-free"].iter().any(|k| lower.contains(k))
}

fn name_of(id: &str) -> String {
    use cpal::traits::{DeviceTrait, HostTrait};
    let did = cpal::DeviceId::new(cpal::platform::HostId::Wasapi, id);
    cpal::default_host()
        .device_by_id(&did)
        .and_then(|d| d.description().ok().map(|d| d.name().to_string()))
        .unwrap_or_else(|| id.to_string())
}

/// The endpoint the call is most likely playing on.
pub fn pick() -> Option<Endpoint> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let default = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let default_id = id_of(&default)?;
        let default_apps = playing(&default);
        let make = |device: &IMMDevice, id: String, apps: Vec<String>, why| {
            let name = name_of(&id);
            Some(Endpoint { headphones: headphones(device, &name), id, name, apps, why })
        };
        if !default_apps.is_empty() {
            return make(&default, default_id, default_apps, "default output, in use");
        }
        let all = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
        let mut other: Option<(IMMDevice, String, Vec<String>)> = None;
        for i in 0..all.GetCount().unwrap_or(0) {
            let Ok(device) = all.Item(i) else { continue };
            let Some(id) = id_of(&device) else { continue };
            if id == default_id {
                continue;
            }
            let apps = playing(&device);
            let call = apps.iter().any(|a| CALL_APPS.contains(&a.as_str()));
            let better = match &other {
                None => !apps.is_empty(),
                Some((_, _, best)) => call && !best.iter().any(|a| CALL_APPS.contains(&a.as_str())),
            };
            if better {
                other = Some((device, id, apps));
            }
        }
        match other {
            Some((device, id, apps)) => make(&device, id, apps, "another output, in use"),
            None => make(&default, default_id, Vec::new(), "default output, idle"),
        }
    }
}
