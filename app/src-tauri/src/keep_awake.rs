//! Keep the computer awake while recording.
//!
//! The screen may still sleep and lock; only the system's own idle sleep is
//! held off, so a meeting on a laptop left on the table keeps recording.
//! Closing the lid, or choosing Sleep, still sleeps the computer (the recorder
//! then reports the gap). Windows ends the request when the computer sleeps,
//! and on Modern Standby laptops on battery 5 minutes after its sleep timeout.
//!
//! The recorder's capture thread holds a [`KeepAwake`] for as long as the
//! microphone is open, and asks again after the computer wakes; dropping it
//! ends the request.

/// An active request to stay awake. Dropping it ends the request.
pub struct KeepAwake {
    _token: imp::Token,
}

impl KeepAwake {
    /// Ask the system to stay awake. `None` where Folio can't ask (Linux, for
    /// now) or the system refused.
    pub fn begin() -> Option<KeepAwake> {
        imp::begin().map(|token| KeepAwake { _token: token })
    }
}

/// What macOS, Windows or `powercfg /requests` shows as the reason.
#[cfg(any(target_os = "macos", windows))]
const REASON: &str = "Folio is recording a conversation";

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};

    /// User-initiated activity: no idle system sleep and no App Nap, while the
    /// display may still sleep.
    pub struct Token(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    pub fn begin() -> Option<Token> {
        let reason = NSString::from_str(super::REASON);
        let activity = NSProcessInfo::processInfo()
            .beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, &reason);
        Some(Token(activity))
    }

    impl Drop for Token {
        fn drop(&mut self) {
            // SAFETY: the token is the object `beginActivityWithOptions_reason`
            // returned, and it is ended once.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestExecutionRequired,
        PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };

    /// `POWER_REQUEST_CONTEXT_VERSION` (SystemServices, which isn't otherwise needed).
    const CONTEXT_VERSION: u32 = 0;

    /// A power request: the system stays running, and Folio isn't suspended.
    pub struct Token(HANDLE);

    pub fn begin() -> Option<Token> {
        let mut reason: Vec<u16> = super::REASON.encode_utf16().chain(Some(0)).collect();
        let context = REASON_CONTEXT {
            Version: CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(reason.as_mut_ptr()),
            },
        };
        // SAFETY: `context` and its string live until the call returns, which
        // copies the reason; the handle is closed when the token drops.
        let token = Token(unsafe { PowerCreateRequest(&context) }.ok()?);
        // SAFETY: a valid power request handle, owned by `token`.
        unsafe { PowerSetRequest(token.0, PowerRequestSystemRequired) }.ok()?;
        // Keeps Folio itself from being suspended; best effort.
        // SAFETY: as above.
        let _ = unsafe { PowerSetRequest(token.0, PowerRequestExecutionRequired) };
        Some(token)
    }

    impl Drop for Token {
        fn drop(&mut self) {
            // SAFETY: the handle came from `PowerCreateRequest` and is closed once.
            // Clearing a request that wasn't set only returns an error.
            unsafe {
                let _ = PowerClearRequest(self.0, PowerRequestExecutionRequired);
                let _ = PowerClearRequest(self.0, PowerRequestSystemRequired);
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    pub struct Token;

    pub fn begin() -> Option<Token> {
        None
    }
}
