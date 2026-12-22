//! Small JSON files Folio keeps for itself, such as someone's settings.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;

/// What `path` holds. A missing or unreadable file gives the default.
pub(crate) fn read_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Save `value`, replacing the file in one step so a crash leaves either the
/// old contents or the new ones. Makes the folder if it isn't there.
pub(crate) fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}
