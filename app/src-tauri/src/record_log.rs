//! The record log: a recording's transcript, saved as it is made.
//!
//! `<recording>.record.jsonl`, next to the WAV. Each piece of the record is
//! appended as it is decoded, one JSON line per piece, so quitting or a crash
//! keeps the transcript up to the last piece, and opening the recording later
//! only has to transcribe the audio after it. A line is either:
//!
//! - a piece, `{"start":…,"len":…,"segment":…}`, in samples of the WAV. A piece
//!   with no speech has a `null` segment, so the log says how far decoding got.
//! - a join, `{"joinedAt":…,"resumedAt":…}`: from that sample on, the recording
//!   was picked up again at that time. A log that starts with a join holds what
//!   was being added to a saved transcript, whose id is the join's `addingTo`.
//!
//! The log is also how running Folios stay off each other's recordings: the one
//! recording holds a lock on it ([`hold`]).
//!
//! The log is transcript text at rest. It is deleted with the recording, and
//! once the transcript holding it is saved (docs/assurance/data-at-rest.md).

use std::fs::{File, TryLockError};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use engine::AsrSegment;
use serde::{Deserialize, Serialize};

/// Force the log to disk once this much audio (in samples) has been added to
/// it, the rhythm of the WAV's own header.
const SYNC_EVERY: usize = crate::recorder::FLUSH_EVERY;

/// Where a recording's record log is kept.
pub(crate) fn record_log_path(recording: &Path) -> PathBuf {
    recording.with_extension("record.jsonl")
}

/// A point where the recording was picked up again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Join {
    /// The first sample recorded after it.
    pub(crate) joined_at: usize,
    /// When, in ISO-8601 (UTC).
    pub(crate) resumed_at: String,
    /// The saved transcript being added to, if that is why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) adding_to: Option<String>,
}

/// One line of the log.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Line {
    Piece { start: usize, len: usize, segment: Option<AsrSegment> },
    Join(Join),
}

/// What a record log holds.
#[derive(Debug, Default)]
pub(crate) struct RecordLog {
    pub(crate) segments: Vec<AsrSegment>,
    /// The sample the record is complete up to: the end of the last piece.
    pub(crate) decoded_through: usize,
    pub(crate) joins: Vec<Join>,
    /// Where the part that was being added to a saved transcript starts, if that
    /// is what this log holds.
    pub(crate) added: Option<Join>,
    /// Bytes of the file that are whole lines (for [`cut_back`]).
    pub(crate) valid_bytes: u64,
}

/// Read a recording's log. `None` when it has none, or none of it is readable:
/// the recording then has to be transcribed from its audio. Reading stops at
/// the first broken line (a crash cuts off the last one), so everything up to
/// `decoded_through` is accounted for.
pub(crate) fn read_record_log(recording: &Path) -> Option<RecordLog> {
    let bytes = match std::fs::read(record_log_path(recording)) {
        Ok(bytes) => bytes,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("cannot read the record log of {}: {e}", recording.display());
            }
            return None;
        }
    };
    let mut log = RecordLog::default();
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        match serde_json::from_slice(line) {
            Ok(Line::Piece { start, len, segment }) => {
                log.decoded_through = log.decoded_through.max(start + len);
                log.segments.extend(segment);
            }
            Ok(Line::Join(join)) => {
                if log.valid_bytes == 0 {
                    log.added = Some(join.clone());
                    log.decoded_through = join.joined_at;
                }
                log.joins.push(join);
            }
            Err(_) => break,
        }
        log.valid_bytes += line.len() as u64;
    }
    (log.valid_bytes > 0).then_some(log)
}

/// What to say about a recording another running Folio is recording into.
const IN_USE: &str =
    "Folio is open more than once, and the other one is using this recording. Finish there first, then try again.";

/// Whether a lock was refused because another Folio has it. A file that can't
/// be locked at all (some network drives) counts as free.
fn taken(locked: Result<(), TryLockError>) -> bool {
    matches!(locked, Err(TryLockError::WouldBlock))
}

/// Keep other running Folios from recording into `recording` until the result
/// is dropped. `Err` if one is recording into it now.
pub(crate) fn hold(recording: &Path) -> Result<Option<File>, String> {
    let Ok(file) = File::open(record_log_path(recording)) else { return Ok(None) };
    if taken(file.try_lock_shared()) {
        return Err(IN_USE.into());
    }
    Ok(Some(file))
}

/// Writes a recording's log while it is recorded, and holds the recording for
/// this Folio until dropped. Anything that can't be written ends the log there
/// rather than leaving a hole: what follows is transcribed from the audio instead.
pub(crate) struct RecordLogWriter {
    path: PathBuf,
    file: Option<File>,
    ended: bool,
    since_sync: usize,
}

