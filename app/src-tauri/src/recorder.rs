//! In-app recording with a live transcript.
//!
//! The microphone is captured on its own thread (cpal), converted to 16 kHz
//! mono and appended to a WAV in `<library>/recordings/`. The audio is cut two
//! ways:
//!
//! - **Live captions:** the live VAD (judging a levelled copy) closes
//!   utterances, which are decoded as they close and emitted to the UI. They're
//!   a preview only.
//! - **The record:** with Parakeet, every sample, in ~15 s pieces cut at the
//!   quietest moment (`engine::segment::PieceCutter`), the same rule the file
//!   path uses. VAD gating deleted a third of the words on room-mic meetings
//!   (docs/research/room-mic-capture-2026-11.md). Other models don't take
//!   pieces ([`engine::AsrModel::decodes_pieces`]), so their record is
//!   the captions' VAD utterances.
//!
//! One decoder serves both, captions first; record pieces fill the gaps. On
//! stop, waiting preview captions are dropped, the rest of the record is
//! decoded, and it (optionally with speaker labels from diarizing the whole
//! WAV) becomes a normal transcript.
//!
//! The WAV header is rewritten every few seconds, so a crash leaves a playable
//! file missing at most the last few seconds. The record is saved as it is made
//! too, in the record log ([`crate::record_log`]), so quitting or a crash keeps
//! the transcript: opening the recording later only transcribes the last few
//! seconds. A recording can also be picked up again, after Folio closed during
//! it or to add to its transcript: new audio goes on the end of the same WAV.
//! Recordings are approved in the same registry as picked files, so "Delete
//! transcript and audio" removes them like any other source recording.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use engine::segment::PieceCutter;
use engine::sherpa::{PIECE_S, PIECE_SEARCH_S};
use engine::{
    load_wav_16k_mono, AsrSegment, EngineConfig, SherpaEngine, StreamResampler,
    TranscriptionEngine, VadProfile,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::{
    finish_transcript, label_speakers, resolve_models_dir, speaker_diarizer, EarlierTranscript,
    NewTranscript,
};
use crate::keep_awake::KeepAwake;
use crate::library::SessionRecording;
use crate::microphone::{self, Pick};
use crate::ready_model::{ReadyModel, Taken};
use crate::record_log::{
    addition, cut_back, hold, read_record_log, record_log_path, Join, RecordLog, RecordLogWriter,
};
use crate::system;

const SAMPLE_RATE: u32 = 16_000;
/// Rewrite the WAV header this often (in 16 kHz samples): at most this much
/// audio is lost if the app is killed.
pub(crate) const FLUSH_EVERY: usize = 5 * SAMPLE_RATE as usize;
/// How often the UI gets a level/elapsed update (in 16 kHz samples).
const LEVEL_EVERY: usize = SAMPLE_RATE as usize / 10;
/// Rebuild the recognizer after this long, at a quiet moment: memory grows
/// slowly when one recognizer decodes hundreds of utterances (spike S1 soak).
const RECOGNIZER_REFRESH: Duration = Duration::from_secs(30 * 60);
/// How long a speech model got ready, or left by a recording, stays loaded
/// unused: long enough for the next recording to start with live text, without
/// holding hundreds of MB all day (docs/research/model-loading-2026-12.md).
const KEEP_MODEL: Duration = Duration::from_secs(5 * 60);

/// Which speech model, from which folder.
type ModelKey = (engine::AsrModel, PathBuf);

/// A loaded speech model, and when it was loaded ([`RECOGNIZER_REFRESH`]
/// counts from then).
struct Built {
    recognizer: engine::Recognizer,
    at: Instant,
}

impl Built {
    fn load(engine: &SherpaEngine) -> anyhow::Result<Self> {
        Ok(Self { recognizer: engine.recognizer()?, at: Instant::now() })
    }
}

/// How long that many samples last.
fn seconds(samples: usize) -> f64 {
    samples as f64 / SAMPLE_RATE as f64
}

pub(crate) fn recordings_dir(library: &Path) -> PathBuf {
    library.join("recordings")
}

// ---------------------------------------------------------------------------
// Recording file (pure: no device, no Tauri)
// ---------------------------------------------------------------------------

/// A 16 kHz mono 16-bit WAV being written. The header is kept valid as it
/// grows and forced to disk every few seconds, so the file is readable even if
/// `finish` never runs (crash, power loss).
pub(crate) struct RecordingFile {
    writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    /// Second handle on the same file, for `sync_data`.
    sync: std::fs::File,
    since_flush: usize,
    written: usize,
}

impl RecordingFile {
    /// Create `<library>/recordings/<name>.wav` (never overwriting) and approve
    /// it for deletion. Returns the file and its path.
    pub(crate) fn create_in(library: &Path, name: &str) -> Result<(Self, PathBuf), String> {
        let dir = recordings_dir(library);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let mut path = dir.join(format!("{name}.wav"));
        let mut n = 2;
        let file = loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => break f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    path = dir.join(format!("{name} ({n}).wav"));
                    n += 1;
                }
                Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
            }
        };
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let sync = file
            .try_clone()
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let writer = hound::WavWriter::new(std::io::BufWriter::new(file), spec)
            .map_err(|e| format!("cannot start {}: {e}", path.display()))?;
        let mut rec = Self { writer, sync, since_flush: 0, written: 0 };
        rec.flush()?;
        system::approve_recording_in(library, &path)?;
        Ok((rec, path))
    }

    /// Open a recording of Folio's own to add to its end. Refuses a file
    /// outside `<library>/recordings/`, and a symlink.
    pub(crate) fn append_to(library: &Path, path: &Path) -> Result<(Self, PathBuf), String> {
        let canonical = own_recording(library, path)?;
        repair_wav(&canonical, None)?;
        let fail = |e: String| format!("cannot open {}: {e}", canonical.display());
        let writer = hound::WavWriter::append(&canonical).map_err(|e| fail(e.to_string()))?;
        let spec = writer.spec();
        if (spec.channels, spec.sample_rate, spec.bits_per_sample) != (1, SAMPLE_RATE, 16) {
            return Err(fail("it isn't in the format Folio records".into()));
        }
        let sync = std::fs::OpenOptions::new()
            .write(true)
            .open(&canonical)
            .map_err(|e| fail(e.to_string()))?;
        let written = writer.len() as usize;
        Ok((Self { writer, sync, since_flush: 0, written }, canonical))
    }

    /// Append 16 kHz mono samples in `[-1, 1]`.
    pub(crate) fn append(&mut self, samples: &[f32]) -> Result<(), String> {
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
            self.writer.write_sample(v).map_err(|e| format!("writing recording: {e}"))?;
        }
        self.written += samples.len();
        self.since_flush += samples.len();
        if self.since_flush >= FLUSH_EVERY {
            self.flush()?;
        }
        Ok(())
    }

    /// Append `seconds` of silence (time the microphone was unavailable), so
    /// the recording stays aligned with the clock.
    pub(crate) fn append_silence(&mut self, seconds: f64) -> Result<(), String> {
        let mut left = (seconds.max(0.0) * SAMPLE_RATE as f64).round() as usize;
        let zeros = vec![0.0f32; SAMPLE_RATE as usize];
        while left > 0 {
            let n = left.min(zeros.len());
            self.append(&zeros[..n])?;
            left -= n;
        }
        Ok(())
    }

    /// Write buffered audio, update the header to cover it, and force both to
    /// disk.
    pub(crate) fn flush(&mut self) -> Result<(), String> {
        self.since_flush = 0;
        self.writer.flush().map_err(|e| format!("writing recording: {e}"))?;
        self.sync.sync_data().map_err(|e| format!("writing recording: {e}"))
    }

    pub(crate) fn written(&self) -> usize {
        self.written
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        self.writer.finalize().map_err(|e| format!("finishing recording: {e}"))?;
        self.sync.sync_data().map_err(|e| format!("finishing recording: {e}"))
    }
}

/// Read `len` samples starting at sample `start` from a 16-bit mono WAV that
/// may still be being written (only what is on disk is returned).
pub(crate) fn read_span(path: &Path, start: usize, len: usize) -> Result<Vec<f32>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let (audio, _) =
        wav_data_on_disk(&mut f).map_err(|e| format!("reading {}: {e}", path.display()))?;
    f.seek(SeekFrom::Start(audio + 2 * start as u64))
        .map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut bytes = Vec::with_capacity(2 * len);
    f.take(2 * len as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("reading {}: {e}", path.display()))?;
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
        .collect())
}

/// The recording's path, resolved, if it is one of this app's recordings
/// (directly inside `<library>/recordings/`, and not a symlink).
pub(crate) fn own_recording(library: &Path, path: &Path) -> Result<PathBuf, String> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("not a Folio recording: {}", path.display()));
    }
    let dir = recordings_dir(library)
        .canonicalize()
        .map_err(|e| format!("cannot resolve recordings folder: {e}"))?;
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    if canonical.parent() != Some(dir.as_path()) {
        return Err(format!("not a Folio recording: {}", path.display()));
    }
    Ok(canonical)
}

/// Where the notes typed during a recording are kept until it stops:
/// `<recording>.notes.txt`, next to the WAV.
fn notes_path(recording: &Path) -> PathBuf {
    recording.with_extension("notes.txt")
}

/// The half-written copy a notes save renames into place.
fn notes_tmp_path(recording: &Path) -> PathBuf {
    recording.with_extension("notes.txt.tmp")
}

static NOTES_LOCK: Mutex<()> = Mutex::new(());

/// Held while saving or deleting notes files, so a save can't recreate notes
/// that a delete has just removed.
pub(crate) fn notes_lock() -> std::sync::MutexGuard<'static, ()> {
    NOTES_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Save the notes for a recording that still exists, replacing the file
/// atomically so a crash leaves either the old notes or the new ones.
pub(crate) fn save_recording_notes_in(library: &Path, recording: &Path, text: &str) -> Result<(), String> {
    let _guard = notes_lock();
    write_notes(&own_recording(library, recording)?, text.as_bytes())
}

/// The caller holds [`notes_lock`].
fn write_notes(recording: &Path, notes: &[u8]) -> Result<(), String> {
    let tmp = notes_tmp_path(recording);
    std::fs::write(&tmp, notes).map_err(|e| format!("cannot save notes: {e}"))?;
    std::fs::rename(&tmp, notes_path(recording)).map_err(|e| format!("cannot save notes: {e}"))
}

