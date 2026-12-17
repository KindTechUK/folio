//! Data-at-rest helpers: volume-encryption status + "Delete transcript and audio".
//!
//! A firm running client-confidential matters can (a) be warned when the
//! storage volume is NOT confirmed encrypted (BitLocker on Windows) and (b)
//! delete a transcript together with its source recording. The engine writes no
//! temp files; the recorder writes the recording itself and, until its
//! transcript is saved, its notes and record log beside it (`recorder.rs`).
//!
//! Everything is network-free. [`volume_encryption_status_in`] and
//! [`delete_transcript_authorized_in`] are the unit-tested cores (never panic); the
//! `#[tauri::command]` wrappers add platform paths and native confirmation.
//! Encryption checks fail SOFT (`Unknown`, never an app error).

use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// Whether the volume holding Folio's library is encrypted.
///
/// Produced only by the Windows BitLocker reading (and the unit tests); on
/// non-Windows the command wrapper reports `"unsupported"` without reading, so
/// allow dead-code there to keep dev builds clean.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptionState {
    Encrypted,
    Unencrypted,
    Unknown,
}

impl EncryptionState {
    /// Stable string the frontend keys its banner on.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn as_str(self) -> &'static str {
        match self {
            EncryptionState::Encrypted => "encrypted",
            EncryptionState::Unencrypted => "unencrypted",
            EncryptionState::Unknown => "unknown",
        }
    }
}

/// Encryption status surfaced to the UI: a `state` string
/// (`"encrypted" | "unencrypted" | "unknown" | "unsupported"`) plus a
/// human-readable `detail`.
#[derive(Debug, Clone, Serialize)]
pub struct EncryptionStatus {
    pub state: String,
    pub detail: String,
}

/// One failed deletion: the path and why it could not be removed.
#[derive(Debug, Clone, Serialize)]
pub struct DeleteFailure {
    pub path: String,
    pub error: String,
}

/// Outcome of a "Delete transcript and audio" request: paths removed (or already gone) vs. paths
/// that genuinely failed to delete.
#[derive(Debug, Clone, Serialize)]
pub struct DeleteReport {
    pub deleted: Vec<String>,
    pub failed: Vec<DeleteFailure>,
}

/// For each path: if it exists, remove the file
/// (`remove_file`); a path that is already gone counts as `deleted` (idempotent,
/// not a failure); anything that genuinely fails to remove lands in `failed`
/// with its error string. Never panics.
pub fn delete_paths(paths: &[String]) -> DeleteReport {
    let mut deleted = Vec::new();
    let mut failed = Vec::new();

    for path in paths {
        let p = std::path::Path::new(path);
        if !p.exists() {
            // Already gone — the file is absent, which is the goal.
            deleted.push(path.clone());
            continue;
        }
        match std::fs::remove_file(p) {
            Ok(()) => deleted.push(path.clone()),
            Err(e) => failed.push(DeleteFailure {
                path: path.clone(),
                error: e.to_string(),
            }),
        }
    }

    DeleteReport { deleted, failed }
}

/// The kinds of recording Folio's file pickers offer.
pub(crate) const AUDIO_EXTENSIONS: &[&str] = &["wav", "m4a", "mp3", "flac", "mp4", "mov", "aac", "ogg"];

/// Folio's own file picker for recordings: the kinds in [`AUDIO_EXTENSIONS`].
pub(crate) fn recording_picker(app: &tauri::AppHandle) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    app.dialog().file().add_filter("Audio", AUDIO_EXTENSIONS)
}

/// Where a recording chosen in [`recording_picker`] is on disk.
pub(crate) fn chosen_recording(file: tauri_plugin_dialog::FilePath) -> Result<PathBuf, String> {
    file.into_path()
        .map_err(|error| format!("selected recording is not a local file: {error}"))
}

const APPROVED_RECORDINGS_FILE: &str = ".approved-recordings";

pub(crate) fn approved_recordings_in(library_dir: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let path = library_dir.join(APPROVED_RECORDINGS_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => {
            return Err(format!(
                "cannot read approved-recordings registry {}: {error}",
                path.display()
            ))
        }
    };
    serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "approved-recordings registry {} is invalid: {error}",
            path.display()
        )
    })
}

