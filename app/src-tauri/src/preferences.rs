//! Choices someone made that aren't about recording from anywhere: which
//! microphone to record with, and when to delete old recordings. Kept in
//! `preferences.json` in Folio's data folder, which is used on every system
//! (`settings.json` is only read where Folio can record from anywhere, and its
//! card saves all of it back at once).

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

const FILE: &str = "preferences.json";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// The microphone to record with; none means the system default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microphone: Option<crate::microphone::Device>,
    /// Delete Folio's own recordings once they're this many days old (see
    /// [`crate::cleanup`]); none means keep them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_recordings_after_days: Option<u32>,
}

/// Held while the file is read, changed and written, so two changes at once
/// can't undo each other.
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The saved preferences. A missing or unreadable file gives the defaults:
/// a bad file must never stop Folio from recording.
pub(crate) fn load_in(data: &Path) -> Preferences {
    std::fs::read(data.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn load(app: &AppHandle) -> Preferences {
    crate::library::data_dir(app).map(|dir| load_in(&dir)).unwrap_or_default()
}

/// Change one thing and save, replacing the file in one step so a crash
/// leaves either the old preferences or the new ones.
pub(crate) fn update_in(data: &Path, change: impl FnOnce(&mut Preferences)) -> Result<(), String> {
    let _held = lock();
    let mut preferences = load_in(data);
    change(&mut preferences);
    let fail = |e: String| format!("cannot save your preferences: {e}");
    std::fs::create_dir_all(data).map_err(|e| fail(e.to_string()))?;
    let json = serde_json::to_vec_pretty(&preferences).map_err(|e| fail(e.to_string()))?;
    let tmp = data.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, json).map_err(|e| fail(e.to_string()))?;
    std::fs::rename(&tmp, data.join(FILE)).map_err(|e| fail(e.to_string()))
}

pub(crate) fn update(app: &AppHandle, change: impl FnOnce(&mut Preferences)) -> Result<(), String> {
    update_in(&crate::library::data_dir(app)?, change)
}
