//! Transcript-library persistence (the "saved sessions" store).
//!
//! A "session" is ONE saved transcript, stored as a single JSON file
//! `<library>/<id>.json`. Rust treats the session BODY as an opaque
//! `serde_json::Value` passthrough — the TypeScript frontend owns the schema.
//! Rust only reads a handful of top-level fields for listing: `id`,
//! `createdAt`, `updatedAt`, `audioPath`, `audioFilename`, `diarized`,
//! `segments`.
//!
//! Filesystem logic lives in `*_in(dir, …)` cores that never panic on bad
//! input; the `#[tauri::command]` wrappers only resolve the library dir.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use tauri::Manager;

/// Folio's per-user data folder: model packs, the library, the vocabulary.
///
/// On Windows this is `AppData\Local`, which roaming profiles don't copy to a
/// server. Earlier versions used `AppData\Roaming`; see
/// [`move_data_from_roaming`]. On macOS and Linux the two are the same folder.
pub(crate) fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map_err(|e| format!("cannot resolve app data dir: {e}"))
}

/// Resolve the library directory: `KINDTECH_LIBRARY_DIR` env (dev/test) else
/// `library/` in [`data_dir`]. Created on demand by `save_session_in`.
pub(crate) fn library_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    if let Ok(dir) = std::env::var("KINDTECH_LIBRARY_DIR") {
        return Ok(PathBuf::from(dir));
    }
    Ok(data_dir(app)?.join("library"))
}

/// Move data that earlier versions of Folio left in `AppData\Roaming` into
/// [`data_dir`]. Runs at start-up, before anything reads the data. Problems
/// are logged and the move is tried again at the next launch; it never stops
/// the app.
pub(crate) fn move_data_from_roaming(app: &tauri::AppHandle) {
    let (Ok(old), Ok(new)) = (app.path().app_data_dir(), data_dir(app)) else {
        return;
    };
    for problem in move_data_in(&old, &new) {
        eprintln!("moving Folio's data to {}: {problem}", new.display());
    }
}

/// True iff `id` is a safe single filename component: non-empty and free of
/// path separators (`/`, `\`) or `..` parent traversal. Guards every read,
/// write, and delete against path-traversal out of the library dir.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('/') && !id.contains('\\') && !id.contains("..")
}

/// Listing-row metadata for one saved session, surfaced to the UI. The schema
/// owner is the frontend; these are the only fields Rust reads back.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub id: String,
    pub created_at: String,
    pub updated_at: String,
    pub audio_filename: String,
    pub diarized: bool,
    pub segments: u64,
    /// True iff the session's `audioPath` is non-empty and still exists on disk.
    pub audio_available: bool,
}

/// A fully-loaded session: the opaque stored body plus whether its audio file is
/// still present (so the UI can offer "re-link audio" when it has moved).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSession {
    pub session: Value,
    pub audio_available: bool,
}

/// Read a top-level string field, defaulting to `""` when missing/non-string.
fn str_field(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// True iff `audio_path` is non-empty AND points at an existing file.
fn audio_available(audio_path: &str) -> bool {
    !audio_path.is_empty() && Path::new(audio_path).exists()
}

/// Persist `value` as `<dir>/<id>.json`. Reads `value["id"]` as a
/// non-empty, traversal-safe string (else `Err`), creates `dir`, and writes
/// ATOMICALLY via a `<id>.json.tmp` temp file + rename so a crash mid-write
/// never corrupts an existing session.
pub fn save_session_in(dir: &Path, value: &Value) -> Result<(), String> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "session has no string \"id\"".to_string())?;
    if !is_safe_id(id) {
        return Err(format!("unsafe session id: {id:?}"));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create library dir {}: {e}", dir.display()))?;
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("cannot serialize session: {e}"))?;
    let tmp = dir.join(format!("{id}.json.tmp"));
    let final_path = dir.join(format!("{id}.json"));
    std::fs::write(&tmp, &bytes)
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &final_path)
        .map_err(|e| format!("cannot finalize {}: {e}", final_path.display()))?;
    Ok(())
}

