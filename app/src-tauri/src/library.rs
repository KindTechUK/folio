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
//! input; the `#[tauri::command]` wrappers only resolve the library dir (and,
//! where playback matters, ask the asset protocol what it serves).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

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
    /// True iff the player can load the recording: see [`playable_recording`].
    pub audio_available: bool,
    /// True iff the session's `audioPath` is non-empty and something is there.
    /// A recording that exists but isn't playable is one an older version of
    /// Folio saved without approving it.
    pub audio_exists: bool,
}

/// A fully-loaded session: the opaque stored body plus whether its recording
/// can be played, and if not, whether it is still there (so the UI can say why
/// and offer "Find the file…").
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSession {
    pub session: Value,
    pub audio_available: bool,
    pub audio_exists: bool,
}

/// Read a top-level string field, defaulting to `""` when missing/non-string.
fn str_field(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Whether the asset protocol serves a path, as the player would ask for it.
/// The commands pass the app's asset-protocol scope, whose static part
/// (`$AUDIO/*`, `$DOCUMENT/*` in `tauri.conf.json`) played recordings before
/// Folio approved them one by one.
pub type Served<'a> = &'a dyn Fn(&Path) -> bool;

/// The canonical path of `audio_path` when the player may load it: a regular
/// file, not a symlink, that Folio's own file picker approved, that sits in
/// Folio's recordings folder, or that the asset protocol's static scope already
/// serves (`served`). The first two mirror what `recorder::allow_playback_in`
/// grants the asset protocol at launch.
pub(crate) fn playable_recording(
    library: &Path,
    approved: &BTreeSet<PathBuf>,
    served: Served,
    audio_path: &str,
) -> Option<PathBuf> {
    if audio_path.is_empty() {
        return None;
    }
    let canonical = crate::system::canonical_recording(Path::new(audio_path)).ok()?;
    let in_recordings = crate::recorder::recordings_dir(library)
        .canonicalize()
        .is_ok_and(|dir| canonical.parent() == Some(dir.as_path()));
    (in_recordings || approved.contains(&canonical) || served(Path::new(audio_path)))
        .then_some(canonical)
}

/// Whether a session's `audioPath` is there, and whether the player may load it.
struct AudioStatus {
    exists: bool,
    playable: bool,
}

fn audio_status(
    library: &Path,
    approved: &BTreeSet<PathBuf>,
    served: Served,
    audio_path: &str,
) -> AudioStatus {
    let exists = !audio_path.is_empty() && std::fs::symlink_metadata(audio_path).is_ok();
    AudioStatus {
        exists,
        playable: exists && playable_recording(library, approved, served, audio_path).is_some(),
    }
}

/// The approved recordings, or none when the registry can't be read: an
/// unreadable registry makes recordings outside the library unplayable, never
/// the listing fail.
fn approved_or_empty(library: &Path) -> BTreeSet<PathBuf> {
    crate::system::approved_recordings_in(library).unwrap_or_default()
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
pub fn list_sessions_in(dir: &Path, served: Served) -> Result<Vec<SessionMeta>, String> {
    let mut out: Vec<SessionMeta> = Vec::new();
    let approved = approved_or_empty(dir);
    for value in stored_sessions(dir) {
        let audio_path = str_field(&value, "audioPath");
        let audio = audio_status(dir, &approved, served, &audio_path);
        out.push(SessionMeta {
            id: str_field(&value, "id"),
            created_at: str_field(&value, "createdAt"),
            updated_at: str_field(&value, "updatedAt"),
            audio_filename: str_field(&value, "audioFilename"),
            diarized: value.get("diarized").and_then(Value::as_bool).unwrap_or(false),
            segments: value.get("segments").and_then(Value::as_u64).unwrap_or(0),
            audio_available: audio.playable,
            audio_exists: audio.exists,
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

/// Read the full session `<dir>/<id>.json`: the EXACT stored body, untouched.
/// Rejects unsafe ids, and errors if the file is absent or unparseable.
pub fn read_session_in(dir: &Path, id: &str) -> Result<Value, String> {
    if !is_safe_id(id) {
        return Err(format!("unsafe session id: {id:?}"));
    }
    let path = dir.join(format!("{id}.json"));
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("cannot read session {id}: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("session {id} is not valid JSON: {e}"))
}

/// Load session `id` for the editor: its body (see [`read_session_in`]) and
/// whether its recording can be played and still exists.
pub fn load_session_in(dir: &Path, id: &str, served: Served) -> Result<LoadedSession, String> {
    let value = read_session_in(dir, id)?;
    let audio_path = str_field(&value, "audioPath");
    let audio = audio_status(dir, &approved_or_empty(dir), served, &audio_path);
    Ok(LoadedSession {
        audio_available: audio.playable,
        audio_exists: audio.exists,
        session: value,
    })
}

/// Point session `id` at `selected`, a recording the person chose in Folio's
/// own file picker because the saved one moved or was never approved. The
/// choice is approved first (which refuses symlinks); only then are the
/// session's `audioPath` and `audioFilename` rewritten, so a refused choice
/// leaves the session as it was. Returns the recording's canonical path.
pub fn relink_recording_in(library: &Path, id: &str, selected: &Path) -> Result<PathBuf, String> {
    let mut session = read_session_in(library, id)?;
    let Some(fields) = session.as_object_mut() else {
        return Err(format!("session {id} is not a JSON object"));
    };
    let approved = crate::system::approve_recording_in(library, selected)?;
    let filename = approved
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    fields.insert("audioPath".into(), Value::String(approved.to_string_lossy().into_owned()));
    fields.insert("audioFilename".into(), Value::String(filename));
    save_session_in(library, &session)?;
    Ok(approved)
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
/// install with no library dir yet. Checking each recording touches the disk,
/// so it runs off the main thread.
#[tauri::command]
pub async fn list_sessions(app: tauri::AppHandle) -> Result<Vec<SessionMeta>, String> {
    let dir = library_dir(&app)?;
    let scope = app.asset_protocol_scope();
    tauri::async_runtime::spawn_blocking(move || list_sessions_in(&dir, &|path| scope.is_allowed(path)))
        .await
        .map_err(|error| format!("list-sessions task failed: {error}"))?
}

/// Load one saved session by id, with whether its recording can be played.
#[tauri::command]
pub async fn load_session(app: tauri::AppHandle, id: String) -> Result<LoadedSession, String> {
    let dir = library_dir(&app)?;
    let scope = app.asset_protocol_scope();
    tauri::async_runtime::spawn_blocking(move || {
        load_session_in(&dir, &id, &|path| scope.is_allowed(path))
    })
    .await
    .map_err(|error| format!("load-session task failed: {error}"))?
}

/// Delete one saved session by id (idempotent).
#[tauri::command]
pub fn delete_session(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let dir = library_dir(&app)?;
    delete_session_in(&dir, &id)
}

/// "Find the file…": the person picks the recording again in a backend-owned
/// native dialog, and session `id` is pointed at it (see
/// [`relink_recording_in`]) and allowed to play. Returns the new path, or
/// `None` when the dialog was cancelled. The renderer never supplies a path.
#[tauri::command]
pub async fn relink_recording(app: tauri::AppHandle, id: String) -> Result<Option<String>, String> {
    let library = library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let saved = str_field(&read_session_in(&library, &id)?, "audioFilename");
        let mut dialog = app
            .dialog()
            .file()
            .add_filter("Audio", crate::system::AUDIO_EXTENSIONS);
        if !saved.is_empty() {
            dialog = dialog.set_title(format!("Find {saved}"));
        }
        let Some(selected) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let selected = selected
            .into_path()
            .map_err(|error| format!("selected recording is not a local file: {error}"))?;
        let approved = relink_recording_in(&library, &id, &selected)?;
        crate::recorder::allow_playback_of(&app.asset_protocol_scope(), &approved)?;
        Ok(Some(approved.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| format!("recording-picker task failed: {error}"))?
}

/// "Show in folder": open the folder holding session `id`'s recording, with
/// the recording selected. Only the session's saved path is shown, and only
/// when it's a recording Folio can play (see [`playable_recording`]).
#[tauri::command]
pub async fn show_recording_in_folder(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let library = library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let audio_path = str_field(&read_session_in(&library, &id)?, "audioPath");
        let scope = app.asset_protocol_scope();
        let served = |path: &Path| scope.is_allowed(path);
        let recording = playable_recording(&library, &approved_or_empty(&library), &served, &audio_path)
            .ok_or_else(|| "This transcript's recording can't be shown.".to_string())?;
        reveal_in_folder(&recording)
    })
    .await
    .map_err(|error| format!("show-in-folder task failed: {error}"))?
}

/// Open File Explorer at `recording`, selected. Explorer reads `/select,` itself
/// rather than by the usual rules, so the argument is passed exactly as written
/// and without the `\\?\` prefix of a canonical path, which it doesn't accept.
#[cfg(windows)]
fn reveal_in_folder(recording: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let path = recording.to_string_lossy();
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).to_string(),
    };
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open File Explorer: {error}"))
}

/// Reveal `recording` in the Finder.
#[cfg(target_os = "macos")]
fn reveal_in_folder(recording: &Path) -> Result<(), String> {
    std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(recording)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open the Finder: {error}"))
}

/// Open the folder holding `recording` in the desktop's file manager. There is
/// no portable way to select the file there, so only the folder opens.
#[cfg(not(any(windows, target_os = "macos")))]
fn reveal_in_folder(recording: &Path) -> Result<(), String> {
    let folder = recording
        .parent()
        .ok_or_else(|| format!("{} has no folder", recording.display()))?;
    std::process::Command::new("xdg-open")
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open the file manager: {error}"))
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
        str_field(&read_session_in(library, id).unwrap(), "audioPath")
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

    /// An asset protocol whose static scope serves nothing.
    fn not_served(_: &Path) -> bool {
        false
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

        let metas = list_sessions_in(&dir, &not_served).unwrap();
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
        let loaded = read_session_in(&dir, "alpha").unwrap();
        assert_eq!(loaded, s1, "loaded body must equal stored body");
        assert_eq!(loaded["editorState"]["cursor"], json!(3));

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

        let metas = list_sessions_in(&dir, &not_served).unwrap();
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

        let metas = list_sessions_in(&dir, &not_served).unwrap();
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
        assert!(read_session_in(&dir, "gone").is_ok());

        delete_session_in(&dir, "gone").unwrap();
        assert!(read_session_in(&dir, "gone").is_err(), "session removed");
        assert!(list_sessions_in(&dir, &not_served).unwrap().is_empty(), "session no longer listed");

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
        assert!(read_session_in(&dir, "../evil").is_err(), "load must reject ../evil");
        assert!(delete_session_in(&dir, "../evil").is_err(), "delete must reject ../evil");
        // Separator-bearing and empty ids too.
        assert!(read_session_in(&dir, "sub/dir").is_err());
        assert!(read_session_in(&dir, "").is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    /// audioAvailable: a real, approved audio file → true; a bogus path → false.
    #[test]
    fn audio_available_reflects_disk() {
        let dir = unique_tmp("audio");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let real_audio = dir.join("real.wav");
        fs::write(&real_audio, b"RIFF....").unwrap();
        crate::system::approve_recording_in(&dir, &real_audio).unwrap();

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

        let loaded_present = load_session_in(&dir, "present", &not_served).unwrap();
        assert!(loaded_present.audio_available, "real audio file → available");
        let loaded_missing = load_session_in(&dir, "missing", &not_served).unwrap();
        assert!(!loaded_missing.audio_available, "bogus path → unavailable");

        let metas = list_sessions_in(&dir, &not_served).unwrap();
        assert!(metas.iter().find(|m| m.id == "present").unwrap().audio_available);
        assert!(!metas.iter().find(|m| m.id == "missing").unwrap().audio_available);

        let _ = fs::remove_dir_all(&dir);
    }

    /// A transcript saved by an older version of Folio, whose recording was
    /// never approved: the file is there, but the player isn't allowed to load
    /// it, so the list must not call it available.
    #[test]
    fn a_recording_that_was_never_approved_is_not_playable() {
        let dir = unique_tmp("unapproved");
        fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("interview.mp3");
        fs::write(&audio, b"ID3").unwrap();
        let session = json!({
            "id": "older", "updatedAt": "2026-06-01T10:00:00Z",
            "audioPath": audio.to_string_lossy(), "audioFilename": "interview.mp3"
        });
        save_session_in(&dir, &session).unwrap();

        let metas = list_sessions_in(&dir, &not_served).unwrap();

        assert!(!metas[0].audio_available, "never approved, so not playable");
        assert!(metas[0].audio_exists, "but it is there, so not missing");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A transcript saved before Folio approved recordings, whose recording is
    /// in a folder the asset protocol has always served (`$AUDIO/*` in
    /// tauri.conf.json): it played then, so it still plays.
    #[test]
    fn a_recording_the_asset_protocol_already_serves_is_playable() {
        let root = unique_tmp("served");
        let library = root.join("library");
        let music = root.join("Music");
        fs::create_dir_all(&music).unwrap();
        let audio = music.join("interview.mp3");
        fs::write(&audio, b"ID3").unwrap();
        let session = json!({
            "id": "older", "updatedAt": "2026-06-01T10:00:00Z",
            "audioPath": audio.to_string_lossy(), "audioFilename": "interview.mp3"
        });
        save_session_in(&library, &session).unwrap();
        let app = tauri::test::mock_app();
        let scope = app.asset_protocol_scope();
        scope.allow_directory(&music, false).unwrap();
        let served = |path: &Path| scope.is_allowed(path);

        assert!(list_sessions_in(&library, &served).unwrap()[0].audio_available);
        assert!(load_session_in(&library, "older", &served).unwrap().audio_available);
        let _ = fs::remove_dir_all(&root);
    }

    /// "Find the file…": the session points at the recording the person chose,
    /// which is approved, so it plays and can be deleted with the transcript.
    #[test]
    fn relinking_points_the_session_at_the_chosen_file_and_approves_it() {
        let root = unique_tmp("relink");
        let library = root.join("library");
        let found = root.join("Moved").join("test-speech.mp3");
        fs::create_dir_all(found.parent().unwrap()).unwrap();
        fs::write(&found, b"ID3").unwrap();
        let session = json!({
            "id": "moved", "updatedAt": "2026-11-20T10:00:00Z",
            "audioPath": root.join("Downloads").join("test-speech.mp3").to_string_lossy(),
            "audioFilename": "test-speech.mp3", "editorState": { "sentences": [] }
        });
        save_session_in(&library, &session).unwrap();

        let relinked = relink_recording_in(&library, "moved", &found).unwrap();

        let canonical = found.canonicalize().unwrap();
        assert_eq!(relinked, canonical);
        let saved = load_session_in(&library, "moved", &not_served).unwrap();
        assert_eq!(saved.session["audioPath"], json!(canonical.to_string_lossy()));
        assert_eq!(saved.session["audioFilename"], json!("test-speech.mp3"));
        assert_eq!(saved.session["editorState"], json!({ "sentences": [] }));
        assert!(saved.audio_available);
        assert!(crate::system::approved_recordings_in(&library).unwrap().contains(&canonical));
        let _ = fs::remove_dir_all(&root);
    }

    /// A symlink could later lead somewhere else, so it is never approved, and
    /// the session keeps the path it had.
    #[cfg(unix)]
    #[test]
    fn relinking_to_a_symlink_is_refused_and_leaves_the_session_alone() {
        let root = unique_tmp("relink-symlink");
        let library = root.join("library");
        let target = root.join("elsewhere.mp3");
        let link = root.join("test-speech.mp3");
        fs::create_dir_all(&root).unwrap();
        fs::write(&target, b"ID3").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let session = json!({
            "id": "moved", "updatedAt": "2026-11-20T10:00:00Z",
            "audioPath": "/Users/sam/Downloads/test-speech.mp3", "audioFilename": "test-speech.mp3"
        });
        save_session_in(&library, &session).unwrap();

        assert!(relink_recording_in(&library, "moved", &link).is_err());

        assert_eq!(read_session_in(&library, "moved").unwrap(), session);
        assert!(crate::system::approved_recordings_in(&library).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