/// The notes kept beside a recording: the saved ones, else the half-written
/// copy. `None` when none were typed; a file that can't be read is an error, so
/// it is never deleted unread.
fn read_notes(recording: &Path) -> Result<Option<Vec<u8>>, String> {
    for file in [notes_path(recording), notes_tmp_path(recording)] {
        match std::fs::read(&file) {
            Ok(notes) => return Ok(Some(notes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot read the notes {}: {e}", file.display())),
        }
    }
    Ok(None)
}

/// The files kept beside one of this app's recordings until its transcript is
/// saved: the notes (saved or half-written) and the record log. Works after the
/// recording itself has been deleted.
pub(crate) fn files_beside(library: &Path, recording: &Path) -> Vec<PathBuf> {
    let Ok(dir) = recordings_dir(library).canonicalize() else { return Vec::new() };
    let (Some(parent), Some(name)) = (recording.parent(), recording.file_name()) else {
        return Vec::new();
    };
    if parent.canonicalize().ok().as_deref() != Some(dir.as_path()) {
        return Vec::new();
    }
    let base = dir.join(name);
    [notes_path(&base), notes_tmp_path(&base), record_log_path(&base)]
        .into_iter()
        .filter(|p| std::fs::symlink_metadata(p).is_ok())
        .collect()
}

/// Whether notes were typed during a recording that has no transcript yet.
fn has_notes(recording: &Path) -> bool {
    [notes_path(recording), notes_tmp_path(recording)]
        .iter()
        .any(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
}

/// Remove a recording's notes and record log. The caller holds [`notes_lock`].
fn remove_files_beside(library: &Path, recording: &Path) -> Result<(), String> {
    for path in files_beside(library, recording) {
        std::fs::remove_file(&path)
            .map_err(|e| format!("cannot delete {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Delete a recording this app created, with its notes and record log, and drop its approval.
/// Refuses paths outside `<library>/recordings/`.
pub(crate) fn discard_recording_in(library: &Path, path: &Path) -> Result<(), String> {
    let _guard = notes_lock();
    let canonical = own_recording(library, path)?;
    remove_files_beside(library, &canonical)?;
    std::fs::remove_file(&canonical)
        .map_err(|e| format!("cannot delete {}: {e}", canonical.display()))?;
    system::forget_approved_recording_in(library, &canonical);
    Ok(())
}

// ---------------------------------------------------------------------------
// Recordings left without a transcript (crash recovery)
// ---------------------------------------------------------------------------

/// A recording in `<library>/recordings/` the app was closed or killed during:
/// one no saved transcript uses, or one being added to a saved transcript.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedRecording {
    audio_path: String,
    name: String,
    duration_sec: f64,
    has_notes: bool,
    /// How far into the recording the transcript made during it reaches, from
    /// its record log. `None` without one (an older version of Folio, or the
    /// speech model didn't load): only the audio was kept.
    saved_through_sec: Option<f64>,
    /// The end of that transcript, to show where it stopped.
    last_segments: Vec<AsrSegment>,
    /// The saved transcript the recording was being added to.
    session_id: Option<String>,
}

/// Enough of a record log's last pieces to show the last two things said.
const LAST_SEGMENTS: usize = 3;

/// What recovery found beside the recording.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredRecording {
    /// `None` when none were typed; empty when they were and then cleared.
    notes: Option<String>,
}

/// Where a WAV's audio starts, and how many bytes of it are on disk (which can
/// be more than its header says after a crash).
fn wav_data_on_disk(file: &mut std::fs::File) -> Result<(u64, u64), String> {
    use std::io::{Read, Seek, SeekFrom};
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut head = [0u8; 12];
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    file.read_exact(&mut head).map_err(|_| "not a WAV file".to_string())?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut pos = 12u64;
    while pos + 8 <= len {
        let mut chunk = [0u8; 8];
        file.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        file.read_exact(&mut chunk).map_err(|e| e.to_string())?;
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as u64;
        if &chunk[0..4] == b"data" {
            return Ok((pos + 8, len - (pos + 8)));
        }
        pos += 8 + size + (size & 1);
    }
    Err("the WAV file has no audio".into())
}

/// Make the header cover every whole sample on disk, or only the first `keep`,
/// cutting off the rest. After a crash, the header only covers audio up to its
/// last update, though later audio may already be in the file.
fn repair_wav(path: &Path, keep: Option<usize>) -> Result<(), String> {
    use std::io::{Seek, SeekFrom, Write};
    let fail = |e: String| format!("cannot repair {}: {e}", path.display());
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| fail(e.to_string()))?;
    let (start, bytes) = wav_data_on_disk(&mut file).map_err(fail)?;
    let bytes = (bytes - bytes % 2)
        .min(u32::MAX as u64 - start)
        .min(keep.map_or(u64::MAX, |samples| 2 * samples as u64));
    file.set_len(start + bytes).map_err(|e| fail(e.to_string()))?;
    let mut put = |at: u64, value: u64| -> std::io::Result<()> {
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&(value as u32).to_le_bytes())
    };
    put(4, start + bytes - 8).map_err(|e| fail(e.to_string()))?;
    put(start - 4, bytes).map_err(|e| fail(e.to_string()))?;
    file.sync_all().map_err(|e| fail(e.to_string()))
}

/// Samples of a WAV's audio that are on disk.
fn samples_on_disk(path: &Path) -> Result<usize, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let (_, bytes) = wav_data_on_disk(&mut file)?;
    Ok((bytes / 2) as usize)
}

/// The record log of a recording no saved transcript uses, if it has the record
/// from the start. One left from adding to a transcript since removed doesn't.
fn whole_record_log(recording: &Path) -> Option<RecordLog> {
    read_record_log(recording).filter(|log| addition(&log.joins).is_none())
}

/// The record log of a recording that was being added to the saved transcript
/// `session` when Folio closed, if what was added isn't in that transcript yet.
/// The log can outlive its saving: Folio may close before deleting it.
pub(crate) fn unsaved_addition(recording: &Path, session: &SessionRecording) -> Option<RecordLog> {
    let log = read_record_log(recording)?;
    let added = addition(&log.joins)?;
    let unsaved = added.adding_to.as_ref() == Some(&session.session_id)
        && added.resumed_at != session.last_addition
        && samples_on_disk(recording).ok()? > added.joined_at;
    unsaved.then_some(log)
}

/// Recordings no saved transcript uses, or whose added part isn't in their
/// transcript yet, except the one being recorded, in this Folio (`active`) or
/// another running one.
pub(crate) fn interrupted_recordings_in(
    library: &Path,
    active: Option<&Path>,
) -> Result<Vec<InterruptedRecording>, String> {
    let recordings = own_recordings_in(library);
    if recordings.is_empty() {
        return Ok(Vec::new());
    }
    let used = recordings_with_a_transcript(library);
    let active = active.and_then(|p| p.canonicalize().ok());
    let mut found = Vec::new();
    for canonical in recordings {
        if active.as_ref() == Some(&canonical) || hold(&canonical).is_err() {
            continue;
        }
        let (log, session_id) = match used.get(&canonical) {
            Some(sessions) => {
                let unsaved = |session: &SessionRecording| {
                    Some((unsaved_addition(&canonical, session)?, session.session_id.clone()))
                };
                let Some((log, id)) = sessions.iter().find_map(unsaved) else { continue };
                (Some(log), Some(id))
            }
            None => (whole_record_log(&canonical), None),
        };
        found.push(InterruptedRecording {
            audio_path: canonical.to_string_lossy().into_owned(),
            name: canonical
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            duration_sec: seconds(samples_on_disk(&canonical).unwrap_or(0)),
            has_notes: has_notes(&canonical),
            saved_through_sec: log.as_ref().map(|log| seconds(log.decoded_through)),
            last_segments: log.map_or_else(Vec::new, |log| {
                log.segments[log.segments.len().saturating_sub(LAST_SEGMENTS)..].to_vec()
            }),
            session_id,
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// The recordings (resolved) in Folio's recordings folder; none when it isn't
/// there. Links are left out: they aren't recordings Folio made.
pub(crate) fn own_recordings_in(library: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(recordings_dir(library))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("wav"))
        .filter_map(|path| path.canonicalize().ok())
        .collect()
}

/// The recordings (resolved) that saved transcripts use, each with those
/// transcripts: there can be several, as when one is also imported.
pub(crate) fn recordings_with_a_transcript(library: &Path) -> BTreeMap<PathBuf, Vec<SessionRecording>> {
    let mut used: BTreeMap<PathBuf, Vec<SessionRecording>> = BTreeMap::new();
    for session in crate::library::session_recordings_in(library) {
        if let Ok(recording) = Path::new(&session.audio_path).canonicalize() {
            used.entry(recording).or_default().push(session);
        }
    }
    used
}

fn not_active(canonical: &Path, active: Option<&Path>) -> Result<(), String> {
    if active.and_then(|p| p.canonicalize().ok()).as_deref() == Some(canonical) {
        return Err("That recording is still in progress.".into());
    }
    Ok(())
}

/// Make an interrupted recording whole again (its header covers every sample
/// on disk) and return the notes typed during it.
pub(crate) fn recover_recording_in(
    library: &Path,
    path: &Path,
    active: Option<&Path>,
) -> Result<RecoveredRecording, String> {
    let canonical = own_recording(library, path)?;
    not_active(&canonical, active)?;
    let _held = hold(&canonical)?;
    repair_wav(&canonical, None)?;
    // A crash can cut them off inside a character: keep what is readable.
    let notes = read_notes(&canonical)?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    Ok(RecoveredRecording { notes })
}

/// Delete an interrupted recording with its notes and approval. Refuses one a
/// saved transcript uses: that goes through "Delete transcript and audio".
pub(crate) fn delete_interrupted_recording_in(
    library: &Path,
    path: &Path,
    active: Option<&Path>,
) -> Result<(), String> {
    let canonical = own_recording(library, path)?;
    not_active(&canonical, active)?;
    if recordings_with_a_transcript(library).contains_key(&canonical) {
        return Err("A saved transcript uses this recording, so it was not deleted.".into());
    }
    hold(&canonical)?;
    discard_recording_in(library, path)
}

/// The whole record of a recording Folio closed during: what its log holds,
/// then the audio after that, which `decode` transcribes now (given its first
/// sample, and the samples).
fn record_from_log(
    recording: &Path,
    log: RecordLog,
    mut decode: impl FnMut(usize, Vec<f32>) -> Result<Vec<AsrSegment>, String>,
) -> Result<Vec<AsrSegment>, String> {
    let parts = untranscribed_parts(&log, samples_on_disk(recording)?);
    let mut segments = log.segments;
    for (from, len) in parts {
        segments.extend(decode(from, read_span(recording, from, len)?)?);
    }
    Ok(segments)
}

/// The audio up to `end` that a record log doesn't cover: the first sample and
/// the length of each part. Where the recording was picked up again in it,
/// each side is a part of its own, so no segment crosses that place.
fn untranscribed_parts(log: &RecordLog, end: usize) -> Vec<(usize, usize)> {
    let mut from = log.decoded_through;
    let mut parts = Vec::new();
    for to in log.joins.iter().map(|join| join.joined_at.min(end)).chain([end]) {
        if to > from {
            parts.push((from, to - from));
            from = to;
        }
    }
    parts
}

/// Where a recording was picked up again, and what to put back on Discard.
#[derive(Clone)]
struct Resumed {
    /// Samples recorded before this.
    at: usize,
    /// Bytes its record log had before this.
    log_bytes: u64,
    /// A saved transcript uses the recording, so only the new part is wanted.
    adding: bool,
    /// The notes typed before this. Empty when adding: the transcript has them.
    notes: Vec<u8>,
}

/// The saved transcript `id`, if it uses `recording` (resolved).
fn transcript_of(library: &Path, id: &str, recording: &Path) -> Option<SessionRecording> {
    let session = crate::library::session_recording_in(library, id).ok()?;
    let used = Path::new(&session.audio_path).canonicalize().ok()?;
    (used == recording).then_some(session)
}

/// What is already known of the record of a `recording` (resolved) about to be
/// recorded on: its record log, when Folio closed during it, or nothing, when
/// it is being added to the saved transcript `adding_to`. Refuses one that
/// can't be. The microphone is already open by now, so this reads no more of
/// the library than it has to.
fn log_to_carry_on(
    library: &Path,
    recording: &Path,
    adding_to: Option<&str>,
) -> Result<RecordLog, String> {
    hold(recording)?;
    let log = read_record_log(recording);
    // What Folio closed while adding goes into its own transcript first.
    let unsaved = || {
        let id = addition(&log.as_ref()?.joins)?.adding_to.as_deref()?;
        unsaved_addition(recording, &transcript_of(library, id, recording)?)
    };
    if unsaved().is_some() {
        return Err(
            "What was recorded before Folio closed isn't in its transcript yet. Open that transcript again from Transcripts, then record more.".into(),
        );
    }
    if let Some(id) = adding_to {
        return match transcript_of(library, id, recording) {
            Some(_) => Ok(RecordLog::default()),
            None => Err("This transcript isn't in Transcripts any more, so nothing can be added to it.".into()),
        };
    }
    if recordings_with_a_transcript(library).contains_key(recording) {
        return Err("This recording has a transcript now. Open it from Transcripts, then record more.".into());
    }
    log.filter(|log| addition(&log.joins).is_none())
        .ok_or_else(|| "This recording has no transcript to carry on from.".to_string())
}

/// Undo what was recorded since a recording was picked up again: its audio,
/// record log and notes go back to what they were.
fn undo_recording_in(library: &Path, path: &Path, resumed: &Resumed) -> Result<(), String> {
    let _guard = notes_lock();
    let canonical = own_recording(library, path)?;
    repair_wav(&canonical, Some(resumed.at))?;
    if resumed.adding {
        return remove_files_beside(library, &canonical);
    }
    cut_back(&canonical, resumed.log_bytes)?;
    write_notes(&canonical, &resumed.notes)
}

// ---------------------------------------------------------------------------
// Live session (device + threads)
// ---------------------------------------------------------------------------

enum Control {
    Pause,
    Resume,
    Stop,
    /// The device failed (error callback) or went quiet (watchdog).
    Lost,
    /// The system's default microphone changed; follow it.
    Switch,
}

enum Audio {
    Frames(Vec<f32>),
    Pause,
    Resume,
    /// A different (or the same) device was opened after a loss; `gap_s` of
    /// unrecorded time passed.
    Reopened(Input, f64),
    End,
}

/// The format of an opened input device.
#[derive(Clone)]
struct Input {
    rate: u32,
    channels: u16,
    name: String,
    /// Telephone-band capture: a headset in call mode (Bluetooth HFP) or any
    /// device delivering 16 kHz or less.
    narrowband: bool,
}

/// One closed utterance for the decoder. Past [`MAX_QUEUED`] of backlog, only
/// its position is queued and the decoder reads the samples back from the WAV.
enum Utterance {
    Samples(usize, Vec<f32>),
    Span(usize, usize),
}

impl Utterance {
    fn start(&self) -> usize {
        match self {
            Utterance::Samples(start, _) | Utterance::Span(start, _) => *start,
        }
    }

    fn len(&self) -> usize {
        match self {
            Utterance::Samples(_, s) => s.len(),
            Utterance::Span(_, n) => *n,
        }
    }
}

/// Work for the decoder.
enum Job {
    /// A live caption (preview only).
    Caption(Utterance),
    /// Part of the record, also shown as a caption when the flag is set (a VAD
    /// utterance, for models that don't take pieces).
    Record(Utterance, bool),
}

fn new_cutter() -> PieceCutter {
    PieceCutter::new(SAMPLE_RATE, PIECE_S, PIECE_SEARCH_S)
}

/// Decode one utterance or piece; `Err` if its audio couldn't be read back.
fn decode(path: &Path, recognizer: &engine::Recognizer, utt: Utterance) -> Result<Option<AsrSegment>, String> {
    Ok(match utt {
        Utterance::Samples(start, chunk) => recognizer.decode_utterance(start, &chunk),
        Utterance::Span(start, n) => recognizer.decode_utterance(start, &read_span(path, start, n)?),
    })
}

/// Backlog held in memory before utterances are queued as WAV spans.
const MAX_QUEUED: usize = 120 * SAMPLE_RATE as usize;
/// No callbacks for this long while recording means the device is gone.
const STALL: Duration = Duration::from_secs(3);
/// Reconnection attempts after a device loss.
const RETRY_DELAYS: [u64; 5] = [1, 2, 4, 8, 8];

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Level {
    level: f32,
    speaking: bool,
    elapsed_s: f64,
    /// Seconds of speech waiting to be transcribed for the live captions.
    backlog_s: f64,
    /// Seconds of audio waiting to be transcribed for the record.
    record_backlog_s: f64,
}

#[derive(Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Warnings {
    /// The microphone delivers digital silence (muted, blocked by privacy
    /// settings, or a driver problem).
    silent: bool,
    narrowband: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    message: Option<String>,
    /// Show briefly, then clear.
    transient: bool,
}

/// Raises a warning after a run of digital silence and clears it when sound
/// returns. Room noise, however quiet, is never exactly zero.
pub(crate) struct SilenceWatch {
    run: usize,
    limit: usize,
    warned: bool,
}

impl SilenceWatch {
    pub(crate) fn new(limit_samples: usize) -> Self {
        Self { run: 0, limit: limit_samples, warned: false }
    }

    /// Returns `Some(true)` when the warning starts, `Some(false)` when it clears.
    pub(crate) fn feed(&mut self, samples: &[f32]) -> Option<bool> {
        let mut change = None;
        for &s in samples {
            if s.abs() > 1e-6 {
                self.run = 0;
                if self.warned {
                    self.warned = false;
                    change = Some(false);
                }
            } else {
                self.run += 1;
                if !self.warned && self.run >= self.limit {
                    self.warned = true;
                    change = Some(true);
                }
            }
        }
        change
    }

    pub(crate) fn reset(&mut self) -> Option<bool> {
        self.run = 0;
        std::mem::replace(&mut self.warned, false).then_some(false)
    }
}

/// A jump in the wall clock this long between two passes of the capture loop
/// (which runs at least once a second) means the computer may have slept,
/// however briefly.
const WAKE_GAP: Duration = Duration::from_secs(5);
/// A jump this long is reported as a stretch the computer slept through. Over
/// a minute, so the two times shown always differ.
const SLEEP_GAP: Duration = Duration::from_secs(60);

/// Notices the computer sleeping while recording: nothing runs while it
/// sleeps, so the wall clock jumps between two passes of the capture loop.
pub(crate) struct SleepWatch {
    last: SystemTime,
}

/// What the wall clock shows happened since the last pass of the capture loop.
#[derive(Debug, PartialEq)]
pub(crate) enum Woke {
    /// The loop was held up for a few seconds: a brief sleep, or a slow device.
    Briefly,
    /// The computer slept through this stretch.
    After(SystemTime, SystemTime),
}

impl SleepWatch {
    pub(crate) fn new(now: SystemTime) -> Self {
        Self { last: now }
    }

    /// Whether the computer may have slept since the last pass, and through
    /// what stretch if it slept for long. A clock set back is not sleep.
    pub(crate) fn pass(&mut self, now: SystemTime) -> Option<Woke> {
        let last = std::mem::replace(&mut self.last, now);
        match now.duration_since(last) {
            Ok(gap) if gap > SLEEP_GAP => Some(Woke::After(last, now)),
            Ok(gap) if gap > WAKE_GAP => Some(Woke::Briefly),
            _ => None,
        }
    }
}

/// A stretch the computer slept through while recording, in local clock time
/// (`record-slept`, and a note on the transcript). Nothing was recorded then.
#[derive(Serialize)]
struct Slept {
    from: String,
    to: String,
}

impl Slept {
    fn new(from: SystemTime, to: SystemTime) -> Self {
        let clock = |t: SystemTime| chrono::DateTime::<chrono::Local>::from(t).format("%H:%M").to_string();
        Self { from: clock(from), to: clock(to) }
    }
}

/// Time the microphone was unavailable while recording (not while paused),
/// which is written to the WAV as silence when the device comes back.
pub(crate) struct OutageClock {
    counted: Duration,
    since: Option<Instant>,
}

impl OutageClock {
    pub(crate) fn start(lost_at: Instant, paused: bool) -> Self {
        Self { counted: Duration::ZERO, since: (!paused).then_some(lost_at) }
    }

    pub(crate) fn pause(&mut self, now: Instant) {
        if let Some(since) = self.since.take() {
            self.counted += now.saturating_duration_since(since);
        }
    }

    pub(crate) fn resume(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    pub(crate) fn gap(&self, now: Instant) -> Duration {
        self.counted + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }
}

/// Whether a stream error means the device must be reopened. Glitches (xruns),
/// automatic rerouting and refused real-time priority leave the stream running.
fn needs_reopen(kind: cpal::ErrorKind) -> bool {
    matches!(
        kind,
        cpal::ErrorKind::DeviceNotAvailable
            | cpal::ErrorKind::StreamInvalidated
            | cpal::ErrorKind::HostUnavailable
            | cpal::ErrorKind::DeviceBusy
            | cpal::ErrorKind::BackendError
    )
}

struct Active {
    path: PathBuf,
    cfg: EngineConfig,
    control: Sender<Control>,
    /// Ends with the stretches the computer slept through.
    capture: JoinHandle<Vec<Slept>>,
    process: JoinHandle<Result<(), String>>,
    /// Ends with why the speech model couldn't be loaded, if it couldn't, and
    /// the record log.
    decode: JoinHandle<(Option<String>, RecordLogWriter)>,
    segments: Arc<Mutex<Vec<AsrSegment>>>,
    /// Record samples that couldn't be read back for decoding.
    unread: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    /// Set when recording was picked up again rather than started.
    resumed: Option<Resumed>,
    /// Every point the recording was picked up again at.
    joins: Vec<Join>,
}

pub struct RecorderState {
    active: Mutex<Option<Active>>,
    /// Held by [`finish`] until the last of the audio is in the WAV.
    writing: Mutex<()>,
    /// Stop was pressed, and the transcript is still being made.
    finishing: AtomicBool,
    /// The speech model for the next recording, while it is kept.
    model: ReadyModel<ModelKey, Built>,
}

impl Default for RecorderState {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            writing: Mutex::default(),
            finishing: AtomicBool::default(),
            model: ReadyModel::new(KEEP_MODEL),
        }
    }
}

/// Release the speech model kept for the next recording: something else is
/// about to load one, and two would be held at once.
pub(crate) fn release_ready_model(app: &AppHandle) {
    app.state::<RecorderState>().model.release();
}

/// Start loading speech model `model` for the next recording, as the Record
/// page opens, so live text needn't wait for it. Returns once it is loading.
/// Recording takes it over, waiting for it if it is still loading; unused, it
/// is released after [`KEEP_MODEL`]. Nothing happens while recording.
#[tauri::command]
pub async fn prepare_speech_model(app: AppHandle, model: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if is_recording(&app) {
            return Ok(());
        }
        let mut cfg = EngineConfig::new("");
        cfg.asr_model = crate::commands::parse_asr_model(model.as_deref());
        cfg.models_dir = resolve_models_dir(&app, cfg.asr_model)?;
        let engine = SherpaEngine::new(&cfg).map_err(|e| e.to_string())?;
        let key = (cfg.asr_model, cfg.models_dir);
        app.state::<RecorderState>()
            .model
            .get_ready(key, move || Built::load(&engine).map_err(|e| e.to_string()));
        Ok(())
    })
    .await
    .map_err(|e| format!("preparing the speech model failed: {e}"))?
}

/// Whether a recording is running, or still being turned into its transcript.
pub(crate) fn is_recording(app: &AppHandle) -> bool {
    let state = app.state::<RecorderState>();
    let active = state.active.lock().unwrap().is_some();
    active || state.finishing.load(Ordering::Relaxed)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedRecording {
    audio_path: String,
    /// The system was asked to stay awake while recording.
    keeps_awake: bool,
    /// Where in the recording it was picked up again, when it was.
    resumed_at_sec: Option<f64>,
    /// The speech model was ready, so live text is too.
    live_ready: bool,
}

/// A point where a recording was picked up again.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContinuedAt {
    at_sec: f64,
    resumed_at: String,
}

/// A transcript of one of Folio's own recordings, as Stop and opening one
/// Folio closed during return it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedTranscript {
    #[serde(flatten)]
    transcript: NewTranscript,
    /// Where recording was picked up again, in order.
    joins: Vec<ContinuedAt>,
    /// How much of the recording the transcript covers.
    recorded_sec: f64,
}