/// List every saved session in `dir`, newest-first by `updatedAt` (ISO-8601
/// strings sort chronologically). Reads only `*.json` (not in-flight `*.tmp`);
/// SKIPS any that fail to read/parse or lack a string `id` (corrupt-tolerant,
/// never panics). Returns `[]` when `dir` is absent.
pub fn list_sessions_in(dir: &Path) -> Result<Vec<SessionMeta>, String> {
    let mut out: Vec<SessionMeta> = Vec::new();
    for value in stored_sessions(dir) {
        let audio_path = str_field(&value, "audioPath");
        out.push(SessionMeta {
            id: str_field(&value, "id"),
            created_at: str_field(&value, "createdAt"),
            updated_at: str_field(&value, "updatedAt"),
            audio_filename: str_field(&value, "audioFilename"),
            diarized: value.get("diarized").and_then(Value::as_bool).unwrap_or(false),
            segments: value.get("segments").and_then(Value::as_u64).unwrap_or(0),
            audio_available: audio_available(&audio_path),
        });
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

/// The `audioPath` of every saved session in `dir` (non-empty ones only).
pub(crate) fn session_audio_paths_in(dir: &Path) -> Vec<String> {
    stored_sessions(dir)
        .map(|value| str_field(&value, "audioPath"))
        .filter(|path| !path.is_empty())
        .collect()
}

/// Every readable session in `dir`: `*.json` files (not in-flight `*.tmp`)
/// that parse and have a non-empty string `id`. Others are skipped. Read one
/// at a time, so only one transcript is held in memory.
fn stored_sessions(dir: &Path) -> impl Iterator<Item = Value> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|path| std::fs::read(&path).ok())
        .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|value| value.get("id").and_then(Value::as_str).is_some_and(|id| !id.is_empty()))
}

/// Load the full session `<dir>/<id>.json`. Rejects unsafe ids,
/// errors if the file is absent or unparseable, and reports whether its audio
/// file still exists. Returns the EXACT stored body untouched.
pub fn load_session_in(dir: &Path, id: &str) -> Result<LoadedSession, String> {
    if !is_safe_id(id) {
        return Err(format!("unsafe session id: {id:?}"));
    }
    let path = dir.join(format!("{id}.json"));
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("cannot read session {id}: {e}"))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("session {id} is not valid JSON: {e}"))?;
    let audio_path = str_field(&value, "audioPath");
    Ok(LoadedSession {
        audio_available: audio_available(&audio_path),
        session: value,
    })
}

/// Delete `<dir>/<id>.json`. Rejects unsafe ids. A missing file is
/// `Ok(())` (idempotent) so a double-delete never errors.
pub fn delete_session_in(dir: &Path, id: &str) -> Result<(), String> {
    if !is_safe_id(id) {
        return Err(format!("unsafe session id: {id:?}"));
    }
    let path = dir.join(format!("{id}.json"));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot delete session {id}: {e}")),
    }
}

/// Persist a transcript session. The `session` Value owns its own schema; Rust
/// requires only a non-empty, traversal-safe string `id`.
#[tauri::command]
pub fn save_session(app: tauri::AppHandle, session: Value) -> Result<(), String> {
    let dir = library_dir(&app)?;
    save_session_in(&dir, &session)
}

/// List every saved session, newest-first. Empty list (not an error) on a fresh
/// install with no library dir yet.
#[tauri::command]
pub fn list_sessions(app: tauri::AppHandle) -> Result<Vec<SessionMeta>, String> {
    let dir = library_dir(&app)?;
    list_sessions_in(&dir)
}

/// Load one saved session by id, with its audio-availability flag.
#[tauri::command]
pub fn load_session(app: tauri::AppHandle, id: String) -> Result<LoadedSession, String> {
    let dir = library_dir(&app)?;
    load_session_in(&dir, &id)
}

/// Delete one saved session by id (idempotent).
#[tauri::command]
pub fn delete_session(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let dir = library_dir(&app)?;
    delete_session_in(&dir, &id)
}

