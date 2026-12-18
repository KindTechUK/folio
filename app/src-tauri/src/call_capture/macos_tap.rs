//! SPIKE S8. The call's sound on macOS 14.2+: a Core Audio process tap of
//! everything the Mac plays except Folio itself, inside a private aggregate
//! device that cpal then opens like any microphone.
//!
//! A global tap doesn't depend on which output the call app uses, so there's
//! nothing to follow when the user switches to headphones. It needs the
//! "System Audio Recording Only" permission (Info.plist
//! `NSAudioCaptureUsageDescription`). Without it, macOS still creates the tap,
//! but it delivers exact zeros: [`permission`] asks TCC without prompting, and
//! the call track's zero watch catches the rest.
//!
//! The same calls as cpal's own loopback (`cpal/src/host/coreaudio/macos/
//! loopback.rs`), which taps one output device and only when that device has
//! no input; Folio needs every device, and headsets have inputs.
//!
//! No Tauri types here: the spike's probe includes this file too.

use std::ffi::{c_void, CStr};
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_core_audio::{
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceMainSubDeviceKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceSubDeviceListKey, kAudioSubDeviceUIDKey, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyNominalSampleRate, kAudioTapPropertyFormat, AudioDeviceCreateIOProcID,
    AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioDevicePropertyDataSource,
    kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeBluetooth,
    kAudioDeviceTransportTypeBluetoothLE, kAudioDeviceTransportTypeBuiltIn, kAudioDeviceTransportTypeDisplayPort,
    kAudioDeviceTransportTypeHDMI, kAudioDeviceTransportTypeUSB, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyTranslatePIDToProcessObject, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
    kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey, AudioHardwareCreateAggregateDevice,
    AudioHardwareCreateProcessTap, AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap,
    AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
};
use objc2_core_foundation::{
    kCFAllocatorDefault, kCFTypeArrayCallBacks, kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks,
    CFArray, CFDictionary, CFMutableDictionary, CFRetained, CFString,
};
use objc2_foundation::{NSArray, NSNumber, NSString};

/// A tap and its aggregate device, destroyed when dropped.
pub struct Tap {
    tap: AudioObjectID,
    aggregate: AudioObjectID,
    /// The aggregate device's UID: cpal's device id.
    pub uid: String,
}

fn property<T: Copy>(object: AudioObjectID, selector: u32, scope: u32, qualifier: Option<&i32>) -> Option<T> {
    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut size = std::mem::size_of::<T>() as u32;
    let (qsize, qptr) = match qualifier {
        Some(q) => (std::mem::size_of::<i32>() as u32, q as *const i32 as *const c_void),
        None => (0, std::ptr::null()),
    };
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            qsize,
            qptr,
            NonNull::from(&mut size),
            NonNull::new(value.as_mut_ptr().cast()).unwrap(),
        )
    };
    (status == 0).then(|| unsafe { value.assume_init() })
}

fn cf(key: &'static CStr) -> CFRetained<CFString> {
    CFString::from_str(key.to_str().unwrap())
}

fn set(dict: &CFMutableDictionary, key: &CFString, value: *const c_void) {
    unsafe { CFMutableDictionary::set_value(Some(dict), key as *const _ as *const c_void, value) };
}

fn yes() -> Retained<NSNumber> {
    NSNumber::new_bool(true)
}

impl Tap {
    /// Tap everything the Mac plays except this process, mixed to mono.
    pub fn everything_but_us() -> Result<Self, String> {
        let pid = std::process::id() as i32;
        // 0 until this process has used audio; then there is nothing to exclude.
        let me: AudioObjectID = property(
            kAudioObjectSystemObject as u32,
            kAudioHardwarePropertyTranslatePIDToProcessObject,
            kAudioObjectPropertyScopeGlobal,
            Some(&pid),
        )
        .unwrap_or(0);
        let mut exclude: Vec<Retained<NSNumber>> =
            if me != 0 { vec![NSNumber::new_u32(me)] } else { Vec::new() };
        // Spike echo test only: also leave out the processes listed (one PID a
        // line) in `FOLIO_CALL_TAP_EXCLUDE_FILE`, e.g. the player standing in
        // for the user's own voice in the room.
        if let Some(text) = std::env::var("FOLIO_CALL_TAP_EXCLUDE_FILE").ok().and_then(|f| std::fs::read_to_string(f).ok()) {
            for pid in text.lines().filter_map(|l| l.trim().parse::<i32>().ok()) {
                let object: Option<AudioObjectID> = property(
                    kAudioObjectSystemObject as u32,
                    kAudioHardwarePropertyTranslatePIDToProcessObject,
                    kAudioObjectPropertyScopeGlobal,
                    Some(&pid),
                );
                match object {
                    Some(o) if o != 0 => exclude.push(NSNumber::new_u32(o)),
                    _ => eprintln!("call capture: no audio process object for PID {pid}"),
                }
            }
        }
        let exclude = NSArray::from_retained_slice(&exclude);
        let description = unsafe {
            CATapDescription::initMonoGlobalTapButExcludeProcesses(CATapDescription::alloc(), &exclude)
        };
        Self::create(&description, &format!("Folio call audio {pid}"))
    }