pub(crate) fn write_approved_recordings_in(
    library_dir: &Path,
    recordings: &BTreeSet<PathBuf>,
) -> Result<(), String> {
    std::fs::create_dir_all(library_dir).map_err(|error| {
        format!(
            "cannot create library dir {}: {error}",
            library_dir.display()
        )
    })?;
    let path = library_dir.join(APPROVED_RECORDINGS_FILE);
    let tmp = library_dir.join(format!("{APPROVED_RECORDINGS_FILE}.tmp"));
    let bytes = serde_json::to_vec_pretty(recordings)
        .map_err(|error| format!("cannot serialize approved recordings: {error}"))?;
    std::fs::write(&tmp, bytes)
        .map_err(|error| format!("cannot write {}: {error}", tmp.display()))?;
    std::fs::rename(&tmp, &path)
        .map_err(|error| format!("cannot finalize {}: {error}", path.display()))
}

/// Persist the exact canonical file selected by the backend-owned native file
/// picker. Renderer-provided paths never enter this registry. Symlinks are
/// rejected so later confirmation and deletion refer to the same filesystem
/// entry the user selected.
pub fn approve_recording_in(library_dir: &Path, path: &Path) -> Result<PathBuf, String> {
    let mut approved = approve_recordings_in(library_dir, [path.to_path_buf()])?;
    Ok(approved.remove(0))
}

/// [`approve_recording_in`] for several files picked together, with one write
/// of the registry. Approves none of them if any is refused.
fn approve_recordings_in(
    library_dir: &Path,
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let canonical = paths
        .into_iter()
        .map(|path| canonical_recording(&path))
        .collect::<Result<Vec<_>, _>>()?;
    let mut approved = approved_recordings_in(library_dir)?;
    approved.extend(canonical.iter().cloned());
    write_approved_recordings_in(library_dir, &approved)?;
    Ok(canonical)
}

/// A Windows path without the `\\?\` prefix of a canonical one, as people and
/// Explorer write it (`\\?\C:\x` is `C:\x`, `\\?\UNC\server\share` is
/// `\\server\share`), and whether it had one. Other paths come back as they are.
pub(crate) fn plain_path(path: &str) -> (bool, String) {
    match (path.strip_prefix(r"\\?\UNC\"), path.strip_prefix(r"\\?\")) {
        (Some(share), _) => (true, format!(r"\\{share}")),
        (None, Some(rest)) => (true, rest.to_string()),
        (None, None) => (false, path.to_string()),
    }
}

pub(crate) fn canonical_recording(path: &Path) -> Result<PathBuf, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        format!(
            "cannot inspect selected recording {}: {error}",
            path.display()
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "refusing to approve a symlink recording path: {}",
            path.display()
        ));
    }
    let canonical = path.canonicalize().map_err(|error| {
        format!(
            "cannot resolve selected recording {}: {error}",
            path.display()
        )
    })?;
    if !canonical.is_file() {
        return Err(format!(
            "selected recording is not a regular file: {}",
            canonical.display()
        ));
    }
    Ok(canonical)
}

/// Re-authorize a recording saved by an older release. The user must select
/// the exact same canonical regular file in a new backend-owned native dialog;
/// choosing any sibling or replacement path fails closed.
pub fn reauthorize_recording_in(
    library_dir: &Path,
    expected: &Path,
    selected: &Path,
) -> Result<PathBuf, String> {
    let expected = canonical_recording(expected)?;
    let selected = canonical_recording(selected)?;
    if selected != expected {
        return Err(format!(
            "The selected file is not this transcript's recording: {}",
            expected.display()
        ));
    }
    let mut approved = approved_recordings_in(library_dir)?;
    approved.insert(expected.clone());
    write_approved_recordings_in(library_dir, &approved)?;
    Ok(expected)
}

pub(crate) fn recording_is_approved_in(library_dir: &Path, path: &Path) -> Result<bool, String> {
    let canonical = canonical_recording(path)?;
    Ok(approved_recordings_in(library_dir)?.contains(&canonical))
}

pub(crate) fn forget_approved_recording_in(library_dir: &Path, path: &Path) {
    let Ok(mut approved) = approved_recordings_in(library_dir) else {
        return;
    };
    if approved.remove(path) {
        let _ = write_approved_recordings_in(library_dir, &approved);
    }
}

