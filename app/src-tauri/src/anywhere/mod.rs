//! Recording without opening Folio, on Windows and macOS: the icon in the tray
//! or menu bar, the shortcut that works in any app, the tab on the edge of the
//! screen, the quick actions on right-clicking Folio in the taskbar or the Dock,
//! and notifications.
//!
//! The recorder and the library say what is happening ([`recording_started`],
//! [`finishing`], [`transcript_saved`]…); this module keeps that in one
//! [`Status`] and brings the icon, the tab, the quick actions and the
//! notifications up to date.
//!
//! Recording itself is always run by the app's page, which also saves the
//! transcript. Whatever someone chooses here is sent to it as a `tray-command`
//! event: "start", "pause", "resume" or "stop", and "import" from the quick
//! actions. The tab sends "open" the same way. Both "open" and "import" bring up
//! Folio's window here. The page says `page-ready` once it listens, and
//! `start-declined` when it can't start a recording asked for from here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, Manager};

pub mod menu;

// Everything that touches the desktop. Linux has none of it, so that closing
// the window there never hides it somewhere it can't be reached: many Linux
// desktops show no tray.
#[cfg(any(windows, target_os = "macos"))]
mod desktop;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "none.rs"]
mod desktop;

pub use desktop::{apply_settings, choosing_shortcut, exiting, plugins, settings_view};

/// What a notification is about.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub enum Notice {
    Started(StartedWith),
    /// Its window was closed while recording.
    StillRecording,
    Saved { session: String },
}

/// Sent to Folio when it's opened at login: start with no window.
pub const HIDDEN_ARG: &str = "--hidden";

/// What Folio is started with by each task in its Jump List (Windows), and the
/// `tray-command` that asks for.
#[cfg_attr(not(windows), allow(dead_code))]
const TASK_ARGS: [(&str, &str); 5] = [
    ("--start-recording", "start"),
    ("--import-recordings", "import"),
    ("--pause-recording", "pause"),
    ("--resume-recording", "resume"),
    ("--stop-recording", "stop"),
];

/// What a Jump List task asks for, from the arguments Folio was started with.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn task_command(args: impl IntoIterator<Item = impl AsRef<str>>) -> Option<&'static str> {
    args.into_iter().find_map(|arg| {
        TASK_ARGS.iter().find(|(task, _)| *task == arg.as_ref()).map(|(_, command)| *command)
    })
}

/// The argument a Jump List task starts Folio with to ask for `command`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn task_arg(command: &str) -> Option<&'static str> {
    TASK_ARGS.iter().find(|(_, asks)| *asks == command).map(|(arg, _)| *arg)
}

/// What Folio is doing with a recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Recording,
    Paused,
    /// Stopped, and its transcript isn't saved yet.
    Finishing,
    /// Its transcript was saved while Folio's window wasn't in front.
    Saved,
}

impl Phase {
    /// Folio has work it would lose by quitting now.
    pub fn busy(self) -> bool {
        matches!(self, Phase::Recording | Phase::Paused | Phase::Finishing)
    }
}

/// What a recording was started with, when that wasn't Folio's own window.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub enum StartedWith {
    Icon,
    Shortcut,
    /// Right-clicking Folio in the taskbar or the Dock.
    QuickAction,
}

/// The current recording, or the one that just ended.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    pub audio_path: String,
    /// Whole seconds recorded.
    pub elapsed_s: u64,
    started_with: Option<StartedWith>,
}

