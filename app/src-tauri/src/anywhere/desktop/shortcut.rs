//! The shortcut that starts and stops recording from any app.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use super::{send, Desktop};
use crate::anywhere::{in_front, Anywhere, Phase, StartedWith};

#[derive(Default)]
pub struct State {
    /// The shortcut Folio has.
    pub active: Option<String>,
    /// The last one it was refused.
    pub taken: Option<String>,
    /// Folio's window is waiting for the keys of a new one.
    pub choosing: bool,
}

/// Use `wanted` from now on. Returns false, keeping the shortcut Folio already
/// has, when another app uses `wanted`.
pub fn set(app: &AppHandle, wanted: &str) -> bool {
    let state = app.state::<Desktop>();
    let before = state.shortcut.lock().unwrap().active.clone();
    if before.as_deref() == Some(wanted) {
        state.shortcut.lock().unwrap().taken = None;
        return true;
    }
    let shortcuts = app.global_shortcut();
    let registered = shortcuts.on_shortcut(wanted, |app, _, event| {
        if event.state() == ShortcutState::Pressed {
            pressed(app);
        }
    });
    let mut active = before;
    let mut taken = None;
    match registered {
        Ok(()) => {
            if let Some(old) = active.replace(wanted.into()) {
                let _ = shortcuts.unregister(old.as_str());
            }
        }
        Err(e) => {
            eprintln!("the shortcut {wanted} can't be used: {e}");
            taken = Some(wanted.into());
        }
    }
    let used = taken.is_none();
    let mut state = state.shortcut.lock().unwrap();
    (state.active, state.taken) = (active, taken);
    used
}

fn pressed(app: &AppHandle) {
    // Pressed to be the new shortcut: not to record.
    if app.state::<Desktop>().shortcut.lock().unwrap().choosing && in_front(app) {
        return;
    }
    let command = {
        let anywhere = app.state::<Anywhere>();
        let mut status = anywhere.status.lock().unwrap();
        match status.phase {
            Phase::Idle | Phase::Saved => match status.started_with.take() {
                // Asked for a moment ago and still starting (the microphone
                // takes a moment to open): this press stops it.
                Some(_) => "stop",
                None => {
                    status.started_with = Some(StartedWith::Shortcut);
                    "start"
                }
            },
            Phase::Recording | Phase::Paused => "stop",
            // The transcript is still being made: too soon for another recording.
            Phase::Finishing => return,
        }
    };
    send(app, command);
}

/// A shortcut as people on this system write it: "Ctrl+Alt+R", or "⌃⌥R" on a
/// Mac.
pub fn words(shortcut: &str) -> String {
    if !cfg!(target_os = "macos") {
        return shortcut.into();
    }
    shortcut
        .split('+')
        .map(|key| match key {
            "Ctrl" => "⌃",
            "Alt" => "⌥",
            "Shift" => "⇧",
            "Super" => "⌘",
            key => key,
        })
        .collect()
}
