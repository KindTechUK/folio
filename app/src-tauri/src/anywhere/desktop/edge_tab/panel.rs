//! The tab's window on a Mac.
//!
//! An ordinary window can't be seen over another app's full-screen window, such
//! as a video call, and clicking one brings its whole app to the front. A
//! non-activating panel does neither, but it has to be one from the start, and
//! Tauri only makes ordinary windows. So the tab's page is moved out of the
//! window Tauri made, which is never shown, and into a panel. The panel can't
//! take the keyboard, so typing stays in the app in front.

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSFloatingWindowLevel, NSPanel, NSScreen, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use tauri::{Monitor, WebviewWindow};

use super::{DOWN, TITLE};

thread_local! {
    /// Made the first time the tab is shown. Only the main thread has one.
    static PANEL: OnceCell<Retained<NSPanel>> = const { OnceCell::new() };
}

fn panel(tab: &WebviewWindow) -> Option<Retained<NSPanel>> {
    PANEL.with(|made| {
        if made.get().is_none() {
            let _ = made.set(make(tab)?);
        }
        made.get().cloned()
    })
}

fn make(tab: &WebviewWindow) -> Option<Retained<NSPanel>> {
    let main = MainThreadMarker::new()?;
    // SAFETY: this is the tab's NSWindow, which lasts as long as Folio does, and
    // this is the main thread.
    let window = unsafe { tab.ns_window().ok()?.cast::<NSWindow>().as_ref()? };
    let page = window.contentView()?;
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(main),
        page.frame(),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: the panel is kept in `PANEL`, so closing it must not free it.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setTitle(&NSString::from_str(TITLE));
    panel.setLevel(NSFloatingWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    // Stays when another app is in front, and when Folio is hidden with Command-H.
    panel.setHidesOnDeactivate(false);
    panel.setCanHide(false);
    panel.setContentView(Some(&page));
    Some(panel)
}

/// Show the tab against the right edge of `screen`.
pub fn show(tab: &WebviewWindow, (width, height): (f64, f64), screen: &Monitor) {
    let (Some(panel), Some(main)) = (panel(tab), MainThreadMarker::new()) else { return };
    // Tauri measures down from the top of the first screen, and a Mac up from
    // its bottom.
    let Some(first) = NSScreen::screens(main).firstObject() else { return };
    let scale = screen.scale_factor();
    let area = screen.work_area();
    let right = (f64::from(area.position.x) + f64::from(area.size.width)) / scale;
    let top = (f64::from(area.position.y) + f64::from(area.size.height) * DOWN) / scale;
    let corner = NSPoint::new(right - width, first.frame().size.height - top - height);
    panel.setFrame_display(NSRect::new(corner, NSSize::new(width, height)), true);
    panel.orderFrontRegardless();
}

pub fn hide(tab: &WebviewWindow) {
    if let Some(panel) = panel(tab) {
        panel.orderOut(None);
    }
}