impl Status {
    /// The recording's name as people read it: "Recording 17 Dec 15:10" for
    /// `Recording 2026-12-17 15-10-00.wav`.
    pub fn name(&self) -> String {
        let stem = std::path::Path::new(&self.audio_path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Recordings started in the same second end in " (2)".
        let started = stem.split(" (").next().unwrap_or_default();
        chrono::NaiveDateTime::parse_from_str(started, crate::recorder::NAME_FORMAT)
            .map(|at| at.format("Recording %-d %b %H:%M").to_string())
            .unwrap_or(stem)
    }
}

#[derive(Default)]
pub struct Anywhere {
    status: Mutex<Status>,
    /// Folio's window is the one being used.
    in_front: AtomicBool,
}

/// The current status. Never hold its lock while calling Tauri: the main thread
/// takes the same lock.
pub fn status(app: &AppHandle) -> Status {
    app.state::<Anywhere>().status.lock().unwrap().clone()
}

fn change<T>(app: &AppHandle, edit: impl FnOnce(&mut Status) -> T) -> T {
    let result = edit(&mut app.state::<Anywhere>().status.lock().unwrap());
    desktop::refresh(app);
    result
}

pub fn in_front(app: &AppHandle) -> bool {
    app.state::<Anywhere>().in_front.load(Ordering::Relaxed)
}

/// Set everything up once the app is ready, and show Folio's window unless it
/// was opened at login.
pub fn start(app: &AppHandle) {
    let handle = app.clone();
    app.listen("tray-command", move |event| {
        // Import: the page opens the file picker on its import card.
        let opens = serde_json::from_str::<String>(event.payload())
            .is_ok_and(|command| matches!(command.as_str(), "open" | "import"));
        if opens {
            open_main(&handle);
        }
    });
    // No speech model yet, or a transcript is being made: Folio's window says why.
    let handle = app.clone();
    app.listen("start-declined", move |_| {
        change(&handle, |s| s.started_with = None);
        open_main(&handle);
    });
    // The microphone went, or the audio stopped being saved. Only Folio's window
    // says so, and the icon and the tab still say Recording: bring it up.
    let handle = app.clone();
    app.listen("record-error", move |_| {
        if !in_front(&handle) {
            // Never from the recorder's threads (see `desktop::refresh`).
            let main = handle.clone();
            let _ = handle.run_on_main_thread(move || open_main(&main));
        }
    });
    let at_login = std::env::args().any(|arg| arg == HIDDEN_ARG);
    if !(desktop::start(app) && at_login) {
        if let Some(main) = main_window(app) {
            let _ = main.show();
        }
    }
}

// ---------------------------------------------------------------------------
// What the recorder and the library report
// ---------------------------------------------------------------------------

pub fn recording_started(app: &AppHandle, audio_path: &str) {
    let with = change(app, |s| {
        let with = s.started_with.take();
        *s = Status { phase: Phase::Recording, audio_path: audio_path.into(), ..Status::default() };
        with
    });
    if let Some(with) = with.filter(|_| !in_front(app)) {
        desktop::notify(app, Notice::Started(with));
    }
}

/// Recording couldn't start. Folio's window says why, so open it if recording
/// was started from somewhere else.
pub fn start_failed(app: &AppHandle) {
    if change(app, |s| s.started_with.take()).is_some() {
        open_main(app);
    }
}

/// The recording has `elapsed_s` seconds of audio. Said several times a second:
/// the icon and the tab change only with the whole seconds.
pub fn elapsed(app: &AppHandle, elapsed_s: f64) {
    let elapsed_s = elapsed_s as u64;
    let changed = {
        let anywhere = app.state::<Anywhere>();
        let mut status = anywhere.status.lock().unwrap();
        let changed = matches!(status.phase, Phase::Recording | Phase::Paused)
            && status.elapsed_s != elapsed_s;
        if changed {
            status.elapsed_s = elapsed_s;
        }
        changed
    };
    if changed {
        desktop::refresh(app);
    }
}

pub fn paused(app: &AppHandle) {
    change(app, |s| s.phase = Phase::Paused);
}

pub fn resumed(app: &AppHandle) {
    change(app, |s| s.phase = Phase::Recording);
}

/// Stop was chosen: the transcript is being made.
pub fn finishing(app: &AppHandle) {
    change(app, |s| s.phase = Phase::Finishing);
}

/// The recording was discarded.
pub fn discarded(app: &AppHandle) {
    change(app, |s| s.phase = Phase::Idle);
}

/// No transcript was made or saved. Folio's window says why.
pub fn finish_failed(app: &AppHandle) {
    change(app, |s| s.phase = Phase::Idle);
    if !in_front(app) {
        open_main(app);
    }
}

/// The transcript `session` was saved (or couldn't be). Only the first save
/// after Stop is news: editing a transcript saves it again each time.
pub fn transcript_saved(app: &AppHandle, session: &str, audio_path: &str, saved: bool) {
    let current = status(app);
    if current.phase != Phase::Finishing || !same_recording(&current.audio_path, audio_path) {
        return;
    }
    if !saved {
        return finish_failed(app);
    }
    let seen = in_front(app);
    change(app, |s| s.phase = if seen { Phase::Idle } else { Phase::Saved });
    if !seen {
        desktop::notify(app, Notice::Saved { session: session.into() });
    }
}

/// Recording more into a transcript opens its recording by its resolved path,
/// which isn't always how the transcript has it: on Windows it gains `\\?\`.
fn same_recording(a: &str, b: &str) -> bool {
    let resolved = |path: &str| std::path::Path::new(path).canonicalize().ok();
    a == b || resolved(a).is_some_and(|path| resolved(b) == Some(path))
}

// ---------------------------------------------------------------------------
// Folio's window
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Os {
    Windows,
    Mac,
    Linux,
}

const OS: Os = if cfg!(windows) {
    Os::Windows
} else if cfg!(target_os = "macos") {
    Os::Mac
} else {
    Os::Linux
};

/// What closing Folio's window does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CloseAction {
    /// Put the window away; Folio carries on in the tray or menu bar.
    Hide,
    Quit,
    /// Recording, with nowhere to carry on from: ask, as quitting does.
    Ask,
}