impl RecordedTranscript {
    /// `joins`: every one in the recording's log. What was added to a saved
    /// transcript covers the recording only from there.
    fn new(transcript: NewTranscript, recording: &Path, joins: Vec<Join>) -> Self {
        let since = addition(&joins).map_or(0, |join| join.joined_at);
        let end = samples_on_disk(recording).unwrap_or(since);
        Self {
            transcript,
            joins: joins
                .into_iter()
                .map(|join| ContinuedAt { at_sec: seconds(join.joined_at), resumed_at: join.resumed_at })
                .collect(),
            recorded_sec: seconds(end.saturating_sub(since)),
        }
    }
}

fn to_f32<T>(data: &[T]) -> Vec<f32>
where
    T: cpal::Sample,
    f32: cpal::FromSample<T>,
{
    data.iter().map(|s| s.to_sample::<f32>()).collect()
}

/// Milliseconds since `t0`, for the stall watchdog.
fn ms_since(t0: Instant) -> u64 {
    t0.elapsed().as_millis() as u64
}

/// The microphone to record with: the `chosen` one if it's connected, else
/// the system default. Also says which of those it is.
fn input_device(chosen: Option<&microphone::Device>) -> Result<(cpal::Device, Pick), String> {
    let mut connected = if chosen.is_some() { microphone::connected() } else { Vec::new() };
    let listed: Vec<_> = connected.iter().map(|(_, device)| device.clone()).collect();
    let pick = microphone::pick(chosen, &listed);
    if let Pick::Chosen(i) = pick {
        return Ok((connected.swap_remove(i).0, pick));
    }
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| "No microphone found. Connect one and try again.".to_string())?;
    Ok((device, pick))
}

/// What the recording page says when the system default stands in for the
/// chosen microphone.
fn not_connected(chosen: &microphone::Device, default: &str) -> String {
    format!(
        "{} isn't connected, so Folio is recording with the system default, {default}.",
        chosen.name
    )
}

/// Open the chosen microphone, or the system default, on the current thread,
/// not yet started (call `play` once its format has been announced). Frames
/// go to `tx`; device errors and every callback are reported for the watchdog.
fn open_input(
    app: AppHandle,
    tx: Sender<Audio>,
    lost: Sender<Control>,
    last_frame: Arc<std::sync::atomic::AtomicU64>,
    t0: Instant,
    chosen: Option<&microphone::Device>,
) -> Result<(cpal::Stream, Input, Pick), String> {
    let (device, pick) = input_device(chosen)?;
    let description = device.description().ok();
    let name = description
        .as_ref()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|| "the default microphone".to_string());
    let bluetooth = description
        .as_ref()
        .is_some_and(|d| d.interface_type() == cpal::InterfaceType::Bluetooth);
    let supported = device.default_input_config().map_err(mic_error)?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let input = Input {
        rate: config.sample_rate,
        channels: config.channels,
        narrowband: bluetooth || config.sample_rate <= SAMPLE_RATE,
        name,
    };
    let on_error = move |e: cpal::Error| {
        if needs_reopen(e.kind()) {
            let _ = lost.send(Control::Lost);
        } else if e.kind() == cpal::ErrorKind::PermissionDenied {
            let _ = app.emit("record-error", mic_error(e));
        }
    };
    macro_rules! build {
        ($t:ty) => {{
            let (tx, last_frame) = (tx.clone(), last_frame.clone());
            device.build_input_stream::<$t, _, _>(
                config.clone(),
                move |data: &[$t], _| {
                    last_frame.store(ms_since(t0), Ordering::Relaxed);
                    let _ = tx.send(Audio::Frames(to_f32(data)));
                },
                on_error,
                None,
            )
        }};
    }
    let stream = match format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::F64 => build!(f64),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::U8 => build!(u8),
        cpal::SampleFormat::I8 => build!(i8),
        other => return Err(format!("Unsupported microphone sample format: {other:?}")),
    }
    .map_err(mic_error)?;
    Ok((stream, input, pick))
}

fn mic_error(e: cpal::Error) -> String {
    let hint = if cfg!(target_os = "windows") {
        " Check Settings > Privacy & security > Microphone, and allow desktop apps to use it."
    } else if cfg!(target_os = "macos") {
        " Check System Settings > Privacy & Security > Microphone, and allow Folio."
    } else {
        ""
    };
    format!("Cannot use the microphone: {e}.{hint}")
}

