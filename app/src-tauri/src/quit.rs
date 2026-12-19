//! Quitting while Folio records: it asks first.
//!
//! ⌘Q, Quit in the Dock and logging out all come through [`ask_first`], as does
//! closing the window on Linux. On Windows and macOS closing it while recording
//! only hides it ([`crate::anywhere`]), and Quit in the menu of Folio's icon asks.
//!
//! While a recording is running (or Stop is still turning it into a transcript),
//! Folio stays open and the app shows its "Stop recording and quit?" dialog,
//! which ends in [`quit_app`] or [`quit_now`].

use tauri::{AppHandle, Emitter};

use crate::recorder;

/// If Folio is recording, ask the person about it (`quit-requested`) and return
/// true: don't quit now.
pub(crate) fn ask_first(app: &AppHandle) -> bool {
    if !recorder::is_recording(app) {
        return false;
    }
    let _ = app.emit("quit-requested", ());
    true
}

/// Quit, once the recording has been stopped and its transcript saved.
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// Quit without waiting for the transcript. What was recorded is kept, and the
/// next launch offers to open it or carry on.
#[tauri::command]
pub async fn quit_now(app: AppHandle) {
    let finishing = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || recorder::finish_on_exit(&finishing)).await;
    app.exit(0);
}

/// Ask first on ⌘Q, Quit in the menu or the Dock, and logging out too. They all
/// send the app `terminate:`, which Tauri's event loop only hears about once it
/// is too late to refuse (tao handles `applicationWillTerminate:`, and has no
/// `applicationShouldTerminate:`), so this adds that method to its delegate.
#[cfg(target_os = "macos")]
pub(crate) fn ask_before_terminating(app: &AppHandle) {
    use std::sync::OnceLock;

    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::sel;
    use tauri::Manager;

    static APP: OnceLock<AppHandle> = OnceLock::new();
    // `NSApplicationTerminateReply`
    const CANCEL: usize = 0;
    const NOW: usize = 1;

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        let Some(app) = APP.get() else { return NOW };
        if !ask_first(app) {
            return NOW;
        }
        // From the Dock, the window may be minimised or behind others.
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        CANCEL
    }

    if APP.set(app.clone()).is_err() {
        return;
    }
    let method: extern "C-unwind" fn(&'static AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
    // SAFETY: called on the main thread while the app starts. The method has
    // the signature AppKit calls it with, and the type string says so ("Q@:@":
    // an unsigned integer, from an object, a selector and an object).
    let added = unsafe {
        let imp = std::mem::transmute::<_, Imp>(method);
        add_to_app_delegate(sel!(applicationShouldTerminate:), imp, c"Q@:@")
    };
    if !added {
        eprintln!("Folio can't ask before ⌘Q while recording; Quit in the menu bar still asks.");
    }
}

/// Give the app's delegate a method AppKit calls, which Tauri has no way to
/// add. Returns whether it was added.
///
/// # Safety
///
/// Main thread, after tao has set the app's delegate (while the app starts),
/// and `imp` has the signature `types` describes.
#[cfg(target_os = "macos")]
pub(crate) unsafe fn add_to_app_delegate(
    sel: objc2::runtime::Sel,
    imp: objc2::runtime::Imp,
    types: &std::ffi::CStr,
) -> bool {
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, ffi, msg_send};

    unsafe {
        let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![ns_app, delegate];
        !delegate.is_null() && {
            let class = ffi::object_getClass(delegate) as *mut AnyClass;
            ffi::class_addMethod(class, sel, imp, types.as_ptr()).as_bool()
        }
    }
}
