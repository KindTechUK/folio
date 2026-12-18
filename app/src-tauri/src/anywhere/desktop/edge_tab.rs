//! The tab on the right edge of the screen while Folio records and another app
//! is in front. It's a small window of its own (`app/indicator.html`), made
//! when the first recording starts, so it costs nothing until then. After that
//! it's hidden and shown again: a Mac keeps some of every window ever made.

use std::time::Duration;

use tauri::utils::config::BackgroundThrottlingPolicy;
use tauri::{AppHandle, Emitter, Listener, Manager, Monitor, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use super::Desktop;
use crate::anywhere::{in_front, saved_seen, status, Phase, Status};

#[cfg(target_os = "macos")]
mod panel;
#[cfg(target_os = "macos")]
use panel::{hide, show};

const LABEL: &str = "indicator";
const TITLE: &str = "Folio recording";
/// How far down the screen the tab sits, clear of the window buttons most apps
/// have in the corner.
const DOWN: f64 = 0.3;
/// The widest and tallest the tab's page may ask to be.
const LARGEST: (f64, f64) = (400.0, 400.0);

#[derive(Default)]
pub struct State {
    /// The size its page asked for; `None` until the page has drawn itself.
    size: Option<(f64, f64)>,
    /// Being made, or it couldn't be: then it isn't tried again.
    making: bool,
    /// The screen Folio's window was last on. A hidden window is on none.
    screen: Option<Monitor>,
}

/// What the tab shows (`recording-status`).
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct TabStatus {
    phase: Phase,
    elapsed_s: u64,
    name: String,
}

#[derive(serde::Deserialize)]
struct Size {
    width: f64,
    height: f64,
}

fn state(app: &AppHandle) -> tauri::State<'_, Desktop> {
    app.state::<Desktop>()
}

fn tab(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LABEL)
}

/// Listen to the tab's page. It can only send events (capabilities/indicator.json).
pub fn start(app: &AppHandle) {
    let handle = app.clone();
    app.listen("indicator-ready", move |_| tell(&handle, &status(&handle)));
    let handle = app.clone();
    app.listen("indicator-size", move |event| {
        let Ok(size) = serde_json::from_str::<Size>(event.payload()) else { return };
        let size = (size.width.clamp(1.0, LARGEST.0), size.height.clamp(1.0, LARGEST.1));
        state(&handle).tab.lock().unwrap().size = Some(size);
        super::refresh(&handle);
    });
    let handle = app.clone();
    app.listen("indicator-done", move |_| saved_seen(&handle));
}

fn tell(app: &AppHandle, status: &Status) {
    let _ = app.emit_to(
        LABEL,
        "recording-status",
        TabStatus { phase: status.phase, elapsed_s: status.elapsed_s, name: status.name() },
    );
}

/// Folio's window is no longer in front. Wait a moment before showing the tab:
/// moving between parts of Folio's own window can look like leaving it.
pub fn main_left(app: &AppHandle) {
    let screen = app.get_webview_window("main").and_then(|w| w.current_monitor().ok().flatten());
    if screen.is_some() {
        state(app).tab.lock().unwrap().screen = screen;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        super::refresh(&app);
    });
}

/// Bring the tab up to date. Main thread only.
pub fn update(app: &AppHandle, status: &Status) {
    let Some(tab) = tab(app) else {
        if status.phase != Phase::Idle {
            make(app);
        }
        return;
    };
    tell(app, status);
    if status.phase == Phase::Idle {
        hide(&tab);
        // Next time, wait until its page has drawn what is new.
        state(app).tab.lock().unwrap().size = None;
        return;
    }
    let (size, screen) = {
        let state = state(app);
        let tab = state.tab.lock().unwrap();
        (tab.size, tab.screen.clone())
    };
    let screen = screen.or_else(|| tab.primary_monitor().ok().flatten());
    match (size, screen) {
        (Some(size), Some(screen)) if !in_front(app) => show(&tab, size, &screen),
        _ => hide(&tab),
    }
}

/// Make the tab's window, hidden until its page has drawn itself. On a thread
/// of its own: on Windows, making a window from the main thread can lock up.
fn make(app: &AppHandle) {
    if std::mem::replace(&mut state(app).tab.lock().unwrap().making, true) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let tab = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("indicator.html".into()))
            .title(TITLE)
            .inner_size(100.0, 40.0)
            // Narrower than Windows otherwise lets a window be.
            .min_inner_size(1.0, 1.0)
            .decorations(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .visible(false)
            // Its buttons work on the first click, with another app in front.
            .accept_first_mouse(true)
            // Keeps counting while another window covers it.
            .background_throttling(BackgroundThrottlingPolicy::Disabled);
        // Rounded on Windows. On a Mac a see-through window needs a private
        // Apple API, so the tab is a plain rectangle there.
        #[cfg(windows)]
        let tab = tab.transparent(true).shadow(false);
        if let Err(e) = tab.build() {
            // It would fail again, and again, for as long as Folio records.
            eprintln!("no recording tab: {e}");
            return;
        }
        state(&app).tab.lock().unwrap().making = false;
        // The recording may have ended while the window was being made.
        super::refresh(&app);
    });
}

#[cfg(windows)]
fn handle(tab: &WebviewWindow) -> Option<windows::Win32::Foundation::HWND> {
    tab.hwnd().ok().map(|hwnd| windows::Win32::Foundation::HWND(hwnd.0))
}

/// Show the tab against the right edge of `screen` without taking the keyboard
/// from the app in front. Tauri's own `show` would take it.
#[cfg(windows)]
fn show(tab: &WebviewWindow, (width, height): (f64, f64), screen: &Monitor) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    let Some(window) = handle(tab) else { return };
    let scale = screen.scale_factor();
    let area = screen.work_area();
    let (width, height) = ((width * scale).ceil() as i32, (height * scale).ceil() as i32);
    let x = area.position.x + area.size.width as i32 - width;
    let y = area.position.y + (f64::from(area.size.height) * DOWN) as i32;
    unsafe {
        // First onto the right screen: Windows resizes a window that moves to
        // one with a different scale.
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// Not Tauri's `hide`: it doesn't know the window was shown.
#[cfg(windows)]
fn hide(tab: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    if let Some(window) = handle(tab) {
        let _ = unsafe { ShowWindow(window, SW_HIDE) };
    }
}