/// Tell the UI which microphone is recording.
fn announce_device(app: &AppHandle, name: &str) {
    let _ = app.emit("record-device", name);
}

fn status(app: &AppHandle, message: Option<String>, transient: bool) {
    let _ = app.emit("record-status", Status { message, transient });
}

/// Capture thread: owns the stream (not `Send` on every platform), turns
/// control messages into stream pause/play plus markers in the audio queue,
/// and reopens the microphone when the device fails or goes quiet. It records
/// from the microphone chosen when it starts; when that one isn't connected,
/// or there's no choice, it follows the system default as that changes.
/// While it runs it keeps the computer awake, reports any stretch the
/// computer slept through anyway, and returns them all when it ends.
fn capture_thread(
    app: AppHandle,
    tx: Sender<Audio>,
    control_tx: Sender<Control>,
    control: Receiver<Control>,
    ready: Sender<Result<(Input, bool), String>>,
) -> Vec<Slept> {
    // Held until this thread ends, so the computer stays awake exactly as long
    // as the microphone is open.
    let mut awake = KeepAwake::begin();
    let t0 = Instant::now();
    let last_frame = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let chosen = crate::preferences::load(&app).microphone;
    let open = || {
        open_input(app.clone(), tx.clone(), control_tx.clone(), last_frame.clone(), t0, chosen.as_ref())
    };
    // Said when the system default stands in for the chosen microphone.
    let standing_in = |pick: Pick, name: &str| match (pick, &chosen) {
        (Pick::NotConnected, Some(chosen)) => Some(not_connected(chosen, name)),
        _ => None,
    };
    let start = |s: &cpal::Stream| {
        last_frame.store(ms_since(t0), Ordering::Relaxed);
        s.play().map_err(mic_error)
    };
    let (mut stream, mut device_name, mut follows_default) =
        match open().and_then(|(s, input, pick)| start(&s).map(|()| (s, input, pick))) {
            Ok((stream, input, pick)) => {
                let name = input.name.clone();
                let _ = ready.send(Ok((input, awake.is_some())));
                announce_device(&app, &name);
                if let Some(message) = standing_in(pick, &name) {
                    status(&app, Some(message), false);
                }
                (Some(stream), name, pick.follows_default())
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return Vec::new();
            }
        };
    let mut paused = false;
    // Every reconnection attempt failed; a new default microphone can still recover.
    let mut gave_up = false;
    let mut sleep = SleepWatch::new(SystemTime::now());
    let mut slept = Vec::new();
    loop {
        if let Some(woke) = sleep.pass(SystemTime::now()) {
            // Windows ends the request when the computer sleeps, however
            // briefly: ask again. The old one ends as it's dropped.
            if let Some(renewed) = KeepAwake::begin() {
                awake.replace(renewed);
            }
            if let Woke::After(from, to) = woke {
                // While paused nothing was being recorded anyway.
                if !paused {
                    let gap = Slept::new(from, to);
                    let _ = app.emit("record-slept", &gap);
                    slept.push(gap);
                }
            }
        }
        let msg = match control.recv_timeout(Duration::from_secs(1)) {
            Ok(msg) => msg,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let quiet = ms_since(t0).saturating_sub(last_frame.load(Ordering::Relaxed));
                if !paused && stream.is_some() && quiet >= STALL.as_millis() as u64 {
                    Control::Lost
                } else if (gave_up || (stream.is_some() && follows_default))
                    && microphone::default_name().is_some_and(|name| name != device_name)
                {
                    Control::Switch
                } else {
                    continue;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match msg {
            Control::Pause => {
                paused = true;
                if let Some(s) = &stream {
                    let _ = s.pause();
                }
                let _ = tx.send(Audio::Pause);
            }
            Control::Resume => {
                paused = false;
                let _ = tx.send(Audio::Resume);
                if let Some(s) = &stream {
                    let _ = s.play();
                    last_frame.store(ms_since(t0), Ordering::Relaxed);
                }
            }
            Control::Stop => break,
            Control::Switch => {
                // Stop the old device first, so its last frames are queued before
                // the new format is announced.
                stream = None;
                let switched_at = Instant::now();
                match open() {
                    Ok((s, input, pick)) => {
                        let gap = if paused { 0.0 } else { switched_at.elapsed().as_secs_f64() };
                        device_name = input.name.clone();
                        follows_default = pick.follows_default();
                        let _ = tx.send(Audio::Reopened(input, gap));
                        if !paused && start(&s).is_err() {
                            let _ = control_tx.send(Control::Lost);
                        }
                        stream = Some(s);
                        gave_up = false;
                        announce_device(&app, &device_name);
                        status(&app, Some(format!("Switched to {device_name}.")), true);
                    }
                    // The new default can't be opened: treat it like a lost device.
                    Err(_) => {
                        let _ = control_tx.send(Control::Lost);
                    }
                }
            }
            Control::Lost => {
                if gave_up {
                    continue;
                }
                stream = None;
                // Audio stopped arriving at the last callback.
                let lost_at = t0 + Duration::from_millis(last_frame.load(Ordering::Relaxed));
                let mut outage = OutageClock::start(lost_at, paused);
                status(&app, Some("Microphone disconnected — reconnecting…".into()), false);
                let mut stop = false;
                for delay in RETRY_DELAYS {
                    match control.recv_timeout(Duration::from_secs(delay)) {
                        Ok(Control::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            stop = true;
                            break;
                        }
                        // Pause/Resume still reach the processor, so it drops or keeps
                        // frames correctly once a device is back.
                        Ok(Control::Pause) => {
                            paused = true;
                            outage.pause(Instant::now());
                            let _ = tx.send(Audio::Pause);
                        }
                        Ok(Control::Resume) => {
                            paused = false;
                            outage.resume(Instant::now());
                            let _ = tx.send(Audio::Resume);
                        }
                        _ => {}
                    }
                    if let Ok((s, input, pick)) = open() {
                        // Announce the new format before any of its frames are queued.
                        let name = input.name.clone();
                        device_name = name.clone();
                        follows_default = pick.follows_default();
                        let now = Instant::now();
                        let _ = tx.send(Audio::Reopened(input, outage.gap(now).as_secs_f64()));
                        // That gap is now in the recording; count afresh if this attempt fails.
                        outage = OutageClock::start(now, paused);
                        if !paused && start(&s).is_err() {
                            continue;
                        }
                        announce_device(&app, &name);
                        match standing_in(pick, &name) {
                            Some(message) => status(&app, Some(message), false),
                            None => status(&app, Some(format!("Reconnected to {name}.")), true),
                        }
                        gave_up = false;
                        stream = Some(s);
                        break;
                    }
                }
                if stop {
                    break;
                }
                if stream.is_none() {
                    gave_up = true;
                    status(&app, None, false);
                    let _ = app.emit(
                        "record-error",
                        "The microphone could not be reopened. Press Stop to keep what was recorded.",
                    );
                }
            }
        }
    }
    drop(stream);
    let _ = tx.send(Audio::End);
    slept
}

/// Processing thread: resample, write, VAD, and hand utterances to the decoder.
/// `untranscribed` is audio from before the recording was picked up again that
/// isn't in its record log (each part's first sample, and its samples): it goes first.
#[allow(clippy::too_many_arguments)]
fn process_thread(
    app: AppHandle,
    engine: SherpaEngine,
    file: RecordingFile,
    input: Input,
    audio: Receiver<Audio>,
    jobs: Sender<Job>,
    backlog: Arc<AtomicUsize>,
    record_backlog: Arc<AtomicUsize>,
    in_pieces: bool,
    untranscribed: Vec<(usize, Vec<f32>)>,
) -> Result<(), String> {
    let vad = engine.vad(VadProfile::LIVE).map_err(|e| e.to_string())?;
    let mut resampler = StreamResampler::new(input.rate, input.channels).map_err(|e| e.to_string())?;
    let base = file.written();
    let mut p = Processor {
        app,
        file,
        vad,
        pieces: in_pieces.then(new_cutter),
        jobs,
        backlog,
        record_backlog,
        base,
        since_level: 0,
        level_acc: 0.0,
        silence: SilenceWatch::new(3 * SAMPLE_RATE as usize),
        warnings: Warnings { silent: false, narrowband: input.narrowband },
    };
    p.emit_warnings();
    for (start, samples) in untranscribed {
        p.queue_untranscribed(start, &samples)?;
    }
    // Frames are dropped here while paused, even if the device ignores pause.
    let mut paused = false;
    while let Ok(msg) = audio.recv() {
        match msg {
            Audio::Frames(_) if paused => {}
            Audio::Frames(frames) => {
                let out = resampler.push(&frames).map_err(|e| e.to_string())?;
                p.samples(&out)?;
            }
            Audio::Pause => {
                paused = true;
                p.close_utterance()?;
                p.file.flush()?;
                let change = p.silence.reset();
                p.set_silent(change);
            }
            Audio::Resume => {
                paused = false;
                p.restart_vad();
            }
            Audio::Reopened(input, gap_s) => {
                let tail = resampler.finish().map_err(|e| e.to_string())?;
                p.samples(&tail)?;
                p.close_utterance()?;
                p.file.append_silence(gap_s)?;
                p.restart_vad();
                let change = p.silence.reset();
                p.set_silent(change);
                resampler = StreamResampler::new(input.rate, input.channels).map_err(|e| e.to_string())?;
                if p.warnings.narrowband != input.narrowband {
                    p.warnings.narrowband = input.narrowband;
                    p.emit_warnings();
                }
            }
            Audio::End => break,
        }
    }
    let tail = resampler.finish().map_err(|e| e.to_string())?;
    p.samples(&tail)?;
    p.close_utterance()?;
    p.file.finish()
}

struct Processor {
    app: AppHandle,
    file: RecordingFile,
    vad: engine::Vad,
    /// Cuts the record's pieces; `None` when the record is the VAD utterances.
    pieces: Option<PieceCutter>,
    jobs: Sender<Job>,
    /// Caption samples queued for the decoder and not yet transcribed.
    backlog: Arc<AtomicUsize>,
    /// Record samples queued for the decoder and not yet transcribed.
    record_backlog: Arc<AtomicUsize>,
    /// VAD and piece positions restart after a pause; `base` maps them back
    /// onto the WAV.
    base: usize,
    since_level: usize,
    level_acc: f64,
    silence: SilenceWatch,
    warnings: Warnings,
}

impl Processor {
    fn send(&self, closed: Vec<(usize, Vec<f32>)>) {
        for (start, chunk) in closed {
            let start = self.base + start;
            let queued = self.backlog.fetch_add(chunk.len(), Ordering::Relaxed);
            let utt = if queued + chunk.len() > MAX_QUEUED {
                Utterance::Span(start, chunk.len())
            } else {
                Utterance::Samples(start, chunk)
            };
            if self.pieces.is_some() {
                let _ = self.jobs.send(Job::Caption(utt));
            } else {
                self.record_backlog.fetch_add(utt.len(), Ordering::Relaxed);
                let _ = self.jobs.send(Job::Record(utt, true));
            }
        }
    }

    /// Queue record pieces. The decoder reads them back from the WAV, so the
    /// file is flushed first.
    fn send_pieces(&mut self, pieces: Vec<(usize, usize)>) -> Result<(), String> {
        if pieces.is_empty() {
            return Ok(());
        }
        self.file.flush()?;
        for (start, len) in pieces {
            self.record_backlog.fetch_add(len, Ordering::Relaxed);
            let _ = self.jobs.send(Job::Record(Utterance::Span(self.base + start, len), false));
        }
        Ok(())
    }

    /// Close the open utterance and the open piece (pause, reconnection, end).
    fn close_utterance(&mut self) -> Result<(), String> {
        let closed = self.vad.flush();
        self.send(closed);
        let last = self.pieces.as_mut().and_then(PieceCutter::flush).into_iter().collect();
        self.send_pieces(last)
    }

    /// Queue audio already in the recording, from `start`, for the record.
    fn queue_untranscribed(&mut self, start: usize, samples: &[f32]) -> Result<(), String> {
        self.base = start;
        if let Some(cutter) = &mut self.pieces {
            let pieces = cutter.push(samples);
            self.send_pieces(pieces)?;
        } else {
            let closed = self.vad.accept(samples);
            self.send(closed);
        }
        self.close_utterance()?;
        self.restart_vad();
        Ok(())
    }

    fn restart_vad(&mut self) {
        self.vad.reset();
        if self.pieces.is_some() {
            self.pieces = Some(new_cutter());
        }
        self.base = self.file.written();
    }

    fn emit_warnings(&self) {
        let _ = self.app.emit("record-warnings", &self.warnings);
    }

    fn set_silent(&mut self, change: Option<bool>) {
        if let Some(silent) = change {
            self.warnings.silent = silent;
            self.emit_warnings();
        }
    }

    fn samples(&mut self, samples: &[f32]) -> Result<(), String> {
        self.file.append(samples)?;
        if let Some(cutter) = &mut self.pieces {
            let pieces = cutter.push(samples);
            self.send_pieces(pieces)?;
        }
        let closed = self.vad.accept(samples);
        self.send(closed);
        let change = self.silence.feed(samples);
        self.set_silent(change);
        self.level_acc += samples.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>();
        self.since_level += samples.len();
        if self.since_level >= LEVEL_EVERY {
            let rms = (self.level_acc / self.since_level as f64).sqrt() as f32;
            let elapsed_s = seconds(self.file.written());
            crate::anywhere::elapsed(&self.app, elapsed_s);
            let _ = self.app.emit(
                "record-level",
                Level {
                    level: (rms * 4.0).min(1.0),
                    speaking: self.vad.speaking(),
                    elapsed_s,
                    backlog_s: seconds(self.backlog.load(Ordering::Relaxed)),
                    record_backlog_s: seconds(self.record_backlog.load(Ordering::Relaxed)),
                },
            );
            self.since_level = 0;
            self.level_acc = 0.0;
        }
        Ok(())
    }
}

/// Decoder thread. Captions are decoded first, in order, and emitted; the
/// record fills the gaps and becomes the transcript. After Stop, waiting
/// preview captions are dropped and progress is reported through the rest of
/// the record. Each piece of the record goes into `log` as it is decoded.
/// Record audio that can't be read back is counted in `unread`.
///
/// It takes the speech model `ready`, waiting for it if it is still loading,
/// or else loads it, while recording has already started, and works through
/// what queued meanwhile. If the model can't be loaded it says so
/// (`record-live-failed`), only empties the queue from then on, and returns
/// why when it ends. It returns the log too, which holds the recording for this
/// Folio until its transcript is made. At the end the model is handed back
/// for the next recording ([`stop_recording`] may release it).
#[allow(clippy::too_many_arguments)]
fn decode_thread(
    app: AppHandle,
    engine: SherpaEngine,
    key: ModelKey,
    ready: Taken<Built>,
    path: PathBuf,
    jobs: Receiver<Job>,
    segments: Arc<Mutex<Vec<AsrSegment>>>,
    backlog: Arc<AtomicUsize>,
    record_backlog: Arc<AtomicUsize>,
    unread: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    mut log: RecordLogWriter,
) -> (Option<String>, RecordLogWriter) {
    let loaded = match ready.into_model() {
        Some(built) => Ok(built),
        None => Built::load(&engine),
    };
    let (built, model_failed) = match loaded {
        Ok(built) => {
            let _ = app.emit("record-live-ready", ());
            (Some(built), None)
        }
        Err(e) => {
            let _ = app.emit("record-live-failed", ());
            let _ = app.emit(
                "record-error",
                format!(
                    "Folio couldn't load the speech model: {e}. The audio is still being recorded. Press Stop to keep it: Folio offers to transcribe it the next time it opens."
                ),
            );
            (None, Some(e.to_string()))
        }
    };
    let mut built_at = built.as_ref().map_or_else(Instant::now, |b| b.at);
    let mut recognizer = built.map(|b| b.recognizer);
    // Samples transcribed since Stop, for the drain progress bar.
    let mut drained = 0usize;
    let mut captions: VecDeque<Utterance> = VecDeque::new();
    let mut pieces: VecDeque<(Utterance, bool)> = VecDeque::new();
    let mut open = true;
    loop {
        // Take everything waiting; block only when there's nothing to do.
        fn queue(job: Job, captions: &mut VecDeque<Utterance>, pieces: &mut VecDeque<(Utterance, bool)>) {
            match job {
                Job::Caption(utt) => captions.push_back(utt),
                Job::Record(utt, caption) => pieces.push_back((utt, caption)),
            }
        }
        while let Ok(job) = jobs.try_recv() {
            queue(job, &mut captions, &mut pieces);
        }
        if open && captions.is_empty() && pieces.is_empty() {
            match jobs.recv() {
                Ok(job) => queue(job, &mut captions, &mut pieces),
                Err(_) => open = false,
            }
            continue;
        }
        let finishing = stopping.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed);
        if finishing {
            // Captions are only a preview: once stopping, skip them.
            for utt in captions.drain(..) {
                backlog.fetch_sub(utt.len(), Ordering::Relaxed);
            }
        }
        if let Some(utt) = captions.pop_front() {
            let len = utt.len();
            // A preview: a caption that can't be read back is just not shown.
            if let Some(Ok(Some(seg))) = recognizer.as_ref().map(|r| decode(&path, r, utt)) {
                let _ = app.emit("record-utterance", &seg);
            }
            backlog.fetch_sub(len, Ordering::Relaxed);
        } else if let Some((utt, caption)) = pieces.pop_front() {
            let (start, len) = (utt.start(), utt.len());
            if let Some(recognizer) = recognizer.as_ref().filter(|_| !cancel.load(Ordering::Relaxed)) {
                match decode(&path, recognizer, utt) {
                    Ok(segment) => {
                        log.piece(start, len, segment.as_ref());
                        if let Some(seg) = segment {
                            if caption {
                                let _ = app.emit("record-utterance", &seg);
                            }
                            segments.lock().unwrap().push(seg);
                        }
                    }
                    Err(e) => {
                        eprintln!("recording: part of the record couldn't be read: {e}");
                        unread.fetch_add(len, Ordering::Relaxed);
                        log.end();
                    }
                }
            }
            if caption {
                backlog.fetch_sub(len, Ordering::Relaxed);
            }
            let remaining = record_backlog.fetch_sub(len, Ordering::Relaxed).saturating_sub(len);
            if stopping.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
                drained += len;
                let total = drained + remaining;
                let _ = app.emit(
                    "transcribe-progress",
                    engine::Progress::new(
                        "transcribing",
                        (drained / SAMPLE_RATE as usize) as u32,
                        (total / SAMPLE_RATE as usize) as u32,
                        0.9 * drained as f32 / total.max(1) as f32,
                    ),
                );
            }
        } else if !open {
            break;
        }
        if recognizer.is_some() && built_at.elapsed() >= RECOGNIZER_REFRESH {
            if let Ok(fresh) = engine.recognizer() {
                recognizer = Some(fresh);
            }
            built_at = Instant::now();
        }
    }
    let kept = recognizer.map(|recognizer| Built { recognizer, at: built_at });
    app.state::<RecorderState>().model.hand_back(key, kept);
    (model_failed, log)
}

