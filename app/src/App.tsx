import { useEffect, useRef, useState } from "react";
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { loadTranscript } from "@core/editor";
import type { EditorState } from "@core/editor";
import type { ProgressView } from "./progress";
import {
  initHistory,
  pushHistory,
  undo,
  redo,
  canUndo,
  canRedo,
} from "./history";
import type { History } from "./history";
import { basename, buildSession, newId } from "./session";
import type { SessionJson } from "./session";
import Editor from "./Editor";
import type { AudioProblem } from "./Editor";
import Models, { selectAsrModel } from "./Models";
import type { PackStatus } from "./Models";
import Library from "./Library";
import Record from "./Record";
import { ImportEstimate, UNCHECKED } from "./Device";
import type { DeviceProfile } from "./Device";
import type { FinishedRecording, NewTranscript } from "./Record";
import SpeakerOptions, { requestedSpeakers } from "./SpeakerOptions";
import Sidebar from "./Sidebar";
import TitleBar from "./TitleBar";
import type { View } from "./Sidebar";
import { Banner, Button } from "./ui";
import InterruptedRecordings, { RECOVERED_NOTE } from "./InterruptedRecordings";
import type { InterruptedRecording, RecoveryError } from "./InterruptedRecordings";
import { ChosenRecordings, ImportQueue, transcribeWithProgress, useImportQueue } from "./ImportQueue";
import type { TranscribeOptions } from "./ImportQueue";

const HEADINGS: Record<View, { title: string; subtitle: string }> = {
  library: {
    title: "Transcripts",
    subtitle: "Draft transcripts generated and stored on this device.",
  },
  record: {
    title: "Record",
    subtitle: "Capture a conversation and transcribe it on this device as it happens.",
  },
  transcribe: {
    title: "Import recordings",
    subtitle: "Audio and video files are transcribed on this computer and saved to Transcripts.",
  },
  models: {
    title: "Models & settings",
    subtitle: "Folio's speech model turns speech into text on this computer.",
  },
};

const MODEL_LABELS: Record<string, string> = {
  parakeet: "Parakeet",
  "small.en": "Whisper small (English)",
  "medium.en": "Whisper medium (English)",
};

type SaveStatus = "saved" | "saving" | "error";

// The key held to choose several files in the picker.
const MULTI_SELECT_KEY =
  typeof navigator !== "undefined" && /Mac/.test(navigator.platform) ? "Command" : "Ctrl";

// Recordings' total length: undefined while any is being read, null when any
// file doesn't say.
function totalLength(lengths: (number | null | undefined)[]): number | null | undefined {
  if (lengths.includes(undefined)) return undefined;
  if (lengths.includes(null)) return null;
  return (lengths as number[]).reduce((sum, s) => sum + s, 0);
}

interface OpenSessionMeta {
  id: string;
  createdAt: string;
  audioPath: string;
  audioFilename: string;
  diarized: boolean;
}

const SAVE_LABELS: Record<SaveStatus, string> = {
  saved: "Saved locally",
  saving: "Saving locally…",
  error:
    "Local save failed. Your edits are still on screen, and Folio tries again after your next edit.",
};

// What screen readers hear about saving: only a failure, and the first save
// that works after one. Routine saves stay quiet. A component of its own, so
// updating the announcement doesn't re-render the whole app and transcript.
function SaveAnnouncer({ status }: { status: SaveStatus }) {
  const [announcement, setAnnouncement] = useState("");
  const failedRef = useRef(false);

  useEffect(() => {
    if (status === "error") {
      failedRef.current = true;
      setAnnouncement(SAVE_LABELS.error);
    } else if (status === "saving" && failedRef.current) {
      // Empty the region while retrying, so a retry that fails too is a fresh
      // change that screen readers announce.
      setAnnouncement("");
    } else if (status === "saved" && failedRef.current) {
      failedRef.current = false;
      setAnnouncement(SAVE_LABELS.saved);
    }
  }, [status]);

  return (
    <p className="sr-only" role="status">
      {announcement}
    </p>
  );
}

// Mirrors the Rust `EncryptionStatus` struct returned by `volume_encryption_status`.
// `unsupported`: the check can't run here (BitLocker is Windows-only).
interface EncryptionStatus {
  state: "encrypted" | "unencrypted" | "unknown" | "unsupported";
  detail: string;
}

// Mirrors the Rust `LoadedSession` struct returned by `load_session`.
interface LoadedSession {
  session: SessionJson;
  audioAvailable: boolean;
  audioExists: boolean;
}

/** Why a loaded transcript's recording can't be played, or null when it can. */
function audioProblemOf(loaded: LoadedSession): AudioProblem | null {
  if (loaded.audioAvailable) return null;
  return { kind: loaded.audioExists ? "notApproved" : "missing", path: loaded.session.audioPath };
}