/// Delete the audio path recorded by a backend-owned saved session, but only
/// when it resolves to the exact canonical file previously approved by the
/// backend-owned native picker. This permits recordings on external drives and
/// in arbitrary folders without making the command an arbitrary file-removal
/// primitive. Symlink paths are always rejected.
pub fn delete_transcript_authorized_in<F>(
    library_dir: &Path,
    id: &str,
    authorize: F,
) -> Result<DeleteReport, String>
where
    F: FnOnce(Option<&Path>, bool) -> bool,
{
    let session = crate::library::read_session_in(library_dir, id)?;
    let audio_path = session
        .get("audioPath")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if audio_path.is_empty() {
        if !authorize(None, false) {
            return Err("Deletion was cancelled.".to_string());
        }
        crate::library::delete_session_in(library_dir, id)?;
        return Ok(DeleteReport {
            deleted: Vec::new(),
            failed: Vec::new(),
        });
    }

    let audio = Path::new(audio_path);
    if !audio.exists() {
        if !authorize(Some(audio), false) {
            return Err("Deletion was cancelled.".to_string());
        }
        // Notes or a record log that a crash or an earlier failed delete left
        // beside a recording.
        let _guard = crate::recorder::notes_lock();
        let leftovers: Vec<String> = crate::recorder::files_beside(library_dir, audio)
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let mut report = delete_paths(&leftovers);
        if !report.failed.is_empty() {
            return Ok(report); // keep the transcript so deletion can be retried
        }
        forget_approved_recording_in(library_dir, audio);
        crate::library::delete_session_in(library_dir, id)?;
        report.deleted.insert(0, audio_path.to_string());
        return Ok(report);
    }

    let metadata = std::fs::symlink_metadata(audio)
        .map_err(|error| format!("cannot inspect saved audio path {audio_path:?}: {error}"))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "Refusing to delete a recording that is a symbolic link: {}",
            audio.display()
        ));
    }
    let canonical_audio = audio
        .canonicalize()
        .map_err(|e| format!("cannot resolve saved audio path {audio_path:?}: {e}"))?;
    let approved = approved_recordings_in(library_dir)?;
    if !approved.contains(&canonical_audio) {
        return Err(format!(
            "refusing to delete a recording not approved by the native picker: {}",
            canonical_audio.display()
        ));
    }
    if !canonical_audio.is_file() {
        return Err(format!(
            "The saved recording is not a regular file: {}",
            canonical_audio.display()
        ));
    }
    if !authorize(Some(&canonical_audio), true) {
        return Err("Deletion was cancelled.".to_string());
    }

    // A recording Folio made may have notes and a record log beside it, left
    // by a crash.
    let _guard = crate::recorder::notes_lock();
    let mut paths = vec![canonical_audio.to_string_lossy().into_owned()];
    paths.extend(
        crate::recorder::files_beside(library_dir, &canonical_audio)
            .iter()
            .map(|p| p.to_string_lossy().into_owned()),
    );
    let report = delete_paths(&paths);
    if report.failed.is_empty() {
        forget_approved_recording_in(library_dir, &canonical_audio);
        crate::library::delete_session_in(library_dir, id)?;
    }
    Ok(report)
}

impl EncryptionStatus {
    fn new(state: EncryptionState, detail: impl Into<String>) -> Self {
        EncryptionStatus { state: state.as_str().to_string(), detail: detail.into() }
    }
}

/// Report whether the volume holding Folio's library is encrypted.
///
/// On Windows: read the library drive's BitLocker state the way Explorer does
/// for its drive icons ([`bitlocker_protection`]), which needs no administrator
/// rights and doesn't depend on the display language. Fails SOFT: anything
/// unreadable is `unknown` with a reason, never an app error.
///
/// On non-Windows (macOS, Linux): always `state = "unsupported"` with a soft
/// note that the check is Windows-only; the UI shows no notice for it.
#[tauri::command]
pub async fn volume_encryption_status(app: tauri::AppHandle) -> EncryptionStatus {
    #[cfg(windows)]
    {
        let library = match crate::library::library_dir(&app) {
            Ok(dir) => dir.to_string_lossy().into_owned(),
            Err(e) => return EncryptionStatus::new(EncryptionState::Unknown, e),
        };
        tauri::async_runtime::spawn_blocking(move || {
            volume_encryption_status_in(&library, bitlocker_protection)
        })
        .await
        .unwrap_or_else(|e| {
            EncryptionStatus::new(EncryptionState::Unknown, format!("encryption check failed: {e}"))
        })
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        encryption_status_off_windows()
    }
}