/// Move everything in `old` into `new`, one item at a time, then point saved
/// recording paths at the new library. `new` may already hold other things
/// (WebView2 keeps its data there on Windows); an item already in `new` is
/// never overwritten. Returns what couldn't be done; whatever didn't move stays
/// in `old`, and a second call finishes the job. Once `old` is gone there is
/// nothing to do, so later launches cost nothing.
pub(crate) fn move_data_in(old: &Path, new: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    if old == new {
        return problems;
    }
    let Ok(entries) = std::fs::read_dir(old) else {
        return problems;
    };
    if let Err(e) = std::fs::create_dir_all(new) {
        problems.push(format!("cannot create {}: {e}", new.display()));
        return problems;
    }
    for entry in entries.filter_map(Result::ok) {
        let (from, to) = (entry.path(), new.join(entry.file_name()));
        if std::fs::symlink_metadata(&to).is_ok() {
            problems.push(format!("{} is in both folders; kept both", to.display()));
        } else if let Err(e) = move_item(&from, &to) {
            problems.push(e);
        }
    }
    problems.extend(repoint_recordings_in(&old.join("library"), &new.join("library")));
    // Last, so a move interrupted before the paths were repointed leaves `old`
    // behind and the next launch repoints them. Only succeeds once it's empty.
    let _ = std::fs::remove_dir(old);
    problems
}

/// Rename `from` to `to`; across drives (redirected AppData), copy and then
/// remove the original. A failed copy is removed again, leaving `from` as it was.
fn move_item(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if let Err(e) = copy_all(from, to) {
        let _ = remove_all(to);
        return Err(format!("cannot move {}: {e}", from.display()));
    }
    remove_all(from).map_err(|e| format!("copied {} but cannot remove it: {e}", from.display()))
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    let kind = std::fs::symlink_metadata(from)?.file_type();
    if kind.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else if kind.is_file() {
        std::fs::copy(from, to).map(|_| ())
    } else {
        Err(std::io::Error::other("not a file or folder"))
    }
}