/// How a recording is named, from when it started.
pub(crate) const NAME_FORMAT: &str = "Recording %Y-%m-%d %H-%M-%S";

fn local_name() -> String {
    chrono::Local::now().format(NAME_FORMAT).to_string()
}

/// What a recording writes to, and what it already holds if it is picked up
/// again.
struct Prepared {
    file: RecordingFile,
    path: PathBuf,
    writer: RecordLogWriter,
    log: RecordLog,
    resumed: Option<Resumed>,
    /// Audio from before it was picked up that still has to be transcribed.
    untranscribed: Vec<(usize, Vec<f32>)>,
}

fn prepare_new(library: &Path) -> Result<Prepared, String> {
    let (file, path) = RecordingFile::create_in(library, &local_name())?;
    let (writer, log) = (RecordLogWriter::new(&path), RecordLog::default());
    Ok(Prepared { file, path, writer, log, resumed: None, untranscribed: Vec::new() })
}

/// Open one of Folio's recordings to record on at its end, and note that in its
/// record log: one Folio closed during, or, with `adding_to`, the recording of
/// that saved transcript, which gets a new log for the part being added.
fn prepare_to_continue(
    library: &Path,
    path: &Path,
    adding_to: Option<&str>,
) -> Result<Prepared, String> {
    let canonical = own_recording(library, path)?;
    let mut log = log_to_carry_on(library, &canonical, adding_to)?;
    let mut writer = RecordLogWriter::resume(&canonical, log.valid_bytes)?;
    let (file, path) = RecordingFile::append_to(library, &canonical)?;
    let adding = adding_to.is_some();
    let resumed = Resumed {
        at: file.written(),
        log_bytes: log.valid_bytes,
        adding,
        notes: if adding { Vec::new() } else { read_notes(&path)?.unwrap_or_default() },
    };
    let parts = if adding { Vec::new() } else { untranscribed_parts(&log, resumed.at) };
    let untranscribed = parts
        .into_iter()
        .map(|(from, len)| Ok((from, read_span(&path, from, len)?)))
        .collect::<Result<_, String>>()?;
    let join = Join {
        joined_at: resumed.at,
        resumed_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        adding_to: adding_to.map(str::to_string),
    };
    writer.join(join.clone())?;
    log.joins.push(join);
    Ok(Prepared { file, path, writer, log, resumed: Some(resumed), untranscribed })
}

/// Start recording from the chosen microphone, or the system default. Checks
/// the model is there, opens the device, and returns the path of the new
/// recording as soon as it records. It takes over the model got ready for it
/// ([`prepare_speech_model`]), or the model loads meanwhile (`record-live-ready`
/// once it has).
///
/// With `continue_from`, one of Folio's own recordings, it records on at the
/// end of that one, for the saved transcript `add_to` if given: see [`prepare_to_continue`].
#[tauri::command]
pub async fn start_recording(
    app: AppHandle,
    model: Option<String>,
    continue_from: Option<String>,
    add_to: Option<String>,
) -> Result<StartedRecording, String> {
    let library = crate::library::library_dir(&app)?;
    let outside = app.clone();
    let started = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RecorderState>();
        if state.active.lock().unwrap().is_some() {
            return Err("A recording is already in progress.".to_string());
        }
        let mut cfg = EngineConfig::new("");
        cfg.asr_model = crate::commands::parse_asr_model(model.as_deref());
        cfg.models_dir = resolve_models_dir(&app, cfg.asr_model)?;
        // Only checks the model's files; the decoder loads it.
        let engine = SherpaEngine::new(&cfg).map_err(|e| e.to_string())?;

        let (audio_tx, audio_rx) = mpsc::channel();
        let (control_tx, control_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (capture_app, capture_control) = (app.clone(), control_tx.clone());
        let capture = std::thread::spawn(move || {
            capture_thread(capture_app, audio_tx, capture_control, control_rx, ready_tx)
        });
        let (input, keeps_awake) = ready_rx
            .recv()
            .map_err(|_| "The microphone thread stopped unexpectedly.".to_string())??;
        eprintln!(
            "recording from {:?}; the system default is {:?}",
            input.name,
            crate::microphone::default_microphone()
        );

        let prepared = SherpaEngine::new(&cfg).map_err(|e| e.to_string()).and_then(|engine| {
            let prepared = match &continue_from {
                None => prepare_new(&library),
                Some(path) => prepare_to_continue(&library, Path::new(path), add_to.as_deref()),
            };
            Ok((prepared?, engine))
        });
        let (prepared, decode_engine) = match prepared {
            Ok(v) => v,
            Err(e) => {
                let _ = control_tx.send(Control::Stop);
                let _ = capture.join();
                return Err(e);
            }
        };
        let Prepared { file, path, writer, log, resumed, untranscribed } = prepared;

        let segments = Arc::new(Mutex::new(log.segments));
        let (job_tx, job_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let backlog = Arc::new(AtomicUsize::new(0));
        let record_backlog = Arc::new(AtomicUsize::new(0));
        let unread = Arc::new(AtomicUsize::new(0));
        let in_pieces = cfg.asr_model.decodes_pieces();
        // Last, as nothing can fail from here: the recording holds the model.
        let key = (cfg.asr_model, cfg.models_dir.clone());
        let ready = state.model.take(&key);
        let live_ready = matches!(ready, Taken::Ready(_));
        let decode = {
            let (app, path, segments) = (app.clone(), path.clone(), segments.clone());
            let (backlog, record_backlog) = (backlog.clone(), record_backlog.clone());
            let unread = unread.clone();
            let (cancel, stopping) = (cancel.clone(), stopping.clone());
            std::thread::spawn(move || {
                decode_thread(
                    app, decode_engine, key, ready, path, job_rx, segments, backlog,
                    record_backlog, unread, cancel, stopping, writer,
                )
            })
        };
        let process_app = app.clone();
        let process = std::thread::spawn(move || {
            let result = process_thread(
                process_app.clone(),
                engine,
                file,
                input,
                audio_rx,
                job_tx,
                backlog,
                record_backlog,
                in_pieces,
                untranscribed,
            );
            if let Err(e) = &result {
                // Report at once: capture may still be running, but nothing more is saved.
                let _ = process_app.emit(
                    "record-error",
                    format!(
                        "Recording stopped saving: {e}. What was recorded so far is kept; press Stop to create the transcript."
                    ),
                );
            }
            result
        });

        let resumed_at_sec = resumed.as_ref().map(|r| seconds(r.at));
        *state.active.lock().unwrap() = Some(Active {
            path: path.clone(),
            cfg,
            control: control_tx,
            capture,
            process,
            decode,
            segments,
            unread,
            cancel,
            stopping,
            resumed,
            joins: log.joins,
        });
        Ok(StartedRecording {
            audio_path: path.to_string_lossy().into_owned(),
            keeps_awake,
            resumed_at_sec,
            live_ready,
        })
    })
    .await
    .map_err(|e| format!("recording task failed: {e}"))
    .flatten();
    match &started {
        Ok(recording) => crate::anywhere::recording_started(&outside, &recording.audio_path),
        Err(_) => crate::anywhere::start_failed(&outside),
    }
    started
}