/// What the check reports off Windows: BitLocker is Windows-only, so it can't
/// run here at all.
#[cfg(not(windows))]
fn encryption_status_off_windows() -> EncryptionStatus {
    EncryptionStatus {
        state: "unsupported".to_string(),
        detail: "encryption status check is only available on Windows".to_string(),
    }
}

/// The encryption state of the drive holding `library_dir`, given `read`,
/// which returns a drive root's `System.Volume.BitLockerProtection` value.
/// Never panics.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn volume_encryption_status_in(
    library_dir: &str,
    read: impl Fn(&str) -> Option<i32>,
) -> EncryptionStatus {
    use EncryptionState::{Encrypted, Unencrypted, Unknown};
    let Some(root) = drive_root(library_dir) else {
        return EncryptionStatus::new(
            Unknown,
            "Folio's library is not on a local drive, so its encryption can't be checked",
        );
    };
    let drive = root.trim_end_matches('\\');
    // The property's values, as Windows lists them: 1 On, 2 Off, 3 Encrypting,
    // 4 Decrypting, 5 Suspended, 6 Locked, 7 Not encryptable, 8 Waiting for
    // activation. Anything else is not a reading.
    let (state, detail) = match read(&root) {
        Some(1) | Some(6) => (Encrypted, format!("{drive} is BitLocker-encrypted")),
        Some(2) => (Unencrypted, format!("BitLocker is off for {drive}")),
        Some(3) => (Unencrypted, format!("BitLocker is still encrypting {drive}")),
        Some(4) => (Unencrypted, format!("BitLocker is decrypting {drive}")),
        Some(5) => (Unencrypted, format!("BitLocker is suspended for {drive}")),
        Some(7) => (Unencrypted, format!("{drive} can't use BitLocker")),
        Some(8) => (
            Unencrypted,
            format!("BitLocker is waiting for activation on {drive}, so it doesn't protect it yet"),
        ),
        _ => (Unknown, format!("Windows did not report BitLocker's state for {drive}")),
    };
    EncryptionStatus::new(state, detail)
}

/// The drive root (`C:\`) of a Windows path, or `None` when the path doesn't
/// start with a drive letter (a network path, for example).
#[cfg_attr(not(windows), allow(dead_code))]
fn drive_root(path: &str) -> Option<String> {
    let (_, path) = plain_path(path);
    let mut chars = path.chars();
    let letter = chars.next()?;
    (letter.is_ascii_alphabetic() && chars.next() == Some(':'))
        .then(|| format!("{}:\\", letter.to_ascii_uppercase()))
}

/// A drive root's `System.Volume.BitLockerProtection` (for example `1` for
/// on), or `None` when Windows doesn't report it.
#[cfg(windows)]
fn bitlocker_protection(root: &str) -> Option<i32> {
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, IBindCtx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Variant::{VT_I4, VT_UI4};
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName, GPS_DEFAULT,
    };

    // The shell's property system wants COM on this thread. S_OK and S_FALSE
    // are ours to balance; a thread already in another mode can still be used.
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if init.is_err() && init != RPC_E_CHANGED_MODE {
        return None;
    }
    let read = || -> Option<i32> {
        // SAFETY: plain shell calls with valid, NUL-terminated strings; the
        // value's type is checked before its union field is read.
        unsafe {
            let mut key = PROPERTYKEY::default();
            PSGetPropertyKeyFromName(w!("System.Volume.BitLockerProtection"), &mut key).ok()?;
            let store: IPropertyStore =
                SHGetPropertyStoreFromParsingName(&HSTRING::from(root), None::<&IBindCtx>, GPS_DEFAULT)
                    .ok()?;
            let value = store.GetValue(&key).ok()?;
            let inner = &value.Anonymous.Anonymous;
            if inner.vt == VT_I4 {
                Some(inner.Anonymous.lVal)
            } else if inner.vt == VT_UI4 {
                i32::try_from(inner.Anonymous.ulVal).ok()
            } else {
                None
            }
        }
    };
    let value = read();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    value
}

