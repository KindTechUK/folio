//! What someone chose under "Recording from anywhere" in Models & settings,
//! kept in `settings.json` in Folio's data folder. Nothing here is about a
//! recording or its transcript.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

// Linux has no tray yet, so nothing there reads or writes the settings.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
const FILE: &str = "settings.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Windows: closing the window leaves Folio in the tray. Folio always stays
    /// while it records.
    pub keep_in_tray: bool,
    /// Mac: show Folio's icon in the menu bar.
    pub show_in_menu_bar: bool,
    pub open_at_login: bool,
    /// Starts or stops recording from any app. Written the Windows way on every
    /// system: on a Mac, "Ctrl+Alt+R" is Control-Option-R.
    pub shortcut: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keep_in_tray: false,
            show_in_menu_bar: true,
            open_at_login: false,
            shortcut: "Ctrl+Alt+R".into(),
        }
    }
}

/// The saved settings. A missing or unreadable file gives the defaults: a bad
/// settings file must never stop Folio from opening.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn load_settings_in(data: &Path) -> Settings {
    std::fs::read(data.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Save the settings, replacing the file in one step so a crash leaves either
/// the old ones or the new ones.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn save_settings_in(data: &Path, settings: &Settings) -> Result<(), String> {
    let fail = |e: String| format!("cannot save Folio's settings: {e}");
    std::fs::create_dir_all(data).map_err(|e| fail(e.to_string()))?;
    let json = serde_json::to_vec_pretty(settings).map_err(|e| fail(e.to_string()))?;
    let tmp = data.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, json).map_err(|e| fail(e.to_string()))?;
    std::fs::rename(&tmp, data.join(FILE)).map_err(|e| fail(e.to_string()))
}

/// What the settings card shows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    #[serde(flatten)]
    pub settings: Settings,
    /// The shortcut another app already uses, when Folio couldn't have it.
    pub shortcut_taken: Option<String>,
}

/// The settings, or `None` where Folio can't record from anywhere (Linux).
#[tauri::command]
pub fn get_settings(app: AppHandle) -> Option<SettingsView> {
    crate::anywhere::settings_view(&app)
}

/// Apply and save changed settings. Returns what is now in force: a shortcut
/// another app already uses is not taken, and the one before it stays.
#[tauri::command]
pub async fn set_settings(app: AppHandle, settings: Settings) -> Result<SettingsView, String> {
    tauri::async_runtime::spawn_blocking(move || crate::anywhere::apply_settings(&app, settings))
        .await
        .map_err(|e| format!("settings task failed: {e}"))?
}

/// The card is waiting for the keys of a new shortcut (`choosing`), or has
/// stopped. Meanwhile, pressing the one Folio has in its window doesn't record.
#[tauri::command]
pub fn choose_shortcut(app: AppHandle, choosing: bool) {
    crate::anywhere::choosing_shortcut(&app, choosing);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("folio-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folio_keeps_nothing_running_until_asked_to() {
        let dir = folder("defaults");

        let settings = load_settings_in(&dir);

        assert!(!settings.keep_in_tray);
        assert!(!settings.open_at_login);
        assert_eq!(settings.shortcut, "Ctrl+Alt+R");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_settings_are_read_back() {
        let dir = folder("round-trip");
        let chosen = Settings {
            keep_in_tray: true,
            show_in_menu_bar: false,
            open_at_login: true,
            shortcut: "Ctrl+Shift+F9".into(),
        };

        save_settings_in(&dir, &chosen).unwrap();

        assert_eq!(load_settings_in(&dir), chosen);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults() {
        let dir = folder("corrupt");
        std::fs::write(dir.join("settings.json"), b"{\"keepInTray\": tr").unwrap();

        assert_eq!(load_settings_in(&dir).shortcut, "Ctrl+Alt+R");
        assert!(!load_settings_in(&dir).keep_in_tray);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
