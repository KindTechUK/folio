//! Recording from anywhere on Windows and macOS: puts the parts together.

use std::sync::Mutex;

use tauri::{AppHandle, Builder, Emitter, Listener, Manager, Wry};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

use super::{menu::MenuState, open_main, quit, StartedWith};
use crate::settings::{load_settings_in, save_settings_in, Settings, SettingsView};

mod edge_tab;
mod notices;
mod quick_actions;
mod shortcut;
mod tray;

pub use edge_tab::main_left;
pub use notices::notify;

#[derive(Default)]
struct Desktop {
    settings: Mutex<Settings>,
    shortcut: Mutex<shortcut::State>,
    tray: Mutex<tray::State>,
    tab: Mutex<edge_tab::State>,
    page: Mutex<Page>,
}

/// The app's page, which takes a moment to load: the icon and the shortcut work
/// before it does, and an event sent before it listens is lost.
#[derive(Default)]
struct Page {
    listening: bool,
    /// What was chosen before it listened, sent once it does.
    missed: Option<String>,
}

/// Before the app is built. `identifier` is the app's (Windows).
pub fn plugins(builder: Builder<Wry>, _identifier: &str) -> Builder<Wry> {
    #[cfg(windows)]
    quick_actions::set_app_id(_identifier);
    // First, so a second copy of Folio stops before it does anything.
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _| {
        // A task in Folio's Jump List, chosen while Folio runs (or starts).
        if let Some(command) = super::task_command(&args) {
            quick_actions::run(app, command);
        } else if !args.iter().any(|arg| arg == super::HIDDEN_ARG) {
            open_main(app);
        }
    }));
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_plugin_notification::init());
    builder
        // Before setup, which reads the settings into it: the single-instance
        // plugin can pass a task on while Folio is still starting.
        .manage(Desktop::default())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![super::HIDDEN_ARG]),
        ))
}

/// Read the settings and bring up the icon and the shortcut. Returns whether
/// Folio can be reached with its window hidden. A part that fails is logged and
/// left out: Folio still opens, and records from its window.
pub fn start(app: &AppHandle) -> bool {
    let settings =
        crate::library::data_dir(app).map(|dir| load_settings_in(&dir)).unwrap_or_default();
    app.state::<Desktop>().settings.lock().unwrap().clone_from(&settings);
    let handle = app.clone();
    app.listen("page-ready", move |_| {
        let missed = {
            let desktop = handle.state::<Desktop>();
            let mut page = desktop.page.lock().unwrap();
            page.listening = true;
            page.missed.take()
        };
        if let Some(command) = missed {
            let _ = handle.emit("tray-command", command);
        }
    });
    shortcut::set(app, &settings.shortcut);
    let icon = tray::create(app).inspect_err(|e| eprintln!("no Folio icon: {e}")).is_ok();
    edge_tab::start(app);
    quick_actions::start(app);
    refresh(app);
    // A Mac app without its icon still has the Dock's.
    icon || cfg!(target_os = "macos")
}

fn settings(app: &AppHandle) -> Settings {
    app.state::<Desktop>().settings.lock().unwrap().clone()
}

pub fn keep_in_tray(app: &AppHandle) -> bool {
    settings(app).keep_in_tray
}

/// Folio is quitting: leave what the taskbar offers when it isn't running.
pub fn exiting() {
    #[cfg(windows)]
    quick_actions::update(super::Phase::Idle);
}

/// Bring the icon, the tab and the quick actions up to date. Only asks the main
/// thread to do it: this is called from the recorder's threads, which must never
/// wait for the main thread (quitting makes the main thread wait for them).
pub fn refresh(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let status = super::status(&handle);
        let shortcut =
            handle.state::<Desktop>().shortcut.lock().unwrap().active.clone();
        tray::update(
            &handle,
            MenuState { phase: status.phase, elapsed_s: status.elapsed_s, shortcut },
        );
        edge_tab::update(&handle, &status);
        #[cfg(windows)]
        quick_actions::update(status.phase);
    });
}

/// Bring a window above every other app's, without needing macOS to agree to
/// put Folio in front.
#[cfg(target_os = "macos")]
pub fn raise(window: &tauri::WebviewWindow) {
    let raised = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(window) = raised.ns_window() {
            let window = window.cast::<objc2::runtime::AnyObject>();
            let _: () = unsafe { objc2::msg_send![window, orderFrontRegardless] };
        }
    });
}

/// Do what was chosen in Folio's menus or quick actions: `with` is where.
fn run(app: &AppHandle, command: &str, with: StartedWith) {
    match command {
        "start" => ask_to_start(app, with),
        "open" => open_main(app),
        "quit" => quit(app),
        _ => send(app, command),
    }
}

/// Ask the app's page to start recording.
fn ask_to_start(app: &AppHandle, with: StartedWith) {
    app.state::<super::Anywhere>().status.lock().unwrap().started_with = Some(with);
    send(app, "start");
}

fn send(app: &AppHandle, command: &str) {
    {
        let desktop = app.state::<Desktop>();
        let mut page = desktop.page.lock().unwrap();
        if !page.listening {
            page.missed = Some(command.into());
            return;
        }
    }
    let _ = app.emit("tray-command", command);
}

// ---------------------------------------------------------------------------
// The settings card
// ---------------------------------------------------------------------------

pub fn settings_view(app: &AppHandle) -> Option<SettingsView> {
    Some(view(app))
}

fn view(app: &AppHandle) -> SettingsView {
    let shortcut_taken = app.state::<Desktop>().shortcut.lock().unwrap().taken.clone();
    SettingsView { settings: settings(app), shortcut_taken }
}

/// The page is waiting for the keys of a new shortcut.
pub fn choosing_shortcut(app: &AppHandle, choosing: bool) {
    app.state::<Desktop>().shortcut.lock().unwrap().choosing = choosing;
}

pub fn apply_settings(app: &AppHandle, mut wanted: Settings) -> Result<SettingsView, String> {
    let before = settings(app);
    let login_changed = wanted.open_at_login != before.open_at_login;
    if login_changed {
        open_at_login(app, wanted.open_at_login)?;
    }
    // One that another app uses isn't taken: the one before it stays.
    if !shortcut::set(app, &wanted.shortcut) {
        wanted.shortcut.clone_from(&before.shortcut);
    }
    let saved = crate::library::data_dir(app).and_then(|dir| save_settings_in(&dir, &wanted));
    if let Err(e) = saved {
        // Put back what changed, so what is in force is what the card shows.
        shortcut::set(app, &before.shortcut);
        if login_changed {
            let _ = open_at_login(app, before.open_at_login);
        }
        return Err(e);
    }
    *app.state::<Desktop>().settings.lock().unwrap() = wanted;
    refresh(app);
    Ok(view(app))
}

fn open_at_login(app: &AppHandle, on: bool) -> Result<(), String> {
    let login = app.autolaunch();
    if on { login.enable() } else { login.disable() }
        .map_err(|e| format!("Folio couldn't change whether it opens by itself: {e}"))
}