/// Pick one or more recordings through a backend-owned native dialog and
/// persist each exact canonical path in a backend-only approval registry. The
/// renderer receives the paths for transcription but cannot add arbitrary
/// registry entries. An empty list means the dialog was cancelled.
#[tauri::command]
pub async fn pick_recordings(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    let library = crate::library::library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(selected) = recording_picker(&app).blocking_pick_files() else {
            return Ok(Vec::new());
        };
        let paths = selected.into_iter().map(chosen_recording).collect::<Result<Vec<_>, _>>()?;
        let approved = approve_recordings_in(&library, paths)?;
        let scope = app.asset_protocol_scope();
        approved
            .into_iter()
            .map(|path| {
                crate::recorder::allow_playback_of(&scope, &path)?;
                Ok(path.to_string_lossy().into_owned())
            })
            .collect()
    })
    .await
    .map_err(|error| format!("recording-picker task failed: {error}"))?
}

/// Length in seconds of a recording chosen through [`pick_recordings`], read
/// from its header, for the Import page's time estimate. `None` when the file
/// wasn't chosen there or doesn't declare its length.
#[tauri::command]
pub async fn recording_duration(app: tauri::AppHandle, path: String) -> Option<f64> {
    let library = crate::library::library_dir(&app).ok()?;
    tauri::async_runtime::spawn_blocking(move || {
        let path = Path::new(&path);
        if !recording_is_approved_in(&library, path).ok()? {
            return None;
        }
        engine::probe_duration_s(path).ok().flatten()
    })
    .await
    .ok()
    .flatten()
}