export default function App() {
  const [view, setView] = useState<View>("library");
  const [status, setStatus] = useState<string>("idle");
  // `state` is the history's present; `setState` pushes a new entry.
  const [history, setHistory] = useState<History<EditorState> | null>(null);
  const state = history?.present ?? null;
  const setState = (next: EditorState) =>
    setHistory((h) => (h ? pushHistory(h, next) : initHistory(next)));
  const onUndo = () => setHistory((h) => (h ? undo(h) : h));
  const onRedo = () => setHistory((h) => (h ? redo(h) : h));
  const [audioSrc, setAudioSrc] = useState<string | undefined>(undefined);
  // Why the open transcript's recording can't be played (moved, or never approved).
  const [audioProblem, setAudioProblem] = useState<AudioProblem | null>(null);
  // Picked (backend-approved) recordings waiting for "Create transcript" (one)
  // or "Transcribe n recordings" (several).
  const [selection, setSelection] = useState<string[]>([]);
  const selectedPath = selection.length === 1 ? selection[0]! : null;
  const [encryption, setEncryption] = useState<EncryptionStatus | null>(null);
  const [encryptionDismissed, setEncryptionDismissed] = useState(false);
  // Speaker detection is OPT-IN (default off): on real audio its quality hurt
  // more than it helped, so the default is plain paragraph QA mode.
  const [detectSpeakers, setDetectSpeakers] = useState(false);
  const [speakerCount, setSpeakerCount] = useState("");
  // Whether the CURRENTLY loaded transcript was diarized (drives the editor view).
  const [diarized, setDiarized] = useState(false);
  const [progress, setProgress] = useState<ProgressView | null>(null);
  // A recording is running (or starting/stopping): the page can't be left.
  const [recordingActive, setRecordingActive] = useState(false);
  const [leaveBlocked, setLeaveBlocked] = useState(false);
  const [installedAsrModel, setInstalledAsrModel] = useState<string | null>(null);
  const [debugAsrModel, setDebugAsrModel] = useState<string | null>(null);
  const [modelsChecked, setModelsChecked] = useState(false);
  const asrModel = debugAsrModel ?? installedAsrModel;
  const [saveStatus, setSaveStatus] = useState<SaveStatus>("saved");
  // Metadata for the currently loaded library session (null = unsaved/none).
  // Drives debounced auto-save and ties a loaded transcript to its saved entry.
  const [currentSessionMeta, setSessionMetaState] = useState<OpenSessionMeta | null>(null);
  // Mirrors currentSessionMeta synchronously, so async saves can tell whether
  // the transcript they started on is still the open one.
  const metaRef = useRef<OpenSessionMeta | null>(null);
  const setCurrentSessionMeta = (meta: OpenSessionMeta | null) => {
    metaRef.current = meta;
    setSessionMetaState(meta);
  };
  // The last snapshot written to disk, and the one on screen now (async saves
  // read it to decide whether they are still the latest).
  const savedStateRef = useRef<EditorState | null>(null);
  // Bumped after each successful write so the autosave effect re-checks the
  // screen against disk (an undo can land while a write is in flight).
  const [saveCount, setSaveCount] = useState(0);
  const stateRef = useRef<EditorState | null>(null);
  stateRef.current = state;
  // The open transcript's private notes, saved alongside it (undo doesn't cover them).
  const [notes, setNotes] = useState("");
  const notesRef = useRef("");
  notesRef.current = notes;
  const savedNotesRef = useRef("");
  // Counts transcripts asked to open, and page changes: a transcript that
  // loads after another was asked for, or after the person moved on, is
  // dropped rather than shown over what they chose since.
  const openingRef = useRef(0);
  const [reviewTab, setReviewTab] = useState<"transcript" | "notes">("transcript");
  // A new recording's notes file, kept for crash safety until the transcript
  // holding its notes has been saved once.
  const notesFileRef = useRef<string | null>(null);
  // Something to know about the transcript just created (e.g. speakers couldn't be labelled).
  const [transcriptNote, setTranscriptNote] = useState<string | null>(null);
  // Recordings left without a transcript (the app closed or crashed while recording).
  const [interrupted, setInterrupted] = useState<InterruptedRecording[]>([]);
  // A recovery is being prepared or transcribed (the ref blocks a second click
  // before the next render).
  const [recovering, setRecovering] = useState(false);
  const recoveringRef = useRef(false);
  const [recoveryError, setRecoveryError] = useState<RecoveryError | null>(null);
  // This computer's tier and speed; null until the first check answers.
  const [device, setDevice] = useState<DeviceProfile | null>(null);
  const [recordHintDismissed, setRecordHintDismissed] = useState(false);
  // Length of each chosen recording: absent while reading it, null when unknown.
  const [durations, setDurations] = useState<Partial<Record<string, number | null>>>({});
  // Bumped when the queue saves a transcript, so an open Transcripts list shows it.
  const [librarySaves, setLibrarySaves] = useState(0);
  const queue = useImportQueue((saved) => {
    // The backend timed this run; pick up the refined estimate.
    refreshDevice();
    if (saved) setLibrarySaves((n) => n + 1);
  });
  // Something is being transcribed: Import and Record wait for it.
  const transcribing = progress !== null || queue.running;

  function updateModelStatus(packs: PackStatus[]) {
    setInstalledAsrModel(selectAsrModel(packs));
    setModelsChecked(true);
  }

  // Soft advisory on mount: the backend checks the drive holding the library;
  // non-Windows builds report `unknown`.
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const result = await invoke<EncryptionStatus>("volume_encryption_status");
        if (!cancelled) setEncryption(result);
      } catch {
        // Never let an advisory check disrupt the app — leave the banner hidden.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  function refreshDevice() {
    invoke<DeviceProfile>("device_profile")
      .then(setDevice)
      // Never let an advisory check disrupt the app: say it wasn't checked.
      .catch(() => setDevice(UNCHECKED));
  }

  useEffect(refreshDevice, []);
  // Read again whenever Models & settings opens: the default microphone can
  // change while Folio runs.
  useEffect(() => {
    if (view === "models") refreshDevice();
  }, [view]);

  useEffect(() => {
    if (selection.length === 0) return;
    let cancelled = false;
    setDurations({});
    for (const path of selection) {
      const found = (seconds: number | null) =>
        !cancelled && setDurations((known) => ({ ...known, [path]: seconds }));
      invoke<number | null>("recording_duration", { path })
        .then((seconds) => found(seconds ?? null))
        .catch(() => found(null));
    }
    return () => {
      cancelled = true;
    };
  }, [selection]);

  // Offer recovery once, at launch: nothing is recording yet.
  useEffect(() => {
    invoke<InterruptedRecording[]>("list_interrupted_recordings")
      .then((found) => setInterrupted(found ?? []))
      .catch(() => {
        // Recovery is an offer; a failed check must not disrupt the app.
      });
  }, []);

  useEffect(() => {
    void Promise.all([
      invoke<PackStatus[]>("list_model_packs"),
      invoke<string | null>("debug_asr_model_override"),
    ])
      .then(([packs, debugModel]) => {
        setInstalledAsrModel(selectAsrModel(packs));
        setDebugAsrModel(debugModel);
        setModelsChecked(true);
      })
      .catch(() => setModelsChecked(true));
  }, []);

  // Library writes run one at a time, in order; this is the tail of that queue.
  const writeQueueRef = useRef<Promise<unknown>>(Promise.resolve());
  const queuedWritesRef = useRef(0);

  // Run `write` after every queued write; later writes wait for it, even if it fails.
  function enqueueWrite<T>(write: () => Promise<T>): Promise<T> {
    const run = writeQueueRef.current.then(write);
    writeQueueRef.current = run.catch(() => {});
    return run;
  }

  // Queue one snapshot for the library. Never rejects; false means the save failed.
  // A write whose transcript was closed or deleted while it waited is dropped.
  function persist(
    meta: OpenSessionMeta,
    snapshot: EditorState,
    notesText: string,
  ): Promise<boolean> {
    queuedWritesRef.current += 1;
    return enqueueWrite(async () => {
      // The open transcript as it is now: "Find the file…" may have moved its
      // recording since this write was queued.
      const live = metaRef.current;
      if (
        !live ||
        live.id !== meta.id ||
        (snapshot === savedStateRef.current && notesText === savedNotesRef.current)
      ) {
        queuedWritesRef.current -= 1;
        return true;
      }
      setSaveStatus("saving");
      try {
        await invoke("save_session", {
          session: buildSession({
            id: live.id,
            createdAt: live.createdAt,
            updatedAt: new Date().toISOString(),
            audioPath: live.audioPath,
            diarized: live.diarized,
            state: snapshot,
            notes: notesText,
          }),
        });
        queuedWritesRef.current -= 1;
        if (metaRef.current?.id === meta.id) {
          savedStateRef.current = snapshot;
          savedNotesRef.current = notesText;
          if (notesFileRef.current === meta.audioPath) {
            notesFileRef.current = null;
            // Best effort: a leftover file is removed with the recording.
            invoke("forget_recording_notes", { audioPath: meta.audioPath }).catch(() => {});
          }
          setSaveCount((n) => n + 1);
        }
        return true;
      } catch {
        queuedWritesRef.current -= 1;
        setSaveStatus("error");
        return false;
      }
    });
  }

  // Before leaving a transcript: wait for every queued write, then save the
  // on-screen text if it still differs from disk (edits and undos can land
  // while a write is running).
  async function flushPendingSave(): Promise<boolean> {
    const meta = metaRef.current;
    if (!meta) return true;
    for (;;) {
      const tail = writeQueueRef.current;
      await tail;
      // More writes were queued while waiting (autosave keeps running): drain them too.
      if (writeQueueRef.current !== tail) continue;
      const latest = stateRef.current;
      const latestNotes = notesRef.current;
      if (
        metaRef.current?.id !== meta.id ||
        !latest ||
        (latest === savedStateRef.current && latestNotes === savedNotesRef.current)
      ) {
        return true;
      }
      if (!(await persist(meta, latest, latestNotes))) return false;
    }
  }

  // Debounced (800ms) auto-save. The header says "Saving" from the moment an
  // edit lands until it is on disk.
  useEffect(() => {
    if (!state || !currentSessionMeta) return;
    if (state === savedStateRef.current && notes === savedNotesRef.current) {
      // A queued write may still overwrite disk with other text; its completion
      // re-runs this check.
      setSaveStatus(queuedWritesRef.current > 0 ? "saving" : "saved");
      return;
    }
    setSaveStatus("saving");
    const meta = currentSessionMeta;
    const timer = setTimeout(() => void persist(meta, state, notes), 800);
    return () => clearTimeout(timer);
  }, [state, notes, currentSessionMeta, saveCount]);

  // Open a saved session from the Library: load its JSON, restore the editor
  // and audio, and switch to the review view. When the recording can't be
  // played (moved or deleted, or saved by an older version without approval),
  // the player says so and offers "Find the file…". `note` is shown above it,
  // as when a transcript has just been created: a queue opens its transcripts
  // with why they have no speakers.
  async function openSession(id: string, note: string | null = null) {
    const opening = ++openingRef.current;
    // Keep the open transcript on screen if its latest edit could not be saved.
    if (!(await flushPendingSave())) {
      setView("transcribe");
      return;
    }
    try {
      const res = await invoke<LoadedSession>("load_session", { id });
      if (openingRef.current !== opening) return;
      savedStateRef.current = res.session.editorState;
      savedNotesRef.current = res.session.notes ?? "";
      notesRef.current = savedNotesRef.current;
      setNotes(savedNotesRef.current);
      setReviewTab("transcript");
      setTranscriptNote(note);
      setHistory(initHistory(res.session.editorState));
      setDiarized(res.session.diarized);
      setCurrentSessionMeta({
        id: res.session.id,
        createdAt: res.session.createdAt,
        audioPath: res.session.audioPath,
        audioFilename: res.session.audioFilename,
        diarized: res.session.diarized,
      });
      setStatus("idle");
      setAudioSrc(res.audioAvailable ? convertFileSrc(res.session.audioPath) : undefined);
      setAudioProblem(audioProblemOf(res));
      setView("transcribe");
    } catch (e) {
      if (openingRef.current !== opening) return;
      setStatus(
        `error: Couldn't open this transcript. Refresh the list in Transcripts, then try again. Details: ${String(e)}`,
      );
    }
  }

  // "Find the file…": the backend asks for the recording in its own dialog,
  // approves it and points the saved transcript at it. The latest correction
  // is saved first, so it isn't left waiting behind an open dialog. The relink
  // joins the write queue, and the open transcript takes the new path before
  // any later write runs, so no save writes the old path back.
  async function findRecording() {
    const id = metaRef.current?.id;
    if (!id) return;
    await flushPendingSave();
    if (metaRef.current?.id !== id) return;
    try {
      await enqueueWrite(async () => {
        const path = await invoke<string | null>("relink_recording", { id });
        const meta = metaRef.current;
        if (!path || meta?.id !== id) return;
        setCurrentSessionMeta({ ...meta, audioPath: path, audioFilename: basename(path) });
        setAudioProblem(null);
        setAudioSrc(convertFileSrc(path));
        setStatus("idle");
      });
    } catch (e) {
      setStatus(`error: ${String(e)}`);
    }
  }

  // The player gave up on the recording. If it has gone since the transcript
  // opened (moved, or its drive unplugged), say so and offer "Find the file…".
  async function recheckRecording() {
    const id = metaRef.current?.id;
    if (!id) return;
    try {
      const problem = audioProblemOf(await invoke<LoadedSession>("load_session", { id }));
      if (problem && metaRef.current?.id === id) setAudioProblem(problem);
    } catch {
      // Not saved yet, or unreadable: the player's own message stands.
    }
  }

  // "Show in folder", for a recording that is there but won't play.
  async function showRecording() {
    const id = metaRef.current?.id;
    if (!id) return;
    try {
      await invoke("show_recording_in_folder", { id });
    } catch (e) {
      setStatus(`error: ${String(e)}`);
    }
  }

  // Ask the backend to confirm and delete both the source recording and saved
  // transcript, then clear the loaded UI only after the backend succeeds.
  async function deleteTranscript() {
    const id = metaRef.current?.id ?? "";
    // Deletion joins the write queue: earlier saves finish first, and closing
    // the session inside the queue drops any save queued after it.
    try {
      const report = await enqueueWrite(async () => {
        const result = await invoke<{ deleted: string[]; failed: unknown[] }>(
          "delete_transcript",
          { id },
        );
        if (result.failed.length === 0) setCurrentSessionMeta(null);
        return result;
      });
      if (report.failed.length > 0) {
        setStatus(
          "error: The source audio could not be deleted, so the transcript was kept. Try again.",
        );
        return;
      }
      setHistory(null);
      setAudioSrc(undefined);
      setCurrentSessionMeta(null);
      setStatus("idle");
      setView("library");
    } catch (e) {
      // Choosing Cancel in the confirmation is not an error.
      if (String(e) === "Deletion was cancelled.") {
        setStatus("idle");
        return;
      }
      setStatus(`error: Couldn't delete this transcript. Try again. Details: ${String(e)}`);
    }
  }

  // Clear any open transcript and show an empty import card. A running
  // transcription keeps the screen until it finishes, and an edit that cannot be
  // saved keeps its transcript open (the header shows the failure). A queue of
  // several recordings shows instead while it runs, or while some of it
  // wasn't saved.
  async function startImport() {
    const leaving = metaRef.current?.id;
    if (progress || !(await flushPendingSave())) {
      setView("transcribe");
      return;
    }
    // Another transcript was opened while the save ran; leave it alone.
    if (metaRef.current?.id !== leaving) return;
    setHistory(null);
    setAudioSrc(undefined);
    setCurrentSessionMeta(null);
    setSelection([]);
    setProgress(null);
    setStatus("idle");
    queue.clearIfAllSaved();
    setView("transcribe");
  }

  function navigate(next: View) {
    if (recordingActive && view === "record") {
      if (next !== "record") setLeaveBlocked(true);
      return;
    }
    openingRef.current += 1;
    if (next === "transcribe") void startImport();
    else if (next === "record") void startRecordView();
    else setView(next);
  }

  // Show the Record page. An open transcript is saved first; if its latest edit
  // can't be saved it stays open (the header shows the failure), because the
  // recording will replace it when it stops.
  async function startRecordView() {
    if (!(await flushPendingSave())) {
      setView("transcribe");
      return;
    }
    setView("record");
  }

  // Open a just-created transcript in the editor and save it at once.
  async function openNewTranscript(
    { transcript, speakersLabelled, note }: NewTranscript,
    path: string,
    newNotes = "",
    fromRecording = false,
  ) {
    // Build the editor state once and reuse it for both the live history and
    // the saved copy, so the persisted session matches what is on screen.
    const editorState = loadTranscript(transcript);
    setHistory(initHistory(editorState));
    setDiarized(speakersLabelled);
    notesRef.current = newNotes;
    setNotes(newNotes);
    setReviewTab(newNotes ? "notes" : "transcript");
    setTranscriptNote(note);
    notesFileRef.current = fromRecording ? path : null;
    setAudioSrc(convertFileSrc(path));
    setAudioProblem(null);
    setSelection([]);
    const meta = {
      id: newId(),
      createdAt: new Date().toISOString(),
      audioPath: path,
      audioFilename: basename(path),
      diarized: speakersLabelled,
    };
    setCurrentSessionMeta(meta);
    setStatus("idle");
    setView("transcribe");
    await persist(meta, editorState, newNotes);
  }

  async function chooseRecordings() {
    if (!asrModel) {
      setStatus("error: install a verified transcription model before choosing a recording");
      return;
    }
    try {
      const paths = await invoke<string[]>("pick_recordings");
      if (paths.length > 0) setSelection(paths);
      setStatus("idle");
    } catch (e) {
      setStatus(
        `error: Couldn't use that recording. Choose it again, or choose a different file. Details: ${String(e)}`,
      );
    }
  }

  async function createTranscript() {
    if (!selectedPath || !asrModel) return;
    const path = selectedPath;
    await transcribeAndOpen(path, transcribeOptions(asrModel), (r) => openNewTranscript(r, path));
  }

  // Several recordings: transcribe them one at a time into Transcripts.
  function transcribeChosen() {
    if (selection.length < 2 || !asrModel || transcribing || recoveringRef.current) return;
    queue.start(chosen, transcribeOptions(asrModel));
    setSelection([]);
    setStatus("idle");
  }

  // What a transcription is asked for: the speaker options chosen on screen.
  function transcribeOptions(model: string): TranscribeOptions {
    return {
      diarize: detectSpeakers,
      numSpeakers: requestedSpeakers(detectSpeakers, speakerCount),
      model,
    };
  }

  // Transcribe a recording that has no transcript, with its notes, and open it.
  async function recoverRecording(recording: InterruptedRecording) {
    const path = recording.audioPath;
    if (recoveringRef.current || transcribing || recordingActive) return;
    if (!asrModel) {
      setRecoveryError({
        audioPath: path,
        message: "Couldn't recover it: install a verified transcription model first, on the Models page.",
      });
      return;
    }
    recoveringRef.current = true;
    setRecovering(true);
    setRecoveryError(null);
    try {
      if (!(await flushPendingSave())) {
        setView("transcribe");
        return;
      }
      // Close the open transcript (now saved) so nothing is edited meanwhile.
      setHistory(null);
      setAudioSrc(undefined);
      setCurrentSessionMeta(null);
      setView("transcribe");
      // Shown as progress, so Import and Record wait for this recovery too.
      setProgress({ fraction: 0, label: "Preparing the recording…" });
      let notes = "";
      try {
        notes = (await invoke<{ notes: string }>("recover_recording", { audioPath: path })).notes;
      } catch (e) {
        setProgress(null);
        setRecoveryError({ audioPath: path, message: `Couldn't recover it: ${String(e)}` });
        return;
      }
      const done = await transcribeAndOpen(path, transcribeOptions(asrModel), (r) =>
        openNewTranscript(
          { ...r, note: r.note ? `${RECOVERED_NOTE} ${r.note}` : RECOVERED_NOTE },
          path,
          notes,
          true,
        ),
      );
      if (done) setInterrupted((list) => list.filter((r) => r.audioPath !== path));
    } finally {
      recoveringRef.current = false;
      setRecovering(false);
    }
  }

  async function deleteInterrupted(recording: InterruptedRecording) {
    if (recoveringRef.current) return;
    recoveringRef.current = true;
    setRecovering(true);
    setRecoveryError(null);
    try {
      await invoke("delete_interrupted_recording", { audioPath: recording.audioPath });
      setInterrupted((list) => list.filter((r) => r.audioPath !== recording.audioPath));
    } catch (e) {
      setRecoveryError({
        audioPath: recording.audioPath,
        message: `Couldn't delete it: ${String(e)}`,
      });
    } finally {
      recoveringRef.current = false;
      setRecovering(false);
    }
  }

  // Transcribe `path` with progress shown, then hand the result to `open`.
  // Returns whether it got that far; errors go to the status line.
  async function transcribeAndOpen(
    path: string,
    options: TranscribeOptions,
    open: (result: NewTranscript) => Promise<void>,
  ): Promise<boolean> {
    setHistory(null);
    setCurrentSessionMeta(null);
    setStatus("transcribing…");
    setProgress({ fraction: 0, label: "Starting…" });
    try {
      const result = await transcribeWithProgress(path, options, setProgress);
      // The backend timed this run; pick up the refined estimate.
      refreshDevice();
      await open(result);
      return true;
    } catch (e) {
      setStatus(`error: Couldn't transcribe this recording. Try again. Details: ${String(e)}`);
      return false;
    } finally {
      setProgress(null);
    }
  }

  const chosen = selection.map((path) => ({ path, durationS: durations[path] }));
  const chosenTotal = totalLength(chosen.map((c) => c.durationS));
  const showEncryptionWarning =
    encryption &&
    encryption.state !== "encrypted" &&
    encryption.state !== "unsupported" &&
    !encryptionDismissed;
  const reviewing = view === "transcribe" && state !== null;
  const heading = HEADINGS[view];
  const transcriptTitle =
    currentSessionMeta?.audioFilename.replace(/\.[^.]+$/, "") || "Draft transcript";
  const errorMessage = status.startsWith("error")
    ? status.replace(/^error[^:]*:\s*/, "")
    : null;

  return (
    <div className="app-shell">
      {/* An open transcript belongs to Transcripts, not to Import recording. */}
      <Sidebar view={reviewing ? "library" : view} onNavigate={navigate} />
      <TitleBar />

      <main className={reviewing ? "app-main transcript-workspace" : "app-main"}>
        <SaveAnnouncer status={saveStatus} />
        {reviewing ? (
          <header className="draft-header">
            <div style={{ minWidth: 0 }}>
              <h1 title={transcriptTitle}>{transcriptTitle}</h1>
              <div className="draft-meta">
                <span>Draft transcript</span>
                <span aria-hidden="true">·</span>
                <span
                  data-testid="save-status"
                  className={saveStatus === "error" ? "save-error" : undefined}
                >
                  {SAVE_LABELS[saveStatus]}
                </span>
              </div>
            </div>
            <div className="draft-header-actions">
              <Button onClick={() => void startImport()}>Import another</Button>
              <Button
                variant="danger"
                data-testid="delete-transcript"
                onClick={() => void deleteTranscript()}
              >
                Delete transcript and audio
              </Button>
            </div>
          </header>
        ) : (
          <header className="page-header">
            <h1>{heading.title}</h1>
            <p>{heading.subtitle}</p>
          </header>
        )}

        {showEncryptionWarning && (
          <Banner
            variant="warning"
            role="status"
            data-testid="encryption-warning"
            onDismiss={() => setEncryptionDismissed(true)}
            dismissLabel="Dismiss encryption warning"
            dismissTestid="dismiss-encryption-warning"
            style={{ marginBottom: "var(--space-4)" }}
          >
            This volume is not confirmed BitLocker-encrypted. For
            client-confidential recordings, store and run on an encrypted volume.{" "}
            <span style={{ opacity: 0.8 }}>({encryption.detail})</span>
          </Banner>
        )}

        <InterruptedRecordings
          recordings={interrupted}
          busy={transcribing || recordingActive || recovering}
          error={recoveryError}
          onRecover={(r) => void recoverRecording(r)}
          onDelete={(r) => void deleteInterrupted(r)}
        />

        <div className="page-content">
          {view === "transcribe" ? (
            <>
              {!state && !progress && queue.items.length > 0 && (
                <ImportQueue
                  items={queue.items}
                  stopping={queue.stopping}
                  onOpen={(id, note) => void openSession(id, note)}
                  onRetry={queue.retry}
                  onStop={queue.stopAfterCurrent}
                  onResume={queue.resume}
                  onChooseOthers={queue.clear}
                  onGoToTranscripts={() => navigate("library")}
                />
              )}

              {!state && !progress && queue.items.length === 0 && (
                <section className="import-card">
                  <h2>Choose recordings to transcribe</h2>
                  <p
                    style={{
                      color: "var(--slate-500)",
                      margin: "var(--space-2) 0 var(--space-5)",
                      maxWidth: 600,
                    }}
                  >
                    Choose one or several. To choose more than one, hold {MULTI_SELECT_KEY} and
                    click each file. MP3, M4A, WAV and Teams or Zoom MP4 videos all work.
                  </p>
                  {modelsChecked && !asrModel ? (
                    <Banner
                      variant="warning"
                      role="status"
                      style={{ marginBottom: "var(--space-4)" }}
                    >
                      A verified transcription model must be installed before
                      importing a recording.{" "}
                      <Button
                        size="sm"
                        onClick={() => setView("models")}
                        style={{ marginLeft: "var(--space-2)" }}
                      >
                        Open Models &amp; settings
                      </Button>
                    </Banner>
                  ) : selectedPath ? (
                    <div className="selected-recording">
                      <div style={{ minWidth: 0 }}>
                        <div className="field-label">Selected recording</div>
                        <strong title={selectedPath}>{basename(selectedPath)}</strong>
                      </div>
                      <Button size="sm" onClick={() => void chooseRecordings()}>
                        Change
                      </Button>
                    </div>
                  ) : selection.length > 1 ? (
                    <div className="selected-recordings">
                      <div className="selected-recordings-head">
                        <div className="field-label">{selection.length} recordings selected</div>
                        <Button size="sm" onClick={() => void chooseRecordings()}>
                          Change
                        </Button>
                      </div>
                      <ChosenRecordings recordings={chosen} />
                    </div>
                  ) : (
                    <Button
                      variant="primary"
                      onClick={() => void chooseRecordings()}
                      disabled={!modelsChecked}
                      style={{ marginBottom: "var(--space-4)" }}
                    >
                      {modelsChecked ? "Choose recordings…" : "Checking transcription model…"}
                    </Button>
                  )}
                  {errorMessage && asrModel && (
                    <Banner
                      variant="warning"
                      role="alert"
                      style={{ marginBottom: "var(--space-4)" }}
                    >
                      {errorMessage}
                    </Banner>
                  )}

                  {asrModel && (
                    <div className="model-ready">
                      <div>
                        <div className="field-label">Transcription model</div>
                        <strong>{MODEL_LABELS[asrModel] ?? asrModel}</strong>
                        <span> · Ready on this device</span>
                      </div>
                    </div>
                  )}

                  <SpeakerOptions
                    detectSpeakers={detectSpeakers}
                    onDetectSpeakers={setDetectSpeakers}
                    speakerCount={speakerCount}
                    onSpeakerCount={setSpeakerCount}
                  />
                  {selection.length > 0 && device && chosenTotal !== undefined && (
                    <div style={{ marginTop: "var(--space-5)" }}>
                      <ImportEstimate
                        device={device}
                        durationS={chosenTotal}
                        labelSpeakers={detectSpeakers}
                      />
                    </div>
                  )}
                  {selection.length > 0 && (
                    <Button
                      variant="primary"
                      onClick={selectedPath ? () => void createTranscript() : transcribeChosen}
                      style={{ marginTop: "var(--space-5)", minWidth: 180 }}
                    >
                      {selectedPath
                        ? "Create transcript"
                        : `Transcribe ${selection.length} recordings`}
                    </Button>
                  )}
                </section>
              )}

              {progress && (
                <section
                  className="progress-card"
                  data-testid="transcribe-progress"
                  aria-live="polite"
                >
                  <h2>Creating local transcript</h2>
                  <p style={{ margin: "var(--space-2) 0 var(--space-4)", color: "var(--slate-500)" }}>
                    Keep Folio open while this recording is processed on your device.
                  </p>
                  <div
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      fontSize: "var(--text-sm)",
                      color: "var(--slate-600)",
                    }}
                  >
                    <span>{progress.label}</span>
                    <span className="tabular">
                      {Math.round(progress.fraction * 100)}%
                      {progress.etaSeconds !== undefined &&
                        ` · about ${Math.ceil(progress.etaSeconds)}s left`}
                    </span>
                  </div>
                  <progress
                    value={progress.fraction}
                    max={1}
                    aria-label="Transcription progress"
                    style={{ width: "100%", height: 12, marginTop: "var(--space-2)" }}
                  />
                </section>
              )}

              {state && (
                <>
                  {errorMessage && (
                    <Banner variant="warning" role="alert" style={{ marginTop: "var(--space-3)" }}>
                      {errorMessage}
                    </Banner>
                  )}
                  {transcriptNote && (
                    <Banner variant="warning" role="status" style={{ marginTop: "var(--space-3)" }}>
                      {transcriptNote}
                    </Banner>
                  )}
                  <div
                    className="recording-tabs"
                    role="tablist"
                    aria-label="Transcript view"
                    style={{ marginTop: "var(--space-3)" }}
                  >
                    <button
                      type="button"
                      role="tab"
                      id="review-tab-transcript"
                      aria-selected={reviewTab === "transcript"}
                      aria-controls="review-panel-transcript"
                      onClick={() => setReviewTab("transcript")}
                    >
                      Transcript
                    </button>
                    <button
                      type="button"
                      role="tab"
                      id="review-tab-notes"
                      aria-selected={reviewTab === "notes"}
                      aria-controls="review-panel-notes"
                      onClick={() => setReviewTab("notes")}
                    >
                      Your notes
                    </button>
                  </div>
                  <div
                    className="notes-panel review-notes"
                    role="tabpanel"
                    id="review-panel-notes"
                    aria-labelledby="review-tab-notes"
                    hidden={reviewTab !== "notes"}
                  >
                    <textarea
                      className="notes-input"
                      aria-label="Your notes"
                      placeholder="Write anything you want to remember about this conversation. Only you see these notes."
                      value={notes}
                      onChange={(e) => setNotes(e.target.value)}
                    />
                    <p className="notes-privacy">
                      Private to you. Saved on this device with the transcript.
                    </p>
                  </div>
                  {/* Kept mounted while hidden, so playback carries on. */}
                  <div
                    role="tabpanel"
                    id="review-panel-transcript"
                    aria-labelledby="review-tab-transcript"
                    hidden={reviewTab !== "transcript"}
                  >
                    <Editor
                      state={state}
                      setState={setState}
                      audioSrc={audioSrc}
                      audioProblem={audioProblem}
                      onFindRecording={() => void findRecording()}
                      onShowRecording={() => void showRecording()}
                      onPlaybackFailed={() => void recheckRecording()}
                      diarized={diarized}
                      onUndo={onUndo}
                      onRedo={onRedo}
                      canUndo={history ? canUndo(history) : false}
                      canRedo={history ? canRedo(history) : false}
                    />
                  </div>
                </>
              )}
            </>
          ) : view === "record" ? (
            <Record
              asrModel={asrModel}
              modelsChecked={modelsChecked}
              modelLabel={asrModel ? (MODEL_LABELS[asrModel] ?? asrModel) : ""}
              onOpenModels={() => setView("models")}
              detectSpeakers={detectSpeakers}
              onDetectSpeakers={setDetectSpeakers}
              speakerCount={speakerCount}
              onSpeakerCount={setSpeakerCount}
              leaveBlocked={leaveBlocked}
              importRunning={transcribing}
              onActiveChange={(active) => {
                setRecordingActive(active);
                if (!active) setLeaveBlocked(false);
              }}
              device={device}
              hintDismissed={recordHintDismissed}
              onDismissHint={() => setRecordHintDismissed(true)}
              onFinished={(r: FinishedRecording) =>
                void openNewTranscript(r, r.audioPath, r.notes, true)
              }
            />
          ) : view === "models" ? (
            <Models onPacksChanged={updateModelStatus} device={device} onRecord={() => navigate("record")} />
          ) : (
            <Library
              onOpen={(id) => void openSession(id)}
              onImport={() => void startImport()}
              changes={librarySaves}
            />
          )}
        </div>
      </main>
    </div>
  );
}