fn send_control(app: &AppHandle, msg: Control) -> Result<(), String> {
    let state = app.state::<RecorderState>();
    let guard = state.active.lock().unwrap();
    let active = guard.as_ref().ok_or_else(|| "No recording is in progress.".to_string())?;
    active.control.send(msg).map_err(|_| "The recording has stopped.".to_string())
}

#[tauri::command]
pub fn pause_recording(app: AppHandle) -> Result<(), String> {
    send_control(&app, Control::Pause)?;
    crate::anywhere::paused(&app);
    Ok(())
}

#[tauri::command]
pub fn resume_recording(app: AppHandle) -> Result<(), String> {
    send_control(&app, Control::Resume)?;
    crate::anywhere::resumed(&app);
    Ok(())
}

struct Finished {
    path: PathBuf,
    /// Threads the recording's engine used; speaker labelling uses as many.
    num_threads: i32,
    segments: Vec<AsrSegment>,
    /// Seconds of the record that couldn't be transcribed.
    unread_s: f64,
    /// Stretches the computer slept through.
    slept: Vec<Slept>,
    /// Why the speech model couldn't be loaded, if it couldn't.
    model_failed: Option<String>,
    resumed: Option<Resumed>,
    joins: Vec<Join>,
    /// Holds the recording for this Folio. `None` if the decoder crashed.
    log: Option<RecordLogWriter>,
}

/// Stop capture and wait for the worker threads. Always returns the recording
/// (the WAV stays readable up to its last header update even if writing
/// failed); a processing failure was already reported to the UI as it
/// happened. `quickly` skips transcription of what is still queued: the
/// recording is being discarded, or Folio is closing (its record log then says
/// how far it got).
fn finish(app: &AppHandle, quickly: bool) -> Result<Finished, String> {
    let state = app.state::<RecorderState>();
    let (active, writing) = {
        let mut active = state.active.lock().unwrap();
        let taken = active.take().ok_or_else(|| "No recording is in progress.".to_string())?;
        // Taken before anyone can find the recording gone: see `finish_on_exit`.
        (taken, state.writing.lock().unwrap_or_else(|e| e.into_inner()))
    };
    if quickly {
        active.cancel.store(true, Ordering::Relaxed);
    } else {
        active.stopping.store(true, Ordering::Relaxed);
    }
    let _ = active.control.send(Control::Stop);
    let slept = active.capture.join().unwrap_or_default();
    if let Ok(Err(e)) | Err(e) = active.process.join().map_err(|_| "panicked".to_string()) {
        eprintln!("recording processing failed: {e}");
    }
    drop(writing);
    let (model_failed, log) = active.decode.join().map_or((None, None), |(e, log)| (e, Some(log)));
    let mut segments = active.segments.lock().unwrap().clone();
    segments.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    let unread_s = seconds(active.unread.load(Ordering::Relaxed));
    Ok(Finished {
        path: active.path,
        num_threads: active.cfg.num_threads,
        segments,
        unread_s,
        slept,
        model_failed,
        resumed: active.resumed,
        joins: active.joins,
        log,
    })
}

/// Says Folio is busy finishing a recording ([`is_recording`]) until dropped.
struct Finishing<'a>(&'a AtomicBool);

impl<'a> Finishing<'a> {
    fn begin(state: &'a RecorderState) -> Self {
        state.finishing.store(true, Ordering::Relaxed);
        Self(&state.finishing)
    }
}

impl Drop for Finishing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Stop recording and build the transcript from the record's pieces, with
/// speaker labels from diarizing the whole recording if `diarize` is set. If labelling
/// fails, the transcript is returned without labels and with a note. The speech
/// model is kept for the next recording, unless speakers are labelled.
///
/// For a recording being added to a saved transcript, it is the added part,
/// and `earlier` is that transcript's speakers, if it has them, so they carry
/// over ([`crate::commands::carry_speakers`]).
#[tauri::command]
pub async fn stop_recording(
    app: AppHandle,
    diarize: Option<bool>,
    num_speakers: Option<u32>,
    earlier: Option<EarlierTranscript>,
) -> Result<RecordedTranscript, String> {
    let outside = app.clone();
    crate::anywhere::finishing(&outside);
    let stopped = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RecorderState>();
        let _finishing = Finishing::begin(&state);
        let done = finish(&app, false)?;
        // Without the model nothing was transcribed. Leave the recording
        // without a transcript, so Folio offers to transcribe it at next launch.
        if let Some(e) = &done.model_failed {
            return Err(format!(
                "No transcript was made because the speech model couldn't be loaded ({e}). The recording is kept, and Folio offers to transcribe it the next time it opens."
            ));
        }
        let mut notes = Vec::new();
        for gap in &done.slept {
            notes.push(format!(
                "Folio wasn't recording from {} to {} while this computer was asleep.",
                gap.from, gap.to
            ));
        }
        if done.unread_s > 0.0 {
            notes.push(format!(
                "About {} s of the recording couldn't be read back, so the transcript is missing that part. The audio file is kept.",
                done.unread_s.ceil() as u64
            ));
        }
        let label = diarize.unwrap_or(false).then_some(|| {
            // Labelling an hour peaked 0.7 GB higher with the speech model
            // still loaded: on an 8 GB laptop that matters more than the next
            // recording's live text, so it isn't kept.
            release_ready_model(&app);
            let (path, threads) = (&done.path, done.num_threads);
            label_recording(&app, path, threads, &done.segments, num_speakers, earlier.as_ref())
        });
        let transcript = finish_transcript(&app, &done.segments, label, notes);
        // The notes file and the record log stay until the app has saved the
        // transcript (`forget_recording_notes`).
        Ok(RecordedTranscript::new(transcript, &done.path, done.joins))
    })
    .await
    .map_err(|e| format!("recording task failed: {e}"))
    .flatten();
    if stopped.is_err() {
        crate::anywhere::finish_failed(&outside);
    }
    stopped
}

/// Diarize the whole recording and attach speakers to the record's pieces.
/// Speakers of the `earlier` part of it keep their labels.
fn label_recording(
    app: &AppHandle,
    recording: &Path,
    num_threads: i32,
    segments: &[AsrSegment],
    num_speakers: Option<u32>,
    earlier: Option<&EarlierTranscript>,
) -> anyhow::Result<engine::Transcript> {
    // Resolved at Stop, so a pack added while recording counts, and before
    // reading the recording, which takes about 230 MB per hour.
    let diarizer = speaker_diarizer(app, num_threads)?;
    if segments.is_empty() {
        return Ok(engine::Transcript { segments: Vec::new() });
    }
    let (samples, sr) = load_wav_16k_mono(recording)?;
    label_speakers(&diarizer, &samples, sr, segments, num_speakers, earlier)
}

/// The transcript of a recording Folio closed during: what its record log
/// holds, and only the audio after that transcribed now, with speakers and
/// `earlier` as [`stop_recording`] has them. For a recording that was being
/// added to a saved transcript, it is the added part.
/// [`recover_recording`] comes first: it repairs the file and returns the notes.
#[tauri::command]
pub async fn open_interrupted_recording(
    app: AppHandle,
    audio_path: String,
    model: Option<String>,
    diarize: Option<bool>,
    num_speakers: Option<u32>,
    earlier: Option<EarlierTranscript>,
) -> Result<RecordedTranscript, String> {
    let library = crate::library::library_dir(&app)?;
    let active = active_path(&app);
    tauri::async_runtime::spawn_blocking(move || {
        let recording = own_recording(&library, Path::new(&audio_path))?;
        not_active(&recording, active.as_deref())?;
        // So another running Folio can't record into it meanwhile.
        let _held = hold(&recording)?;
        let log = read_record_log(&recording)
            .ok_or_else(|| "This recording's transcript wasn't saved while it was made.".to_string())?;
        let joins = log.joins.clone();
        let mut cfg = EngineConfig::new("");
        cfg.asr_model = crate::commands::parse_asr_model(model.as_deref());
        // It loads its own model.
        release_ready_model(&app);
        let segments = record_from_log(&recording, log, |from, samples| {
            cfg.models_dir = resolve_models_dir(&app, cfg.asr_model)?;
            let progress_app = app.clone();
            let progress = move |p: engine::Progress| {
                let _ = progress_app.emit("transcribe-progress", p);
            };
            let rest = SherpaEngine::new(&cfg)
                .and_then(|engine| engine.transcribe(&samples, SAMPLE_RATE, &progress))
                .map_err(|e| e.to_string())?;
            Ok(later(rest, seconds(from)))
        })?;
        let label = diarize.unwrap_or(false).then_some(|| {
            label_recording(
                &app, &recording, cfg.num_threads, &segments, num_speakers, earlier.as_ref(),
            )
        });
        let transcript = finish_transcript(&app, &segments, label, Vec::new());
        Ok(RecordedTranscript::new(transcript, &recording, joins))
    })
    .await
    .map_err(|e| format!("recovery task failed: {e}"))?
}

/// Segments transcribed from part of a recording, moved to where that part
/// starts (in seconds).
fn later(mut segments: Vec<AsrSegment>, by: f64) -> Vec<AsrSegment> {
    for segment in &mut segments {
        segment.start += by;
        segment.end += by;
        for word in &mut segment.words {
            word.start += by;
            word.end += by;
        }
    }
    segments
}

/// Remove a finished recording's notes file and record log once the transcript
/// holding them is saved.
#[tauri::command]
pub async fn forget_recording_notes(app: AppHandle, audio_path: String) -> Result<(), String> {
    let library = crate::library::library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = notes_lock();
        remove_files_beside(&library, &own_recording(&library, Path::new(&audio_path))?)
    })
    .await
    .map_err(|e| format!("recording task failed: {e}"))?
}

/// Save the notes typed during a recording, next to its WAV, until the
/// transcript holding them is saved; so a crash, even while Stop is still
/// finishing, doesn't lose them.
#[tauri::command]
pub async fn save_recording_notes(
    app: AppHandle,
    audio_path: String,
    text: String,
) -> Result<(), String> {
    let library = crate::library::library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        save_recording_notes_in(&library, Path::new(&audio_path), &text)
    })
    .await
    .map_err(|e| format!("recording task failed: {e}"))?
}

/// Stop recording and delete the audio. Nothing is saved. A recording that was
/// picked up again goes back to what it was before.
#[tauri::command]
pub async fn discard_recording(app: AppHandle) -> Result<(), String> {
    let library = crate::library::library_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut done = finish(&app, true)?;
        crate::anywhere::discarded(&app);
        // Closed first: it is cut back or deleted with the rest.
        drop(done.log.take());
        match &done.resumed {
            Some(resumed) => undo_recording_in(&library, &done.path, resumed),
            None => discard_recording_in(&library, &done.path),
        }
    })
    .await
    .map_err(|e| format!("recording task failed: {e}"))?
}

/// The recording in progress, if there is one.
pub(crate) fn active_path(app: &AppHandle) -> Option<PathBuf> {
    app.state::<RecorderState>().active.lock().unwrap().as_ref().map(|a| a.path.clone())
}

/// Recordings Folio closed or crashed during, for the app to offer to open,
/// continue or recover.
#[tauri::command]
pub async fn list_interrupted_recordings(
    app: AppHandle,
) -> Result<Vec<InterruptedRecording>, String> {
    let library = crate::library::library_dir(&app)?;
    let active = active_path(&app);
    tauri::async_runtime::spawn_blocking(move || {
        interrupted_recordings_in(&library, active.as_deref())
    })
    .await
    .map_err(|e| format!("recovery task failed: {e}"))?
}

/// Prepare an interrupted recording for transcription and return its notes.
#[tauri::command]
pub async fn recover_recording(
    app: AppHandle,
    audio_path: String,
) -> Result<RecoveredRecording, String> {
    let library = crate::library::library_dir(&app)?;
    let active = active_path(&app);
    tauri::async_runtime::spawn_blocking(move || {
        recover_recording_in(&library, Path::new(&audio_path), active.as_deref())
    })
    .await
    .map_err(|e| format!("recovery task failed: {e}"))?
}

/// Permanently delete an interrupted recording and its notes.
#[tauri::command]
pub async fn delete_interrupted_recording(app: AppHandle, audio_path: String) -> Result<(), String> {
    let library = crate::library::library_dir(&app)?;
    let active = active_path(&app);
    tauri::async_runtime::spawn_blocking(move || {
        delete_interrupted_recording_in(&library, Path::new(&audio_path), active.as_deref())
    })
    .await
    .map_err(|e| format!("recovery task failed: {e}"))?
}

/// On app exit, finish the WAV so the audio is kept intact, without waiting for
/// what is still to be transcribed. The recording and its record log stay in
/// the recordings folder, and the next launch offers to open the transcript or
/// carry on recording. If Stop is already finishing the recording, this waits
/// until all its audio is in the WAV.
pub(crate) fn finish_on_exit(app: &AppHandle) {
    if finish(app, true).is_err() {
        drop(app.state::<RecorderState>().writing.lock());
    }
}

