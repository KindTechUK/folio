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

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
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
    /// True iff the player can load the recording: see [`Playback::recording`].
    pub audio_available: bool,
    /// True iff the session's `audioPath` is non-empty and something is there.
    /// A recording that exists but isn't playable is one an older version of
    /// Folio saved without approving it.
    pub audio_exists: bool,
    /// Folio deleted the recording automatically, as chosen in Models &
    /// settings, and it is still gone.
    pub audio_deleted: bool,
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
    /// Folio made the recording itself, so more can be recorded into it.
    pub own_recording: bool,
    /// Folio closed while adding to this transcript's recording, and what was
    /// added isn't in the transcript yet.
    pub unsaved_addition: bool,
    /// When Folio deleted the recording automatically (RFC 3339), if it did
    /// and it is still gone.
    pub audio_deleted_at: Option<String>,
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

/// What decides whether the player may load a library's recordings, read
/// once for a whole listing rather than once per session.
struct Playback<'a> {
    /// Folio's recordings folder, canonical; `None` when it isn't there yet.
    recordings: Option<PathBuf>,
    /// The approved recordings, or none when the registry can't be read: an
    /// unreadable registry makes recordings outside the library unplayable,
    /// never the listing fail.
    approved: BTreeSet<PathBuf>,
    served: Served<'a>,
}

impl<'a> Playback<'a> {
    fn of(library: &Path, served: Served<'a>) -> Self {
        Playback {
            recordings: crate::recorder::recordings_dir(library).canonicalize().ok(),
            approved: crate::system::approved_recordings_in(library).unwrap_or_default(),
            served,
        }
    }

    /// The canonical path of `audio_path` when the player may load it: a
    /// regular file, not a symlink, that Folio's own file picker approved,
    /// that sits in Folio's recordings folder, or that the asset protocol's
    /// static scope already serves. The first two mirror what
    /// `recorder::allow_playback_in` grants the asset protocol at launch.
    fn recording(&self, audio_path: &str) -> Option<PathBuf> {
        if audio_path.is_empty() {
            return None;
        }
        let canonical = crate::system::canonical_recording(Path::new(audio_path)).ok()?;
        let in_recordings = self.recordings.is_some() && canonical.parent() == self.recordings.as_deref();
        (in_recordings || self.approved.contains(&canonical) || (self.served)(Path::new(audio_path)))
            .then_some(canonical)
    }

    /// Whether `audio_path` is there, and the recording the player may load.
    fn status(&self, audio_path: &str) -> AudioStatus {
        let exists = !audio_path.is_empty() && std::fs::symlink_metadata(audio_path).is_ok();
        AudioStatus {
            exists,
            playable: exists.then(|| self.recording(audio_path)).flatten(),
        }
    }
}