impl RecordLogWriter {
    /// The log of a new `recording`. Recording goes on without one if it can't
    /// be opened.
    pub(crate) fn new(recording: &Path) -> Self {
        Self::resume(recording, 0).unwrap_or_else(|e| {
            eprintln!("{e}");
            Self { path: record_log_path(recording), file: None, ended: true, since_sync: 0 }
        })
    }

    /// Carry on `recording`'s log after its first `keep` bytes
    /// ([`RecordLog::valid_bytes`]), so a line a crash cut off is replaced.
    /// Refuses a recording another running Folio is using.
    pub(crate) fn resume(recording: &Path, keep: u64) -> Result<Self, String> {
        let path = record_log_path(recording);
        let fail = |e: std::io::Error| format!("cannot open {}: {e}", path.display());
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(fail)?;
        if taken(file.try_lock()) {
            return Err(IN_USE.into());
        }
        file.set_len(keep).map_err(fail)?;
        file.seek(SeekFrom::End(0)).map_err(fail)?;
        Ok(Self { path, file: Some(file), ended: false, since_sync: 0 })
    }

    fn write(&mut self, line: &Line) -> Result<(), String> {
        let Some(file) = &mut self.file else { return Ok(()) };
        let mut bytes = serde_json::to_vec(line).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        file.write_all(&bytes)
            .map_err(|e| format!("cannot write {}: {e}", self.path.display()))
    }

    /// Note that recording was picked up again at `join`, and force the log to
    /// disk.
    pub(crate) fn join(&mut self, join: Join) -> Result<(), String> {
        self.write(&Line::Join(join))?;
        self.sync()
    }

    /// Append one decoded piece: `len` samples from `start`, and what was said
    /// in it, if anything.
    pub(crate) fn piece(&mut self, start: usize, len: usize, segment: Option<&AsrSegment>) {
        if self.ended {
            return;
        }
        let written = self.write(&Line::Piece { start, len, segment: segment.cloned() });
        self.since_sync += len;
        let synced = match written {
            Ok(()) if self.since_sync >= SYNC_EVERY => self.sync(),
            other => other,
        };
        if let Err(e) = synced {
            eprintln!("{e}");
            self.end();
        }
    }

    fn sync(&mut self) -> Result<(), String> {
        self.since_sync = 0;
        match &self.file {
            Some(file) => file
                .sync_data()
                .map_err(|e| format!("cannot write {}: {e}", self.path.display())),
            None => Ok(()),
        }
    }

    /// Write no more pieces: one is missing, and the log must not skip it.
    pub(crate) fn end(&mut self) {
        self.ended = true;
    }
}

/// Put a recording's log back to the first `bytes` of it, as it was before
/// recording was picked up again; none at all if it had none.
pub(crate) fn cut_back(recording: &Path, bytes: u64) -> Result<(), String> {
    let path = record_log_path(recording);
    let cut = if bytes == 0 {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_len(bytes).and_then(|()| file.sync_all()))
    };
    cut.map_err(|e| format!("cannot undo {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::Word;

    fn unique_tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("folio-log-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn word(word: &str, start: f64, end: f64) -> Word {
        Word { word: word.into(), start, end, speaker: None, original: None }
    }

    #[test]
    fn pieces_written_while_recording_read_back_with_their_words() {
        let dir = unique_tmp("round-trip");
        let recording = dir.join("Recording test.wav");
        let mut log = RecordLogWriter::new(&recording);
        log.piece(
            0,
            240_000,
            Some(&AsrSegment {
                start: 0.0,
                end: 15.0,
                text: "I sent an email.".into(),
                words: vec![
                    word("I", 0.4, 0.5),
                    word("sent", 0.5, 0.8),
                    word("an", 0.8, 0.9),
                    word("email.", 0.9, 1.4),
                ],
            }),
        );
        // Nothing was said in the second piece.
        log.piece(240_000, 80_000, None);
        drop(log);

        let read = read_record_log(&recording).unwrap();

        assert_eq!(read.segments.len(), 1);
        assert_eq!(read.segments[0].text, "I sent an email.");
        assert_eq!(read.segments[0].words[1], word("sent", 0.5, 0.8));
        assert_eq!(read.segments[0].words[3], word("email.", 0.9, 1.4));
        assert_eq!(read.decoded_through, 320_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_last_line_cut_off_by_a_crash_is_ignored() {
        let dir = unique_tmp("cut-off");
        let recording = dir.join("Recording test.wav");
        std::fs::write(
            dir.join("Recording test.record.jsonl"),
            concat!(
                r#"{"start":0,"len":240000,"segment":{"start":0.0,"end":15.0,"text":"Yes.","words":[{"word":"Yes.","start":1.0,"end":1.5}]}}"#,
                "\n",
                r#"{"start":240000,"len":240000,"segment":{"start":15.0,"end":30.0,"te"#,
            ),
        )
        .unwrap();

        let read = read_record_log(&recording).unwrap();

        assert_eq!(read.segments.len(), 1);
        assert_eq!(read.segments[0].text, "Yes.");
        assert_eq!(read.decoded_through, 240_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