/// Delete the source audio and saved transcript for a session. The renderer
/// supplies only the session id; the backend resolves the stored path and
/// requires an exact native-picker approval, with an exact-file re-selection
/// flow for legacy sessions. A backend-owned dialog confirms the complete
/// deletion even when the source recording is already missing.
#[tauri::command]
pub async fn delete_transcript(app: tauri::AppHandle, id: String) -> Result<DeleteReport, String> {
    let library = crate::library::library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let session = crate::library::read_session_in(&library, &id)?;
        let saved_audio = session
            .get("audioPath")
            .and_then(serde_json::Value::as_str)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);

        if let Some(saved_audio) = saved_audio.as_deref().filter(|path| path.exists()) {
            if !recording_is_approved_in(&library, saved_audio)? {
                let continue_reauthorization = app
                    .dialog()
                    .message(format!(
                        "This transcript was saved by an older version of Folio. To delete its recording safely, select this exact file again:\n\n{}",
                        saved_audio.display()
                    ))
                    .title("Confirm the recording to delete")
                    .kind(MessageDialogKind::Warning)
                    .buttons(MessageDialogButtons::OkCancelCustom(
                        "Select recording".to_string(),
                        "Cancel".to_string(),
                    ))
                    .blocking_show();
                if !continue_reauthorization {
                    return Err("Deletion was cancelled.".to_string());
                }
                let selected = chosen_recording(
                    recording_picker(&app)
                        .blocking_pick_file()
                        .ok_or_else(|| "recording re-authorization was cancelled".to_string())?,
                )?;
                reauthorize_recording_in(&library, saved_audio, &selected)?;
            }
        }

        delete_transcript_authorized_in(&library, &id, |audio_path, audio_exists| {
            let source_detail = match (audio_path, audio_exists) {
                (Some(path), true) => format!("Source recording:\n{}", path.display()),
                (Some(path), false) => {
                    format!("Source recording is already missing:\n{}", path.display())
                }
                (None, _) => "No source recording is attached.".to_string(),
            };
            app.dialog()
                .message(format!(
                    "Permanently delete this transcript and its recording?\n\n{source_detail}\n\nThis can't be undone."
                ))
                .title("Delete transcript and audio")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Delete".to_string(),
                    "Cancel".to_string(),
                ))
                .blocking_show()
        })
    })
    .await
    .map_err(|e| format!("delete task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    fn unique_tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "podcast-system-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    // --- volume_encryption_status -------------------------------------------

    /// BitLocker can't be checked off Windows, so the command says the check is
    /// unsupported (the UI then shows no notice) rather than "unknown".
    #[cfg(not(windows))]
    #[test]
    fn encryption_check_is_unsupported_off_windows() {
        let status = encryption_status_off_windows();
        assert_eq!(status.state, "unsupported");
    }

    // --- volume_encryption_status_in ------------------------------------------

    /// The bug: Folio checked `"."`, which names no drive, so an encrypted
    /// laptop was always reported as unknown. It must read the library's drive.
    #[test]
    fn reports_the_library_drive_as_encrypted_when_bitlocker_is_on() {
        let status = volume_encryption_status_in(
            r"C:\Users\sam\AppData\Local\uk.kindtech.folio\library",
            |root| (root == r"C:\").then_some(1),
        );
        assert_eq!(status.state, "encrypted", "{}", status.detail);
    }

    /// Suspended (5) and waiting for activation (8) leave the drive readable
    /// without a key, so neither may count as encrypted.
    #[test]
    fn suspended_or_unactivated_bitlocker_is_unencrypted() {
        let library = r"C:\Users\sam\AppData\Local\uk.kindtech.folio\library";
        for value in [5, 8] {
            let status = volume_encryption_status_in(library, |_| Some(value));
            assert_eq!(status.state, "unencrypted", "value {value}: {}", status.detail);
        }
    }

    #[test]
    fn no_bitlocker_reading_is_unknown() {
        let status =
            volume_encryption_status_in(r"C:\Users\sam\AppData\Local\uk.kindtech.folio\library", |_| None);
        assert_eq!(status.state, "unknown");
    }

    #[test]
    fn a_library_on_a_network_path_is_unknown() {
        let status =
            volume_encryption_status_in(r"\\fileserver\profiles\sam\uk.kindtech.folio\library", |_| Some(1));
        assert_eq!(status.state, "unknown");
    }

    // --- delete_paths -------------------------------------------------------

    /// Existing files are removed and listed under `deleted`; nothing fails.
    #[test]
    fn delete_paths_removes_existing_files() {
        let dir = unique_tmp("del");
        fs::create_dir_all(&dir).unwrap();
        let a = dir.join("audio.wav");
        let b = dir.join("audio.mp3");
        fs::write(&a, b"x").unwrap();
        fs::write(&b, b"y").unwrap();

        let paths = vec![
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        ];
        let report = delete_paths(&paths);

        assert_eq!(report.deleted.len(), 2);
        assert!(report.failed.is_empty());
        assert!(!a.exists());
        assert!(!b.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    /// A non-existent path is idempotently reported as deleted (already gone),
    /// not as a failure.
    #[test]
    fn delete_paths_treats_missing_as_deleted() {
        let dir = unique_tmp("missing");
        let ghost = dir.join("never-existed.wav");
        let paths = vec![ghost.to_string_lossy().into_owned()];

        let report = delete_paths(&paths);

        assert_eq!(report.deleted, paths);
        assert!(report.failed.is_empty());
    }

    /// Best-effort: a path that cannot be removed as a file (here: an existing
    /// DIRECTORY, which `remove_file` refuses) lands in `failed` with an error
    /// string, and the helper does not panic.
    #[test]
    fn delete_paths_reports_undeletable_in_failed() {
        let dir = unique_tmp("undeletable");
        fs::create_dir_all(&dir).unwrap();
        let paths = vec![dir.to_string_lossy().into_owned()];

        let report = delete_paths(&paths);

        assert!(report.deleted.is_empty());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].path, paths[0]);
        assert!(!report.failed[0].error.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    fn save_session(library: &Path, id: &str, audio_path: &Path) {
        crate::library::save_session_in(
            library,
            &json!({
                "id": id,
                "audioPath": audio_path.to_string_lossy(),
            }),
        )
        .unwrap();
    }

    #[test]
    fn delete_transcript_removes_an_exact_backend_approved_recording_from_any_folder() {
        let dir = unique_tmp("transcript-allowed");
        let library = dir.join("library");
        let external_drive = dir.join("external-drive");
        fs::create_dir_all(&external_drive).unwrap();
        let audio = external_drive.join("recording.wav");
        fs::write(&audio, b"audio").unwrap();
        let approved = approve_recording_in(&library, &audio).unwrap();
        save_session(&library, "transcript-1", &audio);

        let report = delete_transcript_authorized_in(&library, "transcript-1", |_, _| true).unwrap();

        assert_eq!(report.deleted, vec![approved.to_string_lossy()]);
        assert!(report.failed.is_empty());
        assert!(!audio.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_transcript_rejects_a_saved_path_not_approved_by_the_backend_picker() {
        let dir = unique_tmp("transcript-outside");
        let library = dir.join("library");
        let outside = dir.join("unrelated.txt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&outside, b"keep").unwrap();
        save_session(&library, "transcript-2", &outside);

        let result = delete_transcript_authorized_in(&library, "transcript-2", |_, _| true);

        assert!(result.is_err());
        assert!(outside.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_transcript_requires_backend_authorizer_approval() {
        let dir = unique_tmp("transcript-denied");
        let library = dir.join("library");
        let audio_root = dir.join("audio");
        fs::create_dir_all(&audio_root).unwrap();
        let audio = audio_root.join("recording.wav");
        fs::write(&audio, b"keep").unwrap();
        approve_recording_in(&library, &audio).unwrap();
        save_session(&library, "transcript-denied", &audio);

        let result = delete_transcript_authorized_in(&library, "transcript-denied", |_, _| false);

        assert!(result.is_err());
        assert!(audio.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn backend_picker_approval_rejects_symlink_paths() {
        use std::os::unix::fs::symlink;

        let dir = unique_tmp("transcript-symlink");
        let library = dir.join("library");
        let audio_root = dir.join("audio");
        let outside_root = dir.join("outside");
        fs::create_dir_all(&audio_root).unwrap();
        fs::create_dir_all(&outside_root).unwrap();
        let outside = outside_root.join("unrelated.txt");
        let link = audio_root.join("recording.wav");
        fs::write(&outside, b"keep").unwrap();
        symlink(&outside, &link).unwrap();
        let result = approve_recording_in(&library, &link);

        assert!(result.is_err());
        assert!(link.exists());
        assert!(outside.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn delete_transcript_rejects_a_symlink_even_when_its_target_was_approved() {
        use std::os::unix::fs::symlink;

        let dir = unique_tmp("transcript-approved-target-symlink");
        let library = dir.join("library");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("recording.wav");
        let link = dir.join("recording-link.wav");
        fs::write(&target, b"keep").unwrap();
        approve_recording_in(&library, &target).unwrap();
        symlink(&target, &link).unwrap();
        save_session(&library, "transcript-4", &link);

        let result = delete_transcript_authorized_in(&library, "transcript-4", |_, _| true);

        assert!(result.is_err());
        assert!(link.exists());
        assert!(target.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_recording_reauthorization_requires_the_same_exact_file() {
        let dir = unique_tmp("legacy-reauthorization");
        let library = dir.join("library");
        fs::create_dir_all(&dir).unwrap();
        let expected = dir.join("expected.wav");
        let other = dir.join("other.wav");
        fs::write(&expected, b"expected").unwrap();
        fs::write(&other, b"other").unwrap();

        assert!(reauthorize_recording_in(&library, &expected, &other).is_err());
        let canonical = reauthorize_recording_in(&library, &expected, &expected).unwrap();
        save_session(&library, "legacy", &expected);

        let report = delete_transcript_authorized_in(&library, "legacy", |_, _| true).unwrap();
        assert_eq!(report.deleted, vec![canonical.to_string_lossy()]);
        assert!(crate::library::read_session_in(&library, "legacy").is_err());
        assert!(other.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_audio_still_requires_confirmation_before_transcript_deletion() {
        let dir = unique_tmp("missing-audio-confirmation");
        let library = dir.join("library");
        fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("gone.wav");
        fs::write(&audio, b"audio").unwrap();
        approve_recording_in(&library, &audio).unwrap();
        save_session(&library, "missing-audio", &audio);
        fs::remove_file(&audio).unwrap();

        let denied = delete_transcript_authorized_in(&library, "missing-audio", |path, exists| {
            assert_eq!(path, Some(audio.as_path()));
            assert!(!exists);
            false
        });
        assert!(denied.is_err());
        assert!(crate::library::read_session_in(&library, "missing-audio").is_ok());

        delete_transcript_authorized_in(&library, "missing-audio", |path, exists| {
            assert_eq!(path, Some(audio.as_path()));
            assert!(!exists);
            true
        })
        .unwrap();
        assert!(crate::library::read_session_in(&library, "missing-audio").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