/// Whether a session's `audioPath` is there, and the recording the player may
/// load, if it may (see [`Playback::recording`]).
struct AudioStatus {
    exists: bool,
    playable: Option<PathBuf>,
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
    let playback = Playback::of(dir, served);
    let deleted = crate::cleanup::DeletedRecordings::of(dir);
    for value in stored_sessions(dir) {
        let audio_path = str_field(&value, "audioPath");
        let audio = playback.status(&audio_path);
        out.push(SessionMeta {
            id: str_field(&value, "id"),
            created_at: str_field(&value, "createdAt"),
            updated_at: str_field(&value, "updatedAt"),
            audio_filename: str_field(&value, "audioFilename"),
            diarized: value.get("diarized").and_then(Value::as_bool).unwrap_or(false),
            segments: value.get("segments").and_then(Value::as_u64).unwrap_or(0),
            audio_available: audio.playable.is_some(),
            audio_exists: audio.exists,
            audio_deleted: deleted.at(&audio_path).is_some(),
        });
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

/// What a saved session says about its recording. Reading only this skips its
/// text, which can be over a megabyte.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SessionRecording {
    #[serde(rename = "id", deserialize_with = "string_or_empty")]
    pub(crate) session_id: String,
    #[serde(deserialize_with = "string_or_empty")]
    pub(crate) audio_path: String,
    /// When recording was last picked up again to add to this session, of the
    /// additions it holds. Empty when it holds none.
    #[serde(deserialize_with = "string_or_empty")]
    pub(crate) last_addition: String,
}

/// As [`str_field`]: anything but a string reads as empty.
pub(crate) fn string_or_empty<'de, D: Deserializer<'de>>(field: D) -> Result<String, D::Error> {
    Value::deserialize(field).map(|value| value.as_str().unwrap_or("").to_string())
}

/// The recording of every saved session in `dir` that has one.
pub(crate) fn session_recordings_in(dir: &Path) -> Vec<SessionRecording> {
    stored(dir)
        .filter(|session: &SessionRecording| {
            !session.session_id.is_empty() && !session.audio_path.is_empty()
        })
        .collect()
}

/// Every readable session in `dir` that has a non-empty string `id`. Others are
/// skipped.
fn stored_sessions(dir: &Path) -> impl Iterator<Item = Value> {
    stored(dir).filter(|session| !str_field(session, "id").is_empty())
}

/// Every `*.json` file in `dir` (not in-flight `*.tmp`) that reads as a `T`.
/// Read one at a time, so only one transcript is held in memory.
pub(crate) fn stored<T: DeserializeOwned>(dir: &Path) -> impl Iterator<Item = T> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|path| std::fs::read(&path).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Read the full session `<dir>/<id>.json`: the EXACT stored body, untouched.
/// Rejects unsafe ids, and errors if the file is absent or unparseable.
pub fn read_session_in(dir: &Path, id: &str) -> Result<Value, String> {
    read_stored(dir, id)
}

/// What session `id` says about its recording.
pub(crate) fn session_recording_in(dir: &Path, id: &str) -> Result<SessionRecording, String> {
    read_stored(dir, id)
}

fn read_stored<T: DeserializeOwned>(dir: &Path, id: &str) -> Result<T, String> {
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
    load_with_recording(dir, id, served).map(|(loaded, _)| loaded)
}

/// [`load_session_in`], and the recording the player may load.
fn load_with_recording(
    dir: &Path,
    id: &str,
    served: Served,
) -> Result<(LoadedSession, Option<PathBuf>), String> {
    let value = read_session_in(dir, id)?;
    let recording = SessionRecording::deserialize(&value).unwrap_or_default();
    let audio = Playback::of(dir, served).status(&recording.audio_path);
    let own = crate::recorder::own_recording(dir, Path::new(&recording.audio_path)).ok();
    let loaded = LoadedSession {
        audio_available: audio.playable.is_some(),
        audio_exists: audio.exists,
        own_recording: own.is_some(),
        unsaved_addition: own
            .is_some_and(|path| crate::recorder::unsaved_addition(&path, &recording).is_some()),
        audio_deleted_at: crate::cleanup::DeletedRecordings::of(dir)
            .at(&recording.audio_path)
            .map(str::to_string),
        session: value,
    };
    Ok((loaded, audio.playable))
}

/// [`load_session_in`] for the player, asking `scope` (the asset protocol's)
/// what it serves. A playable recording is let through now: one on a drive
/// plugged in after Folio started wasn't by [`crate::recorder::allow_playback`].
pub fn open_session_in(
    scope: &tauri::scope::fs::Scope,
    dir: &Path,
    id: &str,
) -> Result<LoadedSession, String> {
    let (loaded, recording) = load_with_recording(dir, id, &|path| scope.is_allowed(path))?;
    if let Some(recording) = recording {
        // The transcript still opens; the player says it can't play.
        if let Err(e) = crate::recorder::allow_playback_of(scope, &recording) {
            eprintln!("{e}");
        }
    }
    Ok(loaded)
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
    let saved = save_session_in(&dir, &session);
    let field = |name| session.get(name).and_then(Value::as_str);
    if let (Some(id), Some(audio)) = (field("id"), field("audioPath")) {
        crate::anywhere::transcript_saved(&app, id, audio, saved.is_ok());
    }
    saved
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

/// Load one saved session by id, with whether its recording can be played
/// (see [`open_session_in`]).
#[tauri::command]
pub async fn load_session(app: tauri::AppHandle, id: String) -> Result<LoadedSession, String> {
    let dir = library_dir(&app)?;
    let scope = app.asset_protocol_scope();
    tauri::async_runtime::spawn_blocking(move || open_session_in(&scope, &dir, &id))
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
        let mut dialog = crate::system::recording_picker(&app);
        if !saved.is_empty() {
            dialog = dialog.set_title(format!("Find {saved}"));
        }
        let Some(selected) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let selected = crate::system::chosen_recording(selected)?;
        let approved = relink_recording_in(&library, &id, &selected)?;
        crate::recorder::allow_playback_of(&app.asset_protocol_scope(), &approved)?;
        Ok(Some(approved.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| format!("recording-picker task failed: {error}"))?
}

/// "Show in folder": open the folder holding session `id`'s recording, with
/// the recording selected. Only the session's saved path is shown, and only
/// when it's a recording Folio can play (see [`Playback::recording`]).
#[tauri::command]
pub async fn show_recording_in_folder(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let library = library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let audio_path = str_field(&read_session_in(&library, &id)?, "audioPath");
        let scope = app.asset_protocol_scope();
        let served = |path: &Path| scope.is_allowed(path);
        let recording = Playback::of(&library, &served)
            .recording(&audio_path)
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
    let (_, path) = crate::system::plain_path(&recording.to_string_lossy());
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

/// What [`move_data_in`] locks, in the new folder, while it moves.
const MOVE_LOCK: &str = ".moving-from-roaming";

/// Move everything in `old` into `new`, one item at a time, then point saved
/// recording paths at the new library. `new` may already hold other things
/// (WebView2 keeps its data there on Windows, and a launch whose move failed
/// has started a library there): a folder in both gets `old`'s items moved
/// into it the same way, and a file in both is never overwritten. Returns what
/// couldn't be done; whatever didn't move stays in `old`, which is kept until
/// nothing is left to do, so the next call finishes the job. Once `old` is
/// gone there is nothing to do, so later launches cost nothing.
pub(crate) fn move_data_in(old: &Path, new: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    if old == new || !old.is_dir() {
        return problems;
    }
    if let Err(e) = std::fs::create_dir_all(new) {
        problems.push(format!("cannot create {}: {e}", new.display()));
        return problems;
    }
    // Folio opened twice at once: one moves while the other waits, and then
    // finds nothing left to move.
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(new.join(MOVE_LOCK))
        .and_then(|file| file.lock().map(|()| file));
    let _lock = match lock {
        Ok(file) => file,
        Err(e) => {
            problems.push(format!("cannot lock {}: {e}", new.join(MOVE_LOCK).display()));
            return problems;
        }
    };
    if !old.is_dir() {
        return problems;
    }
    move_contents(old, new, &mut problems);
    problems.extend(repoint_recordings_in(&old.join("library"), &new.join("library")));
    // Last, and only once everything is done: `old` left behind is how the
    // next launch knows to try again.
    if problems.is_empty() {
        let _ = std::fs::remove_dir(old);
    }
    problems
}

/// Move each item in `from` into `to`. An item `to` already has stays as it
/// is: a folder in both gets `from`'s items moved into it the same way, and a
/// file in both is left in each.
fn move_contents(from: &Path, to: &Path, problems: &mut Vec<String>) {
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) => {
            problems.push(format!("cannot read {}: {e}", from.display()));
            return;
        }
    };
    for entry in entries.filter_map(Result::ok) {
        let (src, dest) = (entry.path(), to.join(entry.file_name()));
        let Ok(there) = std::fs::symlink_metadata(&dest) else {
            if let Err(e) = move_item(&src, &dest) {
                problems.push(e);
            }
            continue;
        };
        if there.is_dir() && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            move_contents(&src, &dest, problems);
            let _ = std::fs::remove_dir(&src);
        } else {
            problems.push(format!("{} is in both folders; kept both", dest.display()));
        }
    }
}

/// Rename `from` to `to`; across drives (redirected AppData), copy it to a
/// staging name beside `to`, so `to` only ever holds a whole copy, then
/// remove the original. A failed copy is removed again, leaving `from` as it
/// was; so is one left by a move that stopped part way.
fn move_item(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let mut staging = to.as_os_str().to_owned();
    staging.push(".moving");
    let staging = PathBuf::from(staging);
    let _ = remove_all(&staging);
    if let Err(e) = copy_all(from, &staging).and_then(|()| std::fs::rename(&staging, to)) {
        let _ = remove_all(&staging);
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
/// canonical paths: on Windows `\\?\C:\...`, or `\\?\UNC\server\share\...` for
/// `\\server\share\...`). Other paths are left alone.
fn repoint_recordings_in(old_library: &Path, new_library: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let (old_prefix, new_prefix) = (old_library.to_string_lossy(), new_library.to_string_lossy());
    let repoint = |path: &str| -> Option<String> {
        let (verbatim, plain) = crate::system::plain_path(path);
        let tail = plain.strip_prefix(&*old_prefix)?;
        if !(tail.is_empty() || tail.starts_with(['\\', '/'])) {
            return None;
        }
        let moved = format!("{new_prefix}{tail}");
        Some(match (verbatim, moved.strip_prefix(r"\\")) {
            (false, _) => moved,
            (true, Some(share)) => format!(r"\\?\UNC\{share}"),
            (true, None) => format!(r"\\?\{moved}"),
        })
    };

    for mut session in stored_sessions(new_library) {
        if let Some(moved) = repoint(&str_field(&session, "audioPath")) {
            session["audioPath"] = Value::String(moved);
            if let Err(e) = save_session_in(new_library, &session) {
                problems.push(e);
            }
        }
    }

    match crate::system::approved_recordings_in(new_library) {
        Ok(approved) => {
            let repointed: BTreeSet<PathBuf> = approved
                .iter()
                .map(|p| repoint(&p.to_string_lossy()).map_or_else(|| p.clone(), PathBuf::from))
                .collect();
            if repointed != approved {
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

    /// A launch whose move failed has started an empty library in Local
    /// (`allow_playback` makes its recordings folder): the next launch still
    /// moves the library left in Roaming into it.
    #[test]
    fn a_library_started_in_local_still_receives_the_one_left_in_roaming() {
        let root = unique_tmp("move-merge");
        let (old, new) = (root.join("Roaming"), root.join("Local"));
        let imported = root.join("interview.mp3");
        data_left_in_roaming(&old, &imported);
        fs::create_dir_all(new.join("library").join("recordings")).unwrap();

        let problems = move_data_in(&old, &new);

        assert!(problems.is_empty(), "{problems:?}");
        let library = new.join("library");
        let recording = library.join("recordings").join("Recording 1.wav");
        assert!(recording.is_file());
        assert_eq!(audio_path(&library, "recorded"), recording.to_string_lossy());
        assert_eq!(audio_path(&library, "imported"), imported.to_string_lossy());
        assert!(!old.exists());
    }

    /// Folio opened twice at once: both start the move, and neither may undo
    /// what the other moved.
    #[test]
    fn two_launches_at_once_lose_nothing() {
        let root = unique_tmp("move-twice");
        let (old, new) = (root.join("Roaming"), root.join("Local"));
        let imported = root.join("interview.mp3");
        data_left_in_roaming(&old, &imported);

        let start = std::sync::Barrier::new(8);
        std::thread::scope(|threads| {
            for _ in 0..8 {
                threads.spawn(|| {
                    start.wait();
                    move_data_in(&old, &new)
                });
            }
        });

        let library = new.join("library");
        let recording = library.join("recordings").join("Recording 1.wav");
        assert!(recording.is_file());
        assert_eq!(audio_path(&library, "recorded"), recording.to_string_lossy());
        assert_eq!(fs::read_to_string(new.join("vocabulary.txt")).unwrap(), "Kindtech\n");
        assert!(!old.exists());
    }

    /// A transcript that couldn't be pointed at its moved recording (its
    /// write failed) is tried again at the next launch.
    #[test]
    fn a_transcript_that_could_not_be_repointed_is_tried_again() {
        let root = unique_tmp("move-retry");
        let (old, new) = (root.join("Roaming"), root.join("Local"));
        let imported = root.join("interview.mp3");
        data_left_in_roaming(&old, &imported);
        // A folder where the update's temp file goes: its write fails, as on a full disk.
        fs::create_dir_all(old.join("library").join("recorded.json.tmp")).unwrap();

        let first = move_data_in(&old, &new);
        fs::remove_dir(new.join("library").join("recorded.json.tmp")).unwrap();
        let second = move_data_in(&old, &new);

        assert_eq!(first.len(), 1, "{first:?}");
        assert!(second.is_empty(), "{second:?}");
        let library = new.join("library");
        let recording = library.join("recordings").join("Recording 1.wav");
        assert_eq!(audio_path(&library, "recorded"), recording.to_string_lossy());
        assert!(!old.exists());
    }

    /// Roaming redirected to a share: Windows writes a recording's canonical
    /// path there as `\\?\UNC\server\share\...`, for `\\server\share\...`.
    #[test]
    fn recordings_on_a_redirected_share_are_repointed() {
        let new_library = unique_tmp("move-unc").join("library");
        let old_library = r"\\fileserver\users\sam\AppData\Roaming\uk.kindtech.folio\library";
        let recovered = r"\\?\UNC\fileserver\users\sam\AppData\Roaming\uk.kindtech.folio\library\recordings\Recording 1.wav";
        save_session_in(&new_library, &json!({ "id": "recovered", "audioPath": recovered })).unwrap();
        crate::system::write_approved_recordings_in(&new_library, &[PathBuf::from(recovered)].into())
            .unwrap();

        let problems = repoint_recordings_in(Path::new(old_library), &new_library);

        let moved = format!(r"\\?\{}\recordings\Recording 1.wav", new_library.display());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(audio_path(&new_library, "recovered"), moved);
        assert_eq!(
            crate::system::approved_recordings_in(&new_library).unwrap(),
            [PathBuf::from(&moved)].into()
        );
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