    /// Spike probe only: tap one process and keep its sound off the speakers.
    #[allow(dead_code)]
    pub fn one_process_muted(process: AudioObjectID) -> Result<Self, String> {
        let only = NSArray::from_retained_slice(&[NSNumber::new_u32(process)]);
        let description =
            unsafe { CATapDescription::initMonoMixdownOfProcesses(CATapDescription::alloc(), &only) };
        unsafe { description.setMuteBehavior(CATapMuteBehavior::Muted) };
        Self::create(&description, &format!("Folio probe tap {}", std::process::id()))
    }

    fn create(description: &CATapDescription, name: &str) -> Result<Self, String> {
        unsafe {
            description.setName(&NSString::from_str(name));
            description.setPrivate(true);
        }
        let mut tap: AudioObjectID = 0;
        let status = unsafe { AudioHardwareCreateProcessTap(Some(description), &mut tap) };
        if status != 0 || tap == 0 {
            return Err(format!("couldn't create the audio tap (OSStatus {status})"));
        }
        let tap_uid = unsafe { description.UUID().UUIDString() };
        let uid = format!("uk.kindtech.folio.call-tap.{}.{tap}", std::process::id());

        let sub = unsafe {
            CFMutableDictionary::new(kCFAllocatorDefault, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks)
        }
        .unwrap();
        set(&sub, &cf(kAudioSubTapUIDKey), &*tap_uid as *const NSString as *const c_void);
        set(&sub, &cf(kAudioSubTapDriftCompensationKey), &*yes() as *const NSNumber as *const c_void);
        let list = [sub];
        let taps = unsafe {
            CFArray::new(kCFAllocatorDefault, list.as_ptr() as *mut *const c_void, 1, &kCFTypeArrayCallBacks)
        }
        .unwrap();
        let dict = unsafe {
            CFMutableDictionary::new(kCFAllocatorDefault, 5, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks)
        }
        .unwrap();
        let (cf_name, cf_uid) = (CFString::from_str(name), CFString::from_str(&uid));
        set(&dict, &cf(kAudioAggregateDeviceNameKey), &*cf_name as *const CFString as *const c_void);
        set(&dict, &cf(kAudioAggregateDeviceUIDKey), &*cf_uid as *const CFString as *const c_void);
        set(&dict, &cf(kAudioAggregateDeviceTapListKey), &*taps as *const CFArray as *const c_void);
        set(&dict, &cf(kAudioAggregateDeviceTapAutoStartKey), &*yes() as *const NSNumber as *const c_void);
        set(&dict, &cf(kAudioAggregateDeviceIsPrivateKey), &*yes() as *const NSNumber as *const c_void);
        // Spike switch: also put the default output in the aggregate as its clock,
        // as Sokki does (`FOLIO_CALL_TAP_SUBDEVICE=1`). Off: the tap alone, as cpal
        // and Anarlog do.
        let output_uid = std::env::var("FOLIO_CALL_TAP_SUBDEVICE")
            .is_ok_and(|v| v == "1")
            .then(default_output_uid)
            .flatten();
        let sub_list;
        if let Some(out) = &output_uid {
            let entry = unsafe {
                CFMutableDictionary::new(kCFAllocatorDefault, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks)
            }
            .unwrap();
            set(&entry, &cf(kAudioSubDeviceUIDKey), &**out as *const CFString as *const c_void);
            let entries = [entry];
            sub_list = unsafe {
                CFArray::new(kCFAllocatorDefault, entries.as_ptr() as *mut *const c_void, 1, &kCFTypeArrayCallBacks)
            }
            .unwrap();
            set(&dict, &cf(kAudioAggregateDeviceMainSubDeviceKey), &**out as *const CFString as *const c_void);
            set(&dict, &cf(kAudioAggregateDeviceSubDeviceListKey), &*sub_list as *const CFArray as *const c_void);
        }
        let dict: CFRetained<CFDictionary> = unsafe { CFRetained::cast_unchecked(dict) };

        let mut aggregate: AudioObjectID = 0;
        let status = unsafe { AudioHardwareCreateAggregateDevice(&dict, NonNull::from(&mut aggregate)) };
        if status != 0 || aggregate == 0 {
            unsafe { AudioHardwareDestroyProcessTap(tap) };
            return Err(format!("couldn't create the tap's aggregate device (OSStatus {status})"));
        }
        Ok(Self { tap, aggregate, uid })
    }

