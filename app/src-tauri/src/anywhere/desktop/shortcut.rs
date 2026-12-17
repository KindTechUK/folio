//! The shortcut that starts and stops recording from any app.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use super::{ask_to_start, send, Desktop};
use crate::anywhere::{status, Phase, StartedWith};

#[derive(Default)]
pub struct State {
    /// The shortcut Folio has.
    pub active: Option<String>,
    /// The last one it was refused.
    pub taken: Option<String>,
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
    let mut now = State { active: before, taken: None };
    match registered {
        Ok(()) => {
            if let Some(old) = now.active.replace(wanted.into()) {
                let _ = shortcuts.unregister(old.as_str());
            }
        }
        Err(e) => {
            eprintln!("the shortcut {wanted} can't be used: {e}");
            now.taken = Some(wanted.into());
        }
    }
    let used = now.taken.is_none();
    *state.shortcut.lock().unwrap() = now;
    used
}

fn pressed(app: &AppHandle) {
    match status(app).phase {
        Phase::Idle | Phase::Saved => ask_to_start(app, StartedWith::Shortcut),
        Phase::Recording | Phase::Paused => send(app, "stop"),
        // The transcript is still being made: too soon for another recording.
        Phase::Finishing => {}
    }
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