pub fn close_action(recording: bool, keep_in_tray: bool, os: Os) -> CloseAction {
    match os {
        // Closing a window never quits a Mac app; the Dock icon brings it back.
        Os::Mac => CloseAction::Hide,
        Os::Windows if recording || keep_in_tray => CloseAction::Hide,
        Os::Linux if recording => CloseAction::Ask,
        Os::Windows | Os::Linux => CloseAction::Quit,
    }
}

/// Folio's window was asked to close. Hides it if that's what closing does now.
pub fn main_closing(app: &AppHandle) -> CloseAction {
    let phase = status(app).phase;
    let action = close_action(phase.busy(), desktop::keep_in_tray(app), OS);
    match action {
        CloseAction::Hide => {
            if let Some(main) = main_window(app) {
                hide_main(&main);
            }
            main_focused(app, false);
            if matches!(phase, Phase::Recording | Phase::Paused) {
                desktop::notify(app, Notice::StillRecording);
            }
        }
        // Said outright: the tab is a window too, and while there is a window
        // Folio keeps running.
        CloseAction::Quit => app.exit(0),
        CloseAction::Ask => {}
    }
    action
}

pub fn main_focused(app: &AppHandle, focused: bool) {
    app.state::<Anywhere>().in_front.store(focused, Ordering::Relaxed);
    if focused {
        // Folio's window shows the transcript now.
        saved_seen(app);
    } else {
        desktop::main_left(app);
    }
}

/// The transcript just saved has been seen, so the tab has done its job.
fn saved_seen(app: &AppHandle) {
    change(app, |s| {
        if s.phase == Phase::Saved {
            s.phase = Phase::Idle;
        }
    });
}

pub fn open_main(app: &AppHandle) {
    if let Some(main) = main_window(app) {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
        // macOS can refuse to put another app in front. Bring the window above
        // the others anyway, since it may be asking something.
        #[cfg(target_os = "macos")]
        desktop::raise(&main);
    }
}

/// Run the app's commands for Folio's own window only. Tauri otherwise lets any
/// window call them, whatever its capability says, and the tab on the edge of the
/// screen needs none.
pub fn main_window_only(
    commands: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        if invoke.message.webview_ref().label() == "main" {
            return commands(invoke);
        }
        invoke.resolver.reject("Only Folio's own window can do this.");
        true
    }
}

fn main_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.get_webview_window("main")
}

fn hide_main(main: &tauri::WebviewWindow) {
    // A full-screen Mac window has a desktop of its own, which would be left
    // behind empty: leave full screen first, and hide once that's done.
    #[cfg(target_os = "macos")]
    if main.is_fullscreen().unwrap_or(false) {
        let _ = main.set_fullscreen(false);
        let main = main.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let _ = main.hide();
        });
        return;
    }
    let _ = main.hide();
}

/// Quit, unless that would lose a recording: then Folio's window asks first.
fn quit(app: &AppHandle) {
    if status(app).phase.busy() {
        open_main(app);
        let _ = app.emit("quit-requested", ());
    } else {
        app.exit(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_recognised_by_its_resolved_path_too() {
        // Resolving a path changes it: on Windows it gains `\\?\`, and this
        // folder's becomes `/private/var/…` on a Mac.
        let file = crate::models::tests::unique_tmp("same-recording").with_extension("wav");
        std::fs::write(&file, b"").unwrap();
        let (as_saved, resolved) = (file.to_str().unwrap(), file.canonicalize().unwrap());
        let same = same_recording(resolved.to_str().unwrap(), as_saved);
        std::fs::remove_file(&file).unwrap();
        assert!(same);
        assert!(!same_recording(as_saved, "Recording 2026-12-17 15-10-00.wav"));
    }

    #[test]
    fn a_jump_list_task_asks_for_what_its_argument_says() {
        let exe = r"C:\Program Files\Folio\Folio.exe";
        assert_eq!(task_command([exe, "--start-recording"]), Some("start"));
        assert_eq!(task_command([exe, "--import-recordings"]), Some("import"));
        assert_eq!(task_command([exe, "--start"]), None);
        assert_eq!(task_command([exe]), None);
    }

    #[test]
    fn closing_the_window_while_recording_hides_it() {
        assert_eq!(close_action(true, false, Os::Windows), CloseAction::Hide);
        assert_eq!(close_action(true, false, Os::Mac), CloseAction::Hide);
    }

    #[test]
    fn closing_the_window_on_windows_quits_unless_folio_is_kept_in_the_tray() {
        assert_eq!(close_action(false, false, Os::Windows), CloseAction::Quit);
        assert_eq!(close_action(false, true, Os::Windows), CloseAction::Hide);
    }

    #[test]
    fn closing_the_window_on_a_mac_hides_it() {
        assert_eq!(close_action(false, false, Os::Mac), CloseAction::Hide);
    }
}
