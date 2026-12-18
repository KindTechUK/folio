//! Linux: Folio records only from its own window, as it always has.

use tauri::{AppHandle, Builder, Wry};

use super::StartedWith;
use crate::settings::{Settings, SettingsView};

#[allow(dead_code)] // Nothing here posts them.
pub enum Notice {
    Started(StartedWith),
    StillRecording,
    Saved { session: String },
}

pub fn plugins(builder: Builder<Wry>) -> Builder<Wry> {
    builder
}

/// Whether Folio can be reached with its window hidden.
pub fn start(_app: &AppHandle) -> bool {
    false
}

pub fn refresh(_app: &AppHandle) {}

pub fn main_left(_app: &AppHandle) {}

pub fn notify(_app: &AppHandle, _notice: Notice) {}

pub fn keep_in_tray(_app: &AppHandle) -> bool {
    false
}

pub fn choosing_shortcut(_app: &AppHandle, _choosing: bool) {}

pub fn settings_view(_app: &AppHandle) -> Option<SettingsView> {
    None
}

pub fn apply_settings(_app: &AppHandle, _settings: Settings) -> Result<SettingsView, String> {
    Err("Recording from anywhere isn't available on this system.".into())
}
