//! Deleting old recordings automatically, as chosen under "Deleting
//! recordings" in Models & settings. Only the audio of Folio's own recordings
//! goes, once a saved transcript holds everything in it. Transcripts and notes
//! stay, and files someone imported are never touched: they aren't in
//! Folio's recordings folder.
//!
//! What was deleted, and when, is kept in `recordings/.deleted.json`, not in
//! the transcripts: the app rewrites a transcript's file whole when it saves,
//! so a field added here could be lost.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use tauri::AppHandle;

use crate::recorder::{
    files_beside, notes_lock, recordings_dir, recordings_with_a_transcript, unsaved_addition,
};

/// In the recordings folder: each recording deleted automatically, by file
/// name, with when it was deleted.
const DELETED: &str = ".deleted.json";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// One sweep at a time, so two can't both count the same recording.
static SWEEPING: Mutex<()> = Mutex::new(());

/// The recordings Folio deleted automatically, read once for a whole listing.
pub(crate) struct DeletedRecordings {
    /// Folio's recordings folder, resolved; `None` when it isn't there.
    dir: Option<PathBuf>,
    /// File name → when it was deleted (RFC 3339).
    names: BTreeMap<String, String>,
}

impl DeletedRecordings {
    /// A missing or unreadable list means none were deleted.
    pub(crate) fn of(library: &Path) -> Self {
        let dir = recordings_dir(library);
        let names = std::fs::read(dir.join(DELETED))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        DeletedRecordings { dir: dir.canonicalize().ok(), names }
    }

    /// When the recording at `audio_path` was deleted automatically, if it
    /// was and is still gone.
    pub(crate) fn at(&self, audio_path: &str) -> Option<&str> {
        let path = Path::new(audio_path);
        if audio_path.is_empty() || std::fs::symlink_metadata(path).is_ok() {
            return None;
        }
        if path.parent()?.canonicalize().ok() != self.dir {
            return None;
        }
        self.names.get(path.file_name()?.to_str()?).map(String::as_str)
    }

    fn save(&self, library: &Path) -> Result<(), String> {
        let fail = |e: String| format!("cannot save the list of deleted recordings: {e}");
        let dir = recordings_dir(library);
        let json = serde_json::to_vec_pretty(&self.names).map_err(|e| fail(e.to_string()))?;
        let tmp = dir.join(format!("{DELETED}.tmp"));
        std::fs::write(&tmp, json).map_err(|e| fail(e.to_string()))?;
        std::fs::rename(&tmp, dir.join(DELETED)).map_err(|e| fail(e.to_string()))
    }
}

/// Folio's own recordings last written more than `days` before `now` that a
/// saved transcript holds all of. Never the one recording (`active`), one
/// another running Folio is using, one with an addition not in its transcript
/// yet, or the recording of the transcript open in the editor (`keep`).
/// Recordings without a transcript are left for Folio to offer to recover.
fn old_recordings_in(
    library: &Path,
    days: u32,
    now: SystemTime,
    keep: Option<&str>,
    active: Option<&Path>,
) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(recordings_dir(library)) else { return Vec::new() };
    let Some(cutoff) = now.checked_sub(DAY * days) else { return Vec::new() };
    let used = recordings_with_a_transcript(library);
    let active = active.and_then(|p| p.canonicalize().ok());
    let mut old = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let is_file = entry.file_type().is_ok_and(|t| t.is_file());
        if !is_file || path.extension().and_then(|e| e.to_str()) != Some("wav") {
            continue;
        }
        let Ok(canonical) = path.canonicalize() else { continue };
        let Some(sessions) = used.get(&canonical) else { continue };
        let written = entry.metadata().and_then(|m| m.modified());
        let in_use = |session: &crate::library::SessionRecording| {
            keep == Some(session.session_id.as_str())
                || unsaved_addition(&canonical, session).is_some()
        };
        if !written.is_ok_and(|written| written < cutoff)
            || active.as_ref() == Some(&canonical)
            || sessions.iter().any(in_use)
            || crate::record_log::hold(&canonical).is_err()
        {
            continue;
        }
        old.push(canonical);
    }
    old.sort();
    old
}

/// How many recordings [`sweep_old_recordings_in`] would delete now.
pub(crate) fn count_old_recordings_in(
    library: &Path,
    days: u32,
    now: SystemTime,
    keep: Option<&str>,
    active: Option<&Path>,
) -> usize {
    old_recordings_in(library, days, now, keep, active).len()
}

/// Delete the recordings older than `days` (see [`old_recordings_in`]), with
/// the files kept beside them and their approval, and list them as deleted.
/// Returns how many went. One that can't be deleted is tried again next time.
pub(crate) fn sweep_old_recordings_in(
    library: &Path,
    days: u32,
    now: SystemTime,
    keep: Option<&str>,
    active: Option<&Path>,
) -> Result<usize, String> {
    let _sweeping = SWEEPING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let old = old_recordings_in(library, days, now, keep, active);
    if old.is_empty() {
        return Ok(0);
    }
    // Listed first: a recording only counts as deleted once its file is gone,
    // so a crash part way, or a file that won't delete, says nothing wrong.
    let when = chrono::DateTime::<chrono::Utc>::from(now)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut deleted = DeletedRecordings::of(library);
    for recording in &old {
        if let Some(name) = recording.file_name().and_then(|n| n.to_str()) {
            deleted.names.insert(name.to_string(), when.clone());
        }
    }
    deleted.save(library)?;

    let _notes = notes_lock();
    let mut count = 0;
    for recording in old {
        let mut paths = vec![recording.to_string_lossy().into_owned()];
        paths.extend(files_beside(library, &recording).iter().map(|p| p.to_string_lossy().into_owned()));
        for failure in crate::system::delete_paths(&paths).failed {
            eprintln!("deleting old recordings: cannot delete {}: {}", failure.path, failure.error);
        }
        if std::fs::symlink_metadata(&recording).is_err() {
            crate::system::forget_approved_recording_in(library, &recording);
            count += 1;
        }
    }
    Ok(count)
}