    /// The tap's sample rate and channel count.
    pub fn format(&self) -> Option<(f64, u32)> {
        let asbd: objc2_core_audio_types::AudioStreamBasicDescription =
            property(self.tap, kAudioTapPropertyFormat, kAudioObjectPropertyScopeGlobal, None)?;
        let rate: f64 =
            property(self.aggregate, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, None)
                .unwrap_or(asbd.mSampleRate);
        Some((rate, asbd.mChannelsPerFrame.max(1)))
    }

    /// Read it with an IO proc of our own, if cpal can't find the device:
    /// interleaved f32 frames to `tx`.
    pub fn start_ioproc(&self, tx: std::sync::mpsc::Sender<Vec<f32>>) -> Result<IoProc, String> {
        let ctx = Box::new(tx);
        let mut id: AudioDeviceIOProcID = None;
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                self.aggregate,
                Some(io_proc),
                &*ctx as *const std::sync::mpsc::Sender<Vec<f32>> as *mut c_void,
                NonNull::from(&mut id),
            )
        };
        if status != 0 {
            return Err(format!("couldn't add an IO proc to the tap (OSStatus {status})"));
        }
        let status = unsafe { AudioDeviceStart(self.aggregate, id) };
        if status != 0 {
            unsafe { AudioDeviceDestroyIOProcID(self.aggregate, id) };
            return Err(format!("couldn't start the tap (OSStatus {status})"));
        }
        Ok(IoProc { device: self.aggregate, id, _ctx: ctx })
    }

    /// Open it with cpal, like a microphone.
    pub fn device(&self) -> Option<cpal::Device> {
        use cpal::traits::HostTrait;
        let id = cpal::DeviceId::new(cpal::platform::HostId::CoreAudio, &self.uid);
        // A new aggregate device can take a moment to be listed.
        for _ in 0..20 {
            if let Some(d) = cpal::default_host().device_by_id(&id) {
                return Some(d);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        None
    }
}

/// An IO proc reading the tap; stopped when dropped (before its [`Tap`]).
pub struct IoProc {
    device: AudioObjectID,
    id: AudioDeviceIOProcID,
    _ctx: Box<std::sync::mpsc::Sender<Vec<f32>>>,
}

impl Drop for IoProc {
    fn drop(&mut self) {
        unsafe {
            AudioDeviceStop(self.device, self.id);
            AudioDeviceDestroyIOProcID(self.device, self.id);
        }
    }
}

unsafe extern "C-unwind" fn io_proc(
    _device: AudioObjectID,
    _now: NonNull<objc2_core_audio_types::AudioTimeStamp>,
    input: NonNull<objc2_core_audio_types::AudioBufferList>,
    _input_time: NonNull<objc2_core_audio_types::AudioTimeStamp>,
    _output: NonNull<objc2_core_audio_types::AudioBufferList>,
    _output_time: NonNull<objc2_core_audio_types::AudioTimeStamp>,
    ctx: *mut c_void,
) -> i32 {
    let tx = &*(ctx as *const std::sync::mpsc::Sender<Vec<f32>>);
    let list = input.as_ref();
    let buffers = std::slice::from_raw_parts(list.mBuffers.as_ptr(), list.mNumberBuffers as usize);
    let Some(first) = buffers.first() else { return 0 };
    if first.mData.is_null() {
        return 0;
    }
    if buffers.len() == 1 {
        let n = first.mDataByteSize as usize / 4;
        let _ = tx.send(std::slice::from_raw_parts(first.mData as *const f32, n).to_vec());
    } else {
        // One buffer per channel: interleave.
        let n = first.mDataByteSize as usize / 4;
        let mut out = Vec::with_capacity(n * buffers.len());
        for i in 0..n {
            for b in buffers {
                let ch = std::slice::from_raw_parts(b.mData as *const f32, b.mDataByteSize as usize / 4);
                out.push(ch.get(i).copied().unwrap_or(0.0));
            }
        }
        let _ = tx.send(out);
    }
    0
}

/// The default output's UID.
fn default_output_uid() -> Option<CFRetained<CFString>> {
    let device: AudioObjectID = property(
        kAudioObjectSystemObject as u32,
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        None,
    )?;
    let uid: *const CFString = property(device, kAudioDevicePropertyDeviceUID, kAudioObjectPropertyScopeGlobal, None)?;
    NonNull::new(uid as *mut CFString).map(|p| unsafe { CFRetained::from_raw(p) })
}

impl Drop for Tap {
    fn drop(&mut self) {
        unsafe {
            AudioHardwareDestroyAggregateDevice(self.aggregate);
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// The system-audio permission, asked without prompting (TCC's own preflight,
/// a private framework, as AudioCap does): `Some(true)` granted,
/// `Some(false)` denied, `None` not decided yet or unknown.
pub fn permission() -> Option<bool> {
    type Preflight = unsafe extern "C" fn(*const c_void, *const c_void) -> i32;
    unsafe {
        let lib = libc_dlopen(c"/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC".as_ptr(), 2 /* RTLD_NOW */);
        if lib.is_null() {
            return None;
        }
        let sym = libc_dlsym(lib, c"TCCAccessPreflight".as_ptr());
        if sym.is_null() {
            return None;
        }
        let preflight: Preflight = std::mem::transmute(sym);
        let service = CFString::from_str("kTCCServiceAudioCapture");
        match preflight(&*service as *const CFString as *const c_void, std::ptr::null()) {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }
}

extern "C" {
    #[link_name = "dlopen"]
    fn libc_dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut c_void;
    #[link_name = "dlsym"]
    fn libc_dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
}

/// Other processes playing sound now (`kAudioProcessPropertyIsRunningOutput`),
/// by PID: a tap giving only zeros while one plays has died (Sokki's watchdog,
/// `feynnon/sokki@3b700d1:src-tauri/src/meeting/system_tap.rs#L687-L726`).
pub fn others_playing() -> Vec<i32> {
    use objc2_core_audio::{
        kAudioHardwarePropertyProcessObjectList, kAudioProcessPropertyIsRunningOutput, kAudioProcessPropertyPID,
        AudioObjectGetPropertyDataSize,
    };
    let address = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyProcessObjectList,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size = 0u32;
    let system = kAudioObjectSystemObject as u32;
    if unsafe { AudioObjectGetPropertyDataSize(system, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size)) } != 0 {
        return Vec::new();
    }
    let mut ids = vec![0 as AudioObjectID; size as usize / std::mem::size_of::<AudioObjectID>()];
    if ids.is_empty()
        || unsafe {
            AudioObjectGetPropertyData(
                system,
                NonNull::from(&address),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::new(ids.as_mut_ptr().cast()).unwrap(),
            )
        } != 0
    {
        return Vec::new();
    }
    let me = std::process::id() as i32;
    ids.into_iter()
        .filter(|id| {
            property::<u32>(*id, kAudioProcessPropertyIsRunningOutput, kAudioObjectPropertyScopeGlobal, None) == Some(1)
        })
        .filter_map(|id| property::<i32>(id, kAudioProcessPropertyPID, kAudioObjectPropertyScopeGlobal, None))
        .filter(|pid| *pid != me)
        .collect()
}

/// What the default output is, for whether to cancel echo: headphones (or a
/// headset) don't put the call back into the microphone.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Output {
    pub name: String,
    pub transport: String,
    pub headphones: bool,
}

pub fn default_output() -> Option<Output> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let device: AudioObjectID = property(
        kAudioObjectSystemObject as u32,
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        None,
    )?;
    let transport: u32 =
        property(device, kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal, None).unwrap_or(0);
    let name = cpal::default_host()
        .default_output_device()
        .and_then(|d| d.description().ok().map(|d| d.name().to_string()))
        .unwrap_or_default();
    let lower = name.to_lowercase();
    let (kind, headphones) = match transport {
        t if t == kAudioDeviceTransportTypeBuiltIn => {
            // The built-in output's data source: 'hdpn' when something is in the jack.
            let source: u32 =
                property(device, kAudioDevicePropertyDataSource, kAudioObjectPropertyScopeOutput, None).unwrap_or(0);
            ("built-in", source == u32::from_be_bytes(*b"hdpn"))
        }
        // Bluetooth outputs are mostly earbuds and headsets; a Bluetooth
        // speaker says so in its name.
        t if t == kAudioDeviceTransportTypeBluetooth || t == kAudioDeviceTransportTypeBluetoothLE => {
            ("bluetooth", !lower.contains("speaker"))
        }
        t if t == kAudioDeviceTransportTypeUSB => {
            ("usb", ["headset", "headphone", "earbud", "jabra", "plantronics", "poly"].iter().any(|k| lower.contains(k)))
        }
        t if t == kAudioDeviceTransportTypeHDMI || t == kAudioDeviceTransportTypeDisplayPort => ("display", false),
        _ => ("other", false),
    };
    Some(Output { name, transport: kind.into(), headphones })
}