/// Let the asset protocol serve recordings for playback: Folio's recordings
/// folder, and each recording the person chose in Folio's own file picker
/// (wherever it is: Downloads, the Desktop, OneDrive). Granted at runtime,
/// file by file, so the static config never names app data or user folders.
pub(crate) fn allow_playback(app: &AppHandle) -> Result<(), String> {
    let library = crate::library::library_dir(app)?;
    allow_playback_in(&app.asset_protocol_scope(), &library)
}

pub fn allow_playback_in(scope: &tauri::scope::fs::Scope, library: &Path) -> Result<(), String> {
    let dir = recordings_dir(library);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    scope
        .allow_directory(&dir, false)
        .map_err(|e| format!("cannot allow playback of recordings: {e}"))?;
    for recording in system::approved_recordings_in(library)? {
        // Only the very file chosen, still there: not a symlink put in its
        // place since, whose target the scope would serve.
        if system::canonical_recording(&recording).is_ok_and(|now| now == recording) {
            allow_playback_of(scope, &recording)?;
        }
    }
    Ok(())
}

/// Let the player load one recording the person chose.
pub(crate) fn allow_playback_of(scope: &tauri::scope::fs::Scope, recording: &Path) -> Result<(), String> {
    scope
        .allow_file(recording)
        .map_err(|e| format!("cannot allow playback of {}: {e}", recording.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("folio-rec-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn windows_may_load_audio_from_the_asset_protocol() {
        // On Windows the asset protocol is served from http://asset.localhost
        // (Tauri's convertFileSrc docs), which `asset:` doesn't cover.
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        let media_src = csp
            .split(';')
            .map(str::trim)
            .find(|directive| directive.starts_with("media-src "))
            .unwrap();
        assert!(
            media_src.split_whitespace().any(|source| source == "http://asset.localhost"),
            "{media_src}"
        );
    }

    fn ramp(n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i % 200) as f32 / 100.0) - 1.0).collect()
    }

    /// Set in the child process of the crash test: the library to record into.
    const CRASH_CHILD_LIBRARY: &str = "FOLIO_CRASH_CHILD_LIBRARY";

    /// The child half of the crash test: record as the app does, 100 ms at a
    /// time, reporting progress, until killed.
    fn record_until_killed(library: &Path) {
        let (mut file, path) = RecordingFile::create_in(library, "Recording crash").unwrap();
        println!("\npath {}", path.display());
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut written = 0;
        while Instant::now() < deadline {
            let chunk: Vec<f32> = ramp(written + 1_600)[written..].to_vec();
            file.append(&chunk).unwrap();
            written += chunk.len();
            println!("written {written}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_recording_killed_mid_write_is_recovered_with_all_the_audio_that_reached_the_disk() {
        if let Ok(library) = std::env::var(CRASH_CHILD_LIBRARY) {
            return record_until_killed(Path::new(&library));
        }
        use std::io::BufRead;
        let library = unique_tmp("kill");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "recorder::tests::a_recording_killed_mid_write_is_recovered_with_all_the_audio_that_reached_the_disk",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CRASH_CHILD_LIBRARY, &library)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let (mut path, mut seen) = (None, 0usize);
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if let Some((_, p)) = line.split_once("path ") {
                path = Some(PathBuf::from(p));
            } else if let Some(n) = line.strip_prefix("written ") {
                seen = n.parse().unwrap();
                // Between two header updates (every 5 s).
                if seen >= 7 * 16_000 + 800 {
                    break;
                }
            }
        }
        child.kill().unwrap(); // SIGKILL; TerminateProcess on Windows
        child.wait().unwrap();
        let path = path.expect("the child reported its recording");
        let (before, _) = load_wav_16k_mono(&path).unwrap();

        recover_recording_in(&library, &path, None).unwrap();

        let (after, _) = load_wav_16k_mono(&path).unwrap();
        println!(
            "S6 kill: written >= {seen}, header covered {}, recovered {} samples",
            before.len(),
            after.len()
        );
        // Only the write buffer (8 KiB = 4,096 samples) never reaches the file.
        assert!(after.len() + 4_096 >= seen, "recovered {} of {seen}", after.len());
        let expected = ramp(after.len());
        for (i, (a, b)) in after.iter().zip(&expected).enumerate() {
            assert!((a - b).abs() < 1e-4, "sample {i}: {a} vs {b}");
        }
        let _ = std::fs::remove_dir_all(&library);
    }

    fn unfinished_recording(library: &Path, name: &str) -> PathBuf {
        let (mut file, path) = RecordingFile::create_in(library, name).unwrap();
        file.append(&ramp(3 * 16_000)).unwrap();
        file.flush().unwrap();
        std::mem::forget(file);
        path
    }

    #[test]
    fn only_recordings_without_a_transcript_are_offered_for_recovery() {
        let library = unique_tmp("interrupted");
        let saved = unfinished_recording(&library, "Recording saved");
        let crashed = unfinished_recording(&library, "Recording crashed");
        let active = unfinished_recording(&library, "Recording active");
        save_recording_notes_in(&library, &crashed, "Ask about the lease.").unwrap();
        crate::library::save_session_in(
            &library,
            &serde_json::json!({ "id": "s1", "audioPath": saved.to_string_lossy() }),
        )
        .unwrap();

        let found = interrupted_recordings_in(&library, Some(&active)).unwrap();

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].name, "Recording crashed");
        assert!(found[0].audio_path.ends_with("Recording crashed.wav"));
        assert_eq!(found[0].duration_sec, 3.0);
        assert!(found[0].has_notes);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn a_recording_a_saved_transcript_uses_is_never_deleted_as_interrupted() {
        let library = unique_tmp("delete-used");
        let path = unfinished_recording(&library, "Recording imported");
        // Transcribed (e.g. through Import) after the launch-time list was made.
        crate::library::save_session_in(
            &library,
            &serde_json::json!({ "id": "s1", "audioPath": path.to_string_lossy() }),
        )
        .unwrap();

        assert!(delete_interrupted_recording_in(&library, &path, None).is_err());

        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn notes_cut_off_by_a_crash_are_recovered_as_far_as_they_go() {
        let library = unique_tmp("cut-notes");
        let path = unfinished_recording(&library, "Recording crashed");
        // Only the half-written copy survived, ending inside the two bytes of "é".
        let mut bytes = b"Ask about the lease. Caf".to_vec();
        bytes.push(0xC3);
        std::fs::write(recordings_dir(&library).join("Recording crashed.notes.txt.tmp"), bytes).unwrap();

        let recovered = recover_recording_in(&library, &path, None).unwrap();

        let notes = recovered.notes.unwrap();
        assert!(notes.starts_with("Ask about the lease. Caf"), "{notes:?}");
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn deleting_an_interrupted_recording_leaves_nothing_behind() {
        let library = unique_tmp("delete-interrupted");
        let path = unfinished_recording(&library, "Recording crashed");
        let canonical = path.canonicalize().unwrap();
        save_recording_notes_in(&library, &path, "Ask about the lease.").unwrap();
        std::fs::write(recordings_dir(&library).join("Recording crashed.notes.txt.tmp"), "Ask").unwrap();

        delete_interrupted_recording_in(&library, &path, None).unwrap();

        let left: Vec<_> = std::fs::read_dir(recordings_dir(&library)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(!system::approved_recordings_in(&library).unwrap().contains(&canonical));
        let _ = std::fs::remove_dir_all(&library);
    }

    /// Log pieces of `recording` as the decoder does: each is (start, len, what
    /// was said), in samples.
    fn log_pieces(recording: &Path, pieces: &[(usize, usize, &str)]) {
        let mut log = RecordLogWriter::new(recording);
        for &(start, len, text) in pieces {
            log.piece(start, len, Some(&said(start, len, text)));
        }
    }

    fn said(start: usize, len: usize, text: &str) -> AsrSegment {
        let (start, end) = (start as f64 / 16_000.0, (start + len) as f64 / 16_000.0);
        AsrSegment { start, end, text: text.into(), words: Vec::new() }
    }

    #[test]
    fn an_interrupted_recording_says_how_far_its_transcript_was_saved() {
        let library = unique_tmp("saved-through");
        let with_log = unfinished_recording(&library, "Recording a");
        unfinished_recording(&library, "Recording b");
        log_pieces(
            &with_log,
            &[(0, 22_848_000, "I sent an email."), (22_848_000, 240_000, "That would help.")],
        );

        let found = interrupted_recordings_in(&library, None).unwrap();

        assert_eq!(found[0].name, "Recording a");
        assert_eq!(found[0].saved_through_sec, Some(1443.0));
        assert_eq!(found[1].name, "Recording b");
        assert_eq!(found[1].saved_through_sec, None);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn opening_from_the_log_transcribes_only_the_audio_after_it() {
        let library = unique_tmp("open-log");
        let path = unfinished_recording(&library, "Recording crashed"); // 3 s
        log_pieces(&path, &[(0, 32_000, "Saved before Folio closed.")]);
        let log = read_record_log(&path).unwrap();
        let mut asked = Vec::new();

        let segments = record_from_log(&path, log, |start, samples| {
            asked.push((start, samples.len()));
            Ok(vec![said(32_000, 16_000, "The last second.")])
        })
        .unwrap();

        assert_eq!(asked, vec![(32_000, 16_000)]);
        let texts: Vec<_> = segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Saved before Folio closed.", "The last second."]);
        let _ = std::fs::remove_dir_all(&library);
    }

    /// A finished 2 s recording.
    fn two_seconds(library: &Path) -> PathBuf {
        let (mut file, path) = RecordingFile::create_in(library, "Recording test").unwrap();
        file.append(&tone(32_000)).unwrap();
        file.finish().unwrap();
        path
    }

    #[test]
    fn adding_to_a_recording_puts_the_new_audio_after_what_was_there() {
        let library = unique_tmp("append");
        let path = two_seconds(&library);
        let (before, _) = load_wav_16k_mono(&path).unwrap();

        let (mut file, _) = RecordingFile::append_to(&library, &path).unwrap();
        file.append(&ramp(16_000)).unwrap();
        file.finish().unwrap();

        let (after, sr) = load_wav_16k_mono(&path).unwrap();
        assert_eq!(sr, 16_000);
        assert_eq!(after.len(), 48_000);
        assert_eq!(after[..32_000], before[..]);
        for (a, b) in after[32_000..].iter().zip(&ramp(16_000)) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        }
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn only_folios_own_recordings_can_be_added_to() {
        let library = unique_tmp("append-refused");
        let own = two_seconds(&library);
        let elsewhere = library.join("interview.wav");
        std::fs::copy(&own, &elsewhere).unwrap();

        assert!(RecordingFile::append_to(&library, &elsewhere).is_err());
        #[cfg(unix)]
        {
            let link = recordings_dir(&library).join("Recording link.wav");
            std::os::unix::fs::symlink(&own, &link).unwrap();
            assert!(RecordingFile::append_to(&library, &link).is_err());
        }
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn discarding_while_adding_puts_the_recording_back_as_it_was() {
        let library = unique_tmp("discard-adding");
        let path = two_seconds(&library);
        let (before, _) = load_wav_16k_mono(&path).unwrap();
        save_transcript(&library, "s1", &path, "");
        let mut prepared = prepare_to_continue(&library, &path, Some("s1")).unwrap();
        prepared.file.append(&ramp(16_000)).unwrap();
        prepared.file.finish().unwrap();
        drop(prepared.writer);

        undo_recording_in(&library, &path, &prepared.resumed.unwrap()).unwrap();

        let (after, _) = load_wav_16k_mono(&path).unwrap();
        assert_eq!(after.len(), 32_000);
        assert_eq!(after, before);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn discarding_what_was_recorded_since_folio_closed_puts_its_text_and_notes_back() {
        let library = unique_tmp("discard-continued");
        let path = unfinished_recording(&library, "Recording crashed"); // 3 s
        log_pieces(&path, &[(0, 32_000, "Thank you for coming.")]);
        save_recording_notes_in(&library, &path, "Ask about the lease.").unwrap();
        let mut prepared = prepare_to_continue(&library, &path, None).unwrap();
        prepared.file.append(&ramp(16_000)).unwrap();
        prepared.file.finish().unwrap();
        prepared.writer.piece(32_000, 32_000, Some(&said(32_000, 32_000, "Wrong client.")));
        drop(prepared.writer);
        save_recording_notes_in(&library, &path, "Wrong client.").unwrap();

        undo_recording_in(&library, &path, &prepared.resumed.unwrap()).unwrap();

        let found = interrupted_recordings_in(&library, None).unwrap();
        assert_eq!(found[0].duration_sec, 3.0);
        assert_eq!(found[0].saved_through_sec, Some(2.0));
        let notes = recover_recording_in(&library, &path, None).unwrap().notes;
        assert_eq!(notes.as_deref(), Some("Ask about the lease."));
        let _ = std::fs::remove_dir_all(&library);
    }

    /// Save a transcript of `recording`, holding the addition recorded from `last_addition`.
    fn save_transcript(library: &Path, id: &str, recording: &Path, last_addition: &str) {
        let session = serde_json::json!({
            "id": id, "audioPath": recording.to_string_lossy(), "lastAddition": last_addition,
        });
        crate::library::save_session_in(library, &session).unwrap();
    }

    /// Close Folio one second into adding to `session`. Returns when that began.
    fn close_while_adding(library: &Path, recording: &Path, session: &str) -> String {
        let mut prepared = prepare_to_continue(library, recording, Some(session)).unwrap();
        prepared.file.append(&ramp(16_000)).unwrap();
        prepared.file.finish().unwrap();
        prepared.log.joins[0].resumed_at.clone()
    }

    fn unsaved(library: &Path, session: &str) -> bool {
        crate::library::load_session_in(library, session, &|_| false).unwrap().unsaved_addition
    }

    #[test]
    fn an_addition_already_in_its_transcript_is_not_offered_again() {
        let library = unique_tmp("added-once");
        let path = two_seconds(&library);
        save_transcript(&library, "s1", &path, "");
        let began = close_while_adding(&library, &path, "s1");
        assert!(unsaved(&library, "s1"));
        assert_eq!(interrupted_recordings_in(&library, None).unwrap().len(), 1);

        // Saved, but Folio closed before the record log was deleted.
        save_transcript(&library, "s1", &path, &began);

        assert!(!unsaved(&library, "s1"));
        assert!(interrupted_recordings_in(&library, None).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn an_addition_belongs_to_the_transcript_it_was_recorded_into() {
        let library = unique_tmp("added-to");
        let path = two_seconds(&library);
        // The recording was imported again, so two transcripts use it.
        save_transcript(&library, "recorded", &path, "");
        save_transcript(&library, "reimported", &path, "");

        close_while_adding(&library, &path, "recorded");

        assert!(unsaved(&library, "recorded"));
        assert!(!unsaved(&library, "reimported"));
        let found = interrupted_recordings_in(&library, None).unwrap();
        assert_eq!(found[0].session_id.as_deref(), Some("recorded"));
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn a_recording_another_folio_is_recording_is_left_alone() {
        let library = unique_tmp("two-folios");
        let path = unfinished_recording(&library, "Recording elsewhere");
        log_pieces(&path, &[(0, 32_000, "Thank you for coming.")]);
        // Its log is open in the Folio that records it.
        let elsewhere = RecordLogWriter::resume(&path, read_record_log(&path).unwrap().valid_bytes).unwrap();

        assert!(interrupted_recordings_in(&library, None).unwrap().is_empty());
        assert!(prepare_to_continue(&library, &path, None).is_err());
        assert!(recover_recording_in(&library, &path, None).is_err());
        assert!(delete_interrupted_recording_in(&library, &path, None).is_err());
        assert!(path.exists());

        drop(elsewhere);
        assert_eq!(interrupted_recordings_in(&library, None).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn notes_cleared_while_recording_are_told_apart_from_none_typed() {
        let library = unique_tmp("cleared-notes");
        let path = unfinished_recording(&library, "Recording crashed");
        assert_eq!(recover_recording_in(&library, &path, None).unwrap().notes, None);

        save_recording_notes_in(&library, &path, "Ask about the lease.").unwrap();
        save_recording_notes_in(&library, &path, "").unwrap();

        assert_eq!(recover_recording_in(&library, &path, None).unwrap().notes.as_deref(), Some(""));
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn deleting_an_interrupted_recording_deletes_its_record_log() {
        let library = unique_tmp("delete-log");
        let path = unfinished_recording(&library, "Recording crashed");
        log_pieces(&path, &[(0, 32_000, "Client agreed to mediation.")]);
        assert!(recordings_dir(&library).join("Recording crashed.record.jsonl").exists());

        delete_interrupted_recording_in(&library, &path, None).unwrap();

        let left: Vec<_> = std::fs::read_dir(recordings_dir(&library)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn delete_transcript_and_audio_deletes_a_record_log_left_beside_the_recording() {
        let library = unique_tmp("delete-transcript-log");
        let path = two_seconds(&library);
        log_pieces(&path, &[(0, 32_000, "Client agreed to mediation.")]);
        assert!(recordings_dir(&library).join("Recording test.record.jsonl").exists());
        save_transcript(&library, "s1", &path, "");

        let report = system::delete_transcript_authorized_in(&library, "s1", |_, _| true).unwrap();

        assert!(report.failed.is_empty(), "{:?}", report.failed);
        let left: Vec<_> = std::fs::read_dir(recordings_dir(&library)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn a_recording_abandoned_without_finishing_is_a_readable_wav_with_every_flushed_sample() {
        let library = unique_tmp("crash");
        let (mut file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        file.append(&ramp(3 * 16_000)).unwrap();
        file.flush().unwrap();
        // A crash: the writer is never finished or dropped.
        std::mem::forget(file);

        let (samples, sr) = load_wav_16k_mono(&path).unwrap();
        assert_eq!(sr, 16_000);
        assert_eq!(samples.len(), 48_000);
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn delete_transcript_and_audio_removes_a_recording_and_its_session() {
        let library = unique_tmp("delete");
        let (mut file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        file.append(&ramp(16_000)).unwrap();
        file.finish().unwrap();
        crate::library::save_session_in(
            &library,
            &serde_json::json!({ "id": "s1", "audioPath": path.to_string_lossy() }),
        )
        .unwrap();

        let report = system::delete_transcript_authorized_in(&library, "s1", |_, _| true).unwrap();

        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!path.exists());
        assert!(!library.join("s1.json").exists());
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn discarding_deletes_the_recording_and_its_approval() {
        let library = unique_tmp("discard");
        let (file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        file.finish().unwrap();
        let canonical = path.canonicalize().unwrap();

        discard_recording_in(&library, &path).unwrap();

        assert!(!path.exists());
        assert!(!system::approved_recordings_in(&library).unwrap().contains(&canonical));
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn deleting_a_transcript_of_a_recording_also_deletes_notes_left_by_a_crash() {
        let library = unique_tmp("delete-notes");
        let (file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        file.finish().unwrap();
        save_recording_notes_in(&library, &path, "Client agreed to mediation.").unwrap();
        crate::library::save_session_in(
            &library,
            &serde_json::json!({ "id": "s1", "audioPath": path.to_string_lossy() }),
        )
        .unwrap();

        let report = system::delete_transcript_authorized_in(&library, "s1", |_, _| true).unwrap();

        assert!(report.failed.is_empty(), "{:?}", report.failed);
        let left: Vec<_> = std::fs::read_dir(recordings_dir(&library)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn deleting_a_transcript_retries_notes_that_could_not_be_deleted_the_first_time() {
        let library = unique_tmp("delete-notes-retry");
        let (file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        file.finish().unwrap();
        crate::library::save_session_in(
            &library,
            &serde_json::json!({ "id": "s1", "audioPath": path.to_string_lossy() }),
        )
        .unwrap();
        // Something the delete can't remove where the notes file goes (as a
        // file held open on Windows would be).
        let notes = recordings_dir(&library).join("Recording test.notes.txt");
        std::fs::create_dir(&notes).unwrap();

        let first = system::delete_transcript_authorized_in(&library, "s1", |_, _| true).unwrap();
        assert!(!first.failed.is_empty());
        assert!(library.join("s1.json").exists(), "the transcript must stay so deletion can be retried");

        std::fs::remove_dir(&notes).unwrap();
        std::fs::write(&notes, "Client agreed to mediation.").unwrap();
        let retry = system::delete_transcript_authorized_in(&library, "s1", |_, _| true).unwrap();

        assert!(retry.failed.is_empty(), "{:?}", retry.failed);
        let left: Vec<_> = std::fs::read_dir(recordings_dir(&library)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(!library.join("s1.json").exists());
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn discard_and_delete_remove_a_half_written_notes_file() {
        let library = unique_tmp("notes-tmp");
        let (a, discarded) = RecordingFile::create_in(&library, "Recording a").unwrap();
        a.finish().unwrap();
        let (b, deleted) = RecordingFile::create_in(&library, "Recording b").unwrap();
        b.finish().unwrap();
        // A crash between writing the notes and renaming them into place.
        let dir = recordings_dir(&library);
        std::fs::write(dir.join("Recording a.notes.txt.tmp"), "draft").unwrap();
        std::fs::write(dir.join("Recording b.notes.txt.tmp"), "draft").unwrap();
        crate::library::save_session_in(
            &library,
            &serde_json::json!({ "id": "s1", "audioPath": deleted.to_string_lossy() }),
        )
        .unwrap();

        discard_recording_in(&library, &discarded).unwrap();
        let report = system::delete_transcript_authorized_in(&library, "s1", |_, _| true).unwrap();

        assert!(report.failed.is_empty(), "{:?}", report.failed);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn notes_are_kept_next_to_the_recording_and_discarding_deletes_both() {
        let library = unique_tmp("notes");
        let (file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        file.finish().unwrap();

        save_recording_notes_in(&library, &path, "first draft").unwrap();
        save_recording_notes_in(&library, &path, "Client agreed to mediation.").unwrap();
        let notes = recordings_dir(&library).join("Recording test.notes.txt");
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "Client agreed to mediation.");

        discard_recording_in(&library, &path).unwrap();

        let left: Vec<_> = std::fs::read_dir(recordings_dir(&library)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&library);
    }

    fn tone(n: usize) -> Vec<f32> {
        (0..n).map(|i| (i as f32 * 0.05).sin() * 0.5).collect()
    }

    #[test]
    fn silence_for_a_microphone_gap_keeps_the_recording_aligned_with_the_clock() {
        let library = unique_tmp("gap");
        let (mut file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        let first = tone(16_000);
        file.append(&first).unwrap();
        file.append_silence(2.5).unwrap();
        file.append(&first).unwrap();
        file.finish().unwrap();

        let (samples, _) = load_wav_16k_mono(&path).unwrap();
        assert_eq!(samples.len(), 72_000);
        assert!(samples[16_000..56_000].iter().all(|&s| s == 0.0));
        for (a, b) in samples[56_000..].iter().zip(&first) {
            assert!((a - b).abs() < 1e-4);
        }
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn read_span_returns_the_samples_written_there_from_an_unfinished_recording() {
        let library = unique_tmp("span");
        let (mut file, path) = RecordingFile::create_in(&library, "Recording test").unwrap();
        let written = ramp(3 * 16_000);
        file.append(&written).unwrap();
        file.flush().unwrap();
        std::mem::forget(file);

        let span = read_span(&path, 16_000, 8_000).unwrap();

        assert_eq!(span.len(), 8_000);
        for (a, b) in span.iter().zip(&written[16_000..24_000]) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        }
        let _ = std::fs::remove_dir_all(&library);
    }

    #[test]
    fn digital_silence_warns_once_and_clears_when_sound_returns() {
        let mut watch = SilenceWatch::new(3 * 16_000);
        let zeros = vec![0.0f32; 1_600];
        let changes: Vec<bool> = (0..40).filter_map(|_| watch.feed(&zeros)).collect();
        assert_eq!(changes, vec![true]); // 4 s of zeros: one warning

        assert_eq!(watch.feed(&tone(1_600)), Some(false));
    }

    #[test]
    fn quiet_room_noise_is_not_mistaken_for_a_silent_microphone() {
        let mut watch = SilenceWatch::new(3 * 16_000);
        // About -60 dBFS of noise for 10 s.
        let noise: Vec<f32> = (0..1_600).map(|i| if i % 2 == 0 { 0.001 } else { -0.001 }).collect();
        for _ in 0..100 {
            assert_eq!(watch.feed(&noise), None);
        }
    }

    #[test]
    fn a_reconnection_gap_counts_only_time_spent_recording() {
        let t = Instant::now();
        let at = |secs: u64| t + Duration::from_secs(secs);

        // Lost while recording; paused 2 s later; resumed 10 s after that; back 1 s later.
        let mut clock = OutageClock::start(at(0), false);
        clock.pause(at(2));
        clock.resume(at(12));
        assert_eq!(clock.gap(at(13)), Duration::from_secs(3));

        // Lost while paused; resumed after 5 s; back 1 s later.
        let mut clock = OutageClock::start(at(0), true);
        clock.resume(at(5));
        assert_eq!(clock.gap(at(6)), Duration::from_secs(1));
    }

    #[test]
    fn only_a_long_jump_in_the_clock_counts_as_the_computer_sleeping() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let at = |secs: u64| t + Duration::from_secs(secs);
        let mut watch = SleepWatch::new(at(0));

        // Passes every second, then a 10 s stall (a slow device switch, or a
        // sleep too short to report).
        assert_eq!(watch.pass(at(1)), None);
        assert_eq!(watch.pass(at(2)), None);
        assert_eq!(watch.pass(at(12)), Some(Woke::Briefly));

        // The lid was closed for 15 minutes.
        assert_eq!(watch.pass(at(12 + 15 * 60)), Some(Woke::After(at(12), at(12 + 15 * 60))));
        assert_eq!(watch.pass(at(13 + 15 * 60)), None);
    }
}