/// How old recordings may get before Folio deletes them, in days; none means
/// they're kept.
#[tauri::command]
pub fn get_recording_cleanup(app: AppHandle) -> Option<u32> {
    crate::preferences::load(&app).delete_recordings_after_days
}

/// How many recordings would be deleted now if they were kept only `days`.
/// `keep`: the transcript open in the editor.
#[tauri::command]
pub async fn count_old_recordings(
    app: AppHandle,
    days: u32,
    keep: Option<String>,
) -> Result<usize, String> {
    let library = crate::library::library_dir(&app)?;
    let active = crate::recorder::active_path(&app);
    tauri::async_runtime::spawn_blocking(move || {
        count_old_recordings_in(&library, days, SystemTime::now(), keep.as_deref(), active.as_deref())
    })
    .await
    .map_err(|e| format!("cannot count old recordings: {e}"))
}

/// Save how old recordings may get (none: keep them), then delete those
/// already older. The app sends it only once the person has confirmed.
#[tauri::command]
pub async fn set_recording_cleanup(
    app: AppHandle,
    days: Option<u32>,
    keep: Option<String>,
) -> Result<usize, String> {
    crate::preferences::update(&app, |p| p.delete_recordings_after_days = days)?;
    sweep_old_recordings(app, keep).await
}

/// Delete the recordings older than the saved limit, if there is one. The
/// app calls it when it starts and once a day while it runs.
#[tauri::command]
pub async fn sweep_old_recordings(app: AppHandle, keep: Option<String>) -> Result<usize, String> {
    let Some(days) = crate::preferences::load(&app).delete_recordings_after_days else {
        return Ok(0);
    };
    let library = crate::library::library_dir(&app)?;
    let active = crate::recorder::active_path(&app);
    tauri::async_runtime::spawn_blocking(move || {
        sweep_old_recordings_in(&library, days, SystemTime::now(), keep.as_deref(), active.as_deref())
    })
    .await
    .map_err(|e| format!("cannot delete old recordings: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::UNIX_EPOCH;

    fn unique_tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "folio-cleanup-{tag}-{}-{:?}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ))
    }

    /// A recording last written `days_ago` days before `now`.
    fn recording(path: &Path, now: SystemTime, days_ago: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"RIFF").unwrap();
        let written = now - Duration::from_secs(days_ago * 24 * 60 * 60);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(written).unwrap();
    }

    fn transcript(library: &Path, id: &str, audio: &Path) {
        let session = json!({
            "id": id,
            "updatedAt": "2026-11-01T09:00:00Z",
            "audioPath": audio.to_string_lossy(),
            "audioFilename": audio.file_name().unwrap().to_string_lossy(),
        });
        crate::library::save_session_in(library, &session).unwrap();
    }

    #[test]
    fn deletes_only_old_recordings_made_in_folio_that_a_transcript_holds() {
        let root = unique_tmp("sweep");
        let library = root.join("library");
        let recordings = library.join("recordings");
        // 18 Dec 2026, 12:00 UTC.
        let now = UNIX_EPOCH + Duration::from_secs(1_797_595_200);
        let old = recordings.join("Recording 2026-11-03 14-05-00.wav");
        let recent = recordings.join("Recording 2026-12-13 10-00-00.wav");
        let open = recordings.join("Recording 2026-11-04 09-30-00.wav");
        let untranscribed = recordings.join("Recording 2026-11-05 16-45-00.wav");
        let imported = root.join("Documents").join("interview.wav");
        for path in [&old, &open, &untranscribed, &imported] {
            recording(path, now, 40);
        }
        recording(&recent, now, 5);
        transcript(&library, "old", &old);
        transcript(&library, "recent", &recent);
        transcript(&library, "open", &open);
        transcript(&library, "imported", &imported);

        assert_eq!(count_old_recordings_in(&library, 30, now, Some("open"), None), 1);
        assert_eq!(sweep_old_recordings_in(&library, 30, now, Some("open"), None), Ok(1));

        assert!(!old.exists());
        for kept in [&recent, &open, &untranscribed, &imported] {
            assert!(kept.exists(), "{} was deleted", kept.display());
        }
        let listed: BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(recordings.join(".deleted.json")).unwrap()).unwrap();
        assert_eq!(
            listed,
            BTreeMap::from([(
                "Recording 2026-11-03 14-05-00.wav".to_string(),
                "2026-12-18T12:00:00Z".to_string()
            )])
        );
        let deleted: BTreeMap<String, bool> = crate::library::list_sessions_in(&library, &|_| false)
            .unwrap()
            .into_iter()
            .map(|session| (session.id, session.audio_deleted))
            .collect();
        assert_eq!(
            deleted,
            BTreeMap::from([
                ("imported".to_string(), false),
                ("old".to_string(), true),
                ("open".to_string(), false),
                ("recent".to_string(), false),
            ])
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