fn remove_all(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// Point paths that lead into `old_library` at `new_library`: each saved
/// transcript's `audioPath`, and the approved-recordings registry (which holds
/// canonical paths, `\\?\C:\...` on Windows). Other paths are left alone.
fn repoint_recordings_in(old_library: &Path, new_library: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let (old_prefix, new_prefix) = (old_library.to_string_lossy(), new_library.to_string_lossy());
    let repoint = |path: &str| -> Option<String> {
        let (verbatim, rest) = match path.strip_prefix(r"\\?\") {
            Some(rest) => (r"\\?\", rest),
            None => ("", path),
        };
        let tail = rest.strip_prefix(&*old_prefix)?;
        (tail.is_empty() || tail.starts_with(['\\', '/'])).then(|| format!("{verbatim}{new_prefix}{tail}"))
    };

    let Ok(entries) = std::fs::read_dir(new_library) else {
        return problems;
    };
    for path in entries.filter_map(Result::ok).map(|e| e.path()) {
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(mut session) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let Some(moved) = repoint(&str_field(&session, "audioPath")) else {
            continue;
        };
        session["audioPath"] = Value::String(moved);
        let tmp = path.with_extension("json.tmp");
        let written = serde_json::to_vec_pretty(&session)
            .map_err(|e| e.to_string())
            .and_then(|bytes| std::fs::write(&tmp, bytes).map_err(|e| e.to_string()))
            .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| e.to_string()));
        if let Err(e) = written {
            problems.push(format!("cannot update {}: {e}", path.display()));
        }
    }

    match crate::system::approved_recordings_in(new_library) {
        Ok(approved) => {
            let mut changed = false;
            let repointed: std::collections::BTreeSet<PathBuf> = approved
                .into_iter()
                .map(|p| match repoint(&p.to_string_lossy()) {
                    Some(moved) => {
                        changed = true;
                        PathBuf::from(moved)
                    }
                    None => p,
                })
                .collect();
            if changed {
                if let Err(e) = crate::system::write_approved_recordings_in(new_library, &repointed) {
                    problems.push(e);
                }
            }
        }
        Err(e) => problems.push(e),
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    /// Folio's data as earlier versions left it in AppData\Roaming: a library holding a
    /// recording, its transcript and its deletion approval, a transcript of an
    /// imported file elsewhere, a model pack and a vocabulary.
    fn data_left_in_roaming(old: &Path, imported: &Path) {
        let library = old.join("library");
        let recording = library.join("recordings").join("Recording 1.wav");
        fs::create_dir_all(recording.parent().unwrap()).unwrap();
        fs::write(&recording, b"RIFF").unwrap();
        fs::write(imported, b"ID3").unwrap();
        let session = |id: &str, audio: &Path| {
            json!({ "id": id, "updatedAt": "2026-11-20T10:00:00Z", "audioPath": audio.to_string_lossy() })
        };
        save_session_in(&library, &session("recorded", &recording)).unwrap();
        save_session_in(&library, &session("imported", imported)).unwrap();
        fs::write(
            library.join(".approved-recordings"),
            serde_json::to_vec(&[&recording, imported]).unwrap(),
        )
        .unwrap();
        fs::create_dir_all(old.join("packs").join("asr-parakeet-tdt-0.6b-v2")).unwrap();
        fs::write(old.join("packs").join("asr-parakeet-tdt-0.6b-v2").join("manifest.json"), "{}").unwrap();
        fs::write(old.join("vocabulary.txt"), "Kindtech\n").unwrap();
    }

    fn audio_path(library: &Path, id: &str) -> String {
        str_field(&load_session_in(library, id).unwrap().session, "audioPath")
    }

    /// The bug: Folio kept everything in AppData\Roaming, which roaming
    /// profiles copy to a server. Moving it must keep every recording findable
    /// and deletable, and leave WebView2's own folder alone.
    #[test]
    fn moves_data_out_of_roaming_and_repoints_recordings() {
        let root = unique_tmp("move");
        let (old, new) = (root.join("Roaming"), root.join("Local"));
        let imported = root.join("interview.mp3");
        data_left_in_roaming(&old, &imported);
        fs::create_dir_all(new.join("EBWebView")).unwrap();
        fs::write(new.join("EBWebView").join("Local State"), "webview").unwrap();

        let problems = move_data_in(&old, &new);

        assert!(problems.is_empty(), "{problems:?}");
        let library = new.join("library");
        let recording = library.join("recordings").join("Recording 1.wav");
        assert!(recording.is_file());
        assert!(new.join("packs").join("asr-parakeet-tdt-0.6b-v2").join("manifest.json").is_file());
        assert_eq!(fs::read_to_string(new.join("vocabulary.txt")).unwrap(), "Kindtech\n");
        assert_eq!(fs::read_to_string(new.join("EBWebView").join("Local State")).unwrap(), "webview");
        assert_eq!(audio_path(&library, "recorded"), recording.to_string_lossy());
        assert_eq!(audio_path(&library, "imported"), imported.to_string_lossy());
        let approved = crate::system::approved_recordings_in(&library).unwrap();
        assert_eq!(approved, [recording, imported].into_iter().collect());
        assert!(!old.exists());
    }

    /// A move interrupted after `library` (but before the rest, and before
    /// the paths were repointed) is finished by the next launch; a further
    /// launch changes nothing.
    #[test]
    fn an_interrupted_move_is_finished_next_time() {
        let root = unique_tmp("move-resume");
        let (old, new) = (root.join("Roaming"), root.join("Local"));
        let imported = root.join("interview.mp3");
        data_left_in_roaming(&old, &imported);
        fs::create_dir_all(&new).unwrap();
        fs::rename(old.join("library"), new.join("library")).unwrap();

        assert!(move_data_in(&old, &new).is_empty());
        assert!(move_data_in(&old, &new).is_empty());

        let library = new.join("library");
        let recording = library.join("recordings").join("Recording 1.wav");
        assert_eq!(audio_path(&library, "recorded"), recording.to_string_lossy());
        let approved = crate::system::approved_recordings_in(&library).unwrap();
        assert_eq!(approved, [recording, imported].into_iter().collect());
        assert!(new.join("packs").join("asr-parakeet-tdt-0.6b-v2").join("manifest.json").is_file());
        assert_eq!(fs::read_to_string(new.join("vocabulary.txt")).unwrap(), "Kindtech\n");
        assert_eq!(fs::read_dir(&library).unwrap().count(), 4, "recordings/, two transcripts, the registry");
        assert!(!old.exists());
    }

    #[test]
    fn an_item_in_both_folders_is_not_overwritten() {
        let root = unique_tmp("move-both");
        let (old, new) = (root.join("Roaming"), root.join("Local"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("vocabulary.txt"), "older words\n").unwrap();
        fs::write(new.join("vocabulary.txt"), "newer words\n").unwrap();

        let problems = move_data_in(&old, &new);

        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(fs::read_to_string(new.join("vocabulary.txt")).unwrap(), "newer words\n");
        assert_eq!(fs::read_to_string(old.join("vocabulary.txt")).unwrap(), "older words\n");
    }

    /// macOS and Linux: the old and new folders are the same.
    #[test]
    fn the_same_folder_is_left_alone() {
        let root = unique_tmp("move-same");
        let data = root.join("uk.kindtech.folio");
        let imported = root.join("interview.mp3");
        data_left_in_roaming(&data, &imported);

        assert!(move_data_in(&data, &data).is_empty());

        let recording = data.join("library").join("recordings").join("Recording 1.wav");
        assert!(recording.is_file());
        assert_eq!(audio_path(&data.join("library"), "recorded"), recording.to_string_lossy());
        assert!(data.join("vocabulary.txt").is_file());
    }

    fn unique_tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "podcast-library-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// save → list → load round-trip: two sessions persist, list returns both
    /// with the right fields, and load returns the EXACT stored body (nested
    /// `editorState` intact).
    #[test]
    fn save_list_load_round_trip() {
        let dir = unique_tmp("roundtrip");
        let _ = fs::remove_dir_all(&dir);

        let s1 = json!({
            "id": "alpha",
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z",
            "audioPath": "",
            "audioFilename": "alpha.mp3",
            "diarized": true,
            "segments": 12,
            "editorState": { "blocks": [{ "text": "hello" }], "cursor": 3 }
        });
        let s2 = json!({
            "id": "beta",
            "createdAt": "2026-02-01T00:00:00Z",
            "updatedAt": "2026-02-01T00:00:00Z",
            "audioPath": "",
            "audioFilename": "beta.wav",
            "diarized": false,
            "segments": 5,
            "editorState": { "blocks": [], "cursor": 0 }
        });
        save_session_in(&dir, &s1).unwrap();
        save_session_in(&dir, &s2).unwrap();

        let metas = list_sessions_in(&dir).unwrap();
        assert_eq!(metas.len(), 2, "both sessions listed");

        let alpha = metas.iter().find(|m| m.id == "alpha").unwrap();
        assert_eq!(alpha.audio_filename, "alpha.mp3");
        assert!(alpha.diarized);
        assert_eq!(alpha.segments, 12);
        assert_eq!(alpha.created_at, "2026-01-01T00:00:00Z");

        let beta = metas.iter().find(|m| m.id == "beta").unwrap();
        assert!(!beta.diarized);
        assert_eq!(beta.segments, 5);

        // load returns the EXACT stored Value, editorState untouched.
        let loaded = load_session_in(&dir, "alpha").unwrap();
        assert_eq!(loaded.session, s1, "loaded body must equal stored body");
        assert_eq!(loaded.session["editorState"]["cursor"], json!(3));

        let _ = fs::remove_dir_all(&dir);
    }

    /// list sort: sessions come back newest-first by `updatedAt`.
    #[test]
    fn list_sorts_newest_first() {
        let dir = unique_tmp("sort");
        let _ = fs::remove_dir_all(&dir);

        let older = json!({
            "id": "older", "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z", "audioPath": "",
            "audioFilename": "", "diarized": false, "segments": 0
        });
        let newer = json!({
            "id": "newer", "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-03-01T00:00:00Z", "audioPath": "",
            "audioFilename": "", "diarized": false, "segments": 0
        });
        save_session_in(&dir, &older).unwrap();
        save_session_in(&dir, &newer).unwrap();

        let metas = list_sessions_in(&dir).unwrap();
        assert_eq!(metas.len(), 2);
        assert_eq!(metas[0].id, "newer", "newest updatedAt must sort first");
        assert_eq!(metas[1].id, "older");

        let _ = fs::remove_dir_all(&dir);
    }

    /// corrupt file: a non-JSON `garbage.json` is SKIPPED, not a panic/error.
    #[test]
    fn corrupt_file_is_skipped() {
        let dir = unique_tmp("corrupt");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let good = json!({
            "id": "good", "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z", "audioPath": "",
            "audioFilename": "", "diarized": false, "segments": 0
        });
        save_session_in(&dir, &good).unwrap();
        fs::write(dir.join("garbage.json"), b"not json at all {{{").unwrap();

        let metas = list_sessions_in(&dir).unwrap();
        assert_eq!(metas.len(), 1, "only the valid session is listed");
        assert_eq!(metas[0].id, "good");

        let _ = fs::remove_dir_all(&dir);
    }

    /// delete: removes the file; a second delete of the same id is still Ok.
    #[test]
    fn delete_is_idempotent() {
        let dir = unique_tmp("delete");
        let _ = fs::remove_dir_all(&dir);

        let s = json!({
            "id": "gone", "createdAt": "", "updatedAt": "",
            "audioPath": "", "audioFilename": "", "diarized": false, "segments": 0
        });
        save_session_in(&dir, &s).unwrap();
        assert!(load_session_in(&dir, "gone").is_ok());

        delete_session_in(&dir, "gone").unwrap();
        assert!(load_session_in(&dir, "gone").is_err(), "session removed");
        assert!(list_sessions_in(&dir).unwrap().is_empty(), "session no longer listed");

        // Second delete of the same id is still Ok (idempotent).
        delete_session_in(&dir, "gone").expect("double delete must be Ok");

        let _ = fs::remove_dir_all(&dir);
    }

    /// traversal guard: unsafe ids are rejected by save, load, and delete.
    #[test]
    fn rejects_path_traversal_ids() {
        let dir = unique_tmp("traversal");
        let _ = fs::remove_dir_all(&dir);

        let evil = json!({ "id": "../evil" });
        assert!(save_session_in(&dir, &evil).is_err(), "save must reject ../evil");
        assert!(load_session_in(&dir, "../evil").is_err(), "load must reject ../evil");
        assert!(delete_session_in(&dir, "../evil").is_err(), "delete must reject ../evil");
        // Separator-bearing and empty ids too.
        assert!(load_session_in(&dir, "sub/dir").is_err());
        assert!(load_session_in(&dir, "").is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    /// audioAvailable: a real audio file → true; a bogus path → false.
    #[test]
    fn audio_available_reflects_disk() {
        let dir = unique_tmp("audio");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let real_audio = dir.join("real.wav");
        fs::write(&real_audio, b"RIFF....").unwrap();

        let present = json!({
            "id": "present", "createdAt": "", "updatedAt": "",
            "audioPath": real_audio.to_string_lossy(), "audioFilename": "real.wav",
            "diarized": false, "segments": 0
        });
        let missing = json!({
            "id": "missing", "createdAt": "", "updatedAt": "",
            "audioPath": "/no/such/path/bogus.wav", "audioFilename": "bogus.wav",
            "diarized": false, "segments": 0
        });
        save_session_in(&dir, &present).unwrap();
        save_session_in(&dir, &missing).unwrap();

        let loaded_present = load_session_in(&dir, "present").unwrap();
        assert!(loaded_present.audio_available, "real audio file → available");
        let loaded_missing = load_session_in(&dir, "missing").unwrap();
        assert!(!loaded_missing.audio_available, "bogus path → unavailable");

        let metas = list_sessions_in(&dir).unwrap();
        assert!(metas.iter().find(|m| m.id == "present").unwrap().audio_available);
        assert!(!metas.iter().find(|m| m.id == "missing").unwrap().audio_available);

        let _ = fs::remove_dir_all(&dir);
    }
}
