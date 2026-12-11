import { useEffect, useRef, useState } from "react";
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { loadTranscript } from "@core/editor";
import type { EditorState } from "@core/editor";
import { progressView } from "./progress";
import type { Progress, ProgressView } from "./progress";
import {
  initHistory,
  pushHistory,
  undo,
  redo,
  canUndo,
  canRedo,
} from "./history";
import type { History } from "./history";
import { basename, buildSession } from "./session";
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
    title: "Import recording",
    subtitle: "Create a private transcript without uploading the recording.",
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
  error: "Local save failed",
};

function newId(): string {
  return (
    globalThis.crypto?.randomUUID?.() ??
    `s-${Date.now()}-${Math.floor(Math.random() * 1e9)}`
  );
}

// Mirrors the Rust `EncryptionStatus` struct returned by `volume_encryption_status`.
interface EncryptionStatus {
  state: "encrypted" | "unencrypted" | "unknown";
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
  // Picked (backend-approved) recording waiting for "Create transcript".
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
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
  // Length of the chosen recording: undefined while reading it, null when unknown.
  const [selectedDuration, setSelectedDuration] = useState<number | null | undefined>(undefined);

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
    if (!selectedPath) return;
    let cancelled = false;
    setSelectedDuration(undefined);
    invoke<number | null>("recording_duration", { path: selectedPath })
      .then((seconds) => !cancelled && setSelectedDuration(seconds ?? null))
      .catch(() => !cancelled && setSelectedDuration(null));
    return () => {
      cancelled = true;
    };
  }, [selectedPath]);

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
  // the player says so and offers "Find the file…".
  async function openSession(id: string) {
    // Keep the open transcript on screen if its latest edit could not be saved.
    if (!(await flushPendingSave())) {
      setView("transcribe");
      return;
    }
    try {
      const res = await invoke<LoadedSession>("load_session", { id });
      savedStateRef.current = res.session.editorState;
      savedNotesRef.current = res.session.notes ?? "";
      notesRef.current = savedNotesRef.current;
      setNotes(savedNotesRef.current);
      setReviewTab("transcript");
      setTranscriptNote(null);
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
      setStatus(`error opening transcript: ${String(e)}`);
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
        setStatus("error deleting transcript: source audio could not be deleted");
        return;
      }
      setHistory(null);
      setAudioSrc(undefined);
      setCurrentSessionMeta(null);
      setStatus("idle");
      setView("library");
    } catch (e) {
      setStatus(`error deleting transcript: ${String(e)}`);
    }
  }

  // Clear any open transcript and show an empty import card. A running
  // transcription keeps the screen until it finishes, and an edit that cannot be
  // saved keeps its transcript open (the header shows the failure).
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
    setSelectedPath(null);
    setProgress(null);
    setStatus("idle");
    setView("transcribe");
  }

  function navigate(next: View) {
    if (recordingActive && view === "record") {
      if (next !== "record") setLeaveBlocked(true);
      return;
    }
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
    setSelectedPath(null);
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

  async function chooseRecording() {
    if (!asrModel) {
      setStatus("error: install a verified transcription model before choosing a recording");
      return;
    }
    try {
      const path = await invoke<string | null>("pick_recording");
      if (typeof path === "string") setSelectedPath(path);
      setStatus("idle");
    } catch (e) {
      setStatus(`error: ${String(e)}`);
    }
  }

  async function createTranscript() {
    if (!selectedPath || !asrModel) return;
    const path = selectedPath;
    await transcribeAndOpen(path, (r) => openNewTranscript(r, path));
  }

  // Transcribe a recording that has no transcript, with its notes, and open it.
  async function recoverRecording(recording: InterruptedRecording) {
    const path = recording.audioPath;
    if (recoveringRef.current || progress || recordingActive) return;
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
      const done = await transcribeAndOpen(path, (r) =>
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
    open: (result: NewTranscript) => Promise<void>,
  ): Promise<boolean> {
    setHistory(null);
    setCurrentSessionMeta(null);
    const numSpeakers = requestedSpeakers(detectSpeakers, speakerCount);

    // Unlisten in `finally` so the progress listener never leaks.
    let unlisten = () => {};
    const startedAt = Date.now();
    setStatus("transcribing…");
    setProgress({ fraction: 0, label: "Starting…" });
    try {
      unlisten = await listen<Progress>("transcribe-progress", (event) => {
        const elapsedSec = (Date.now() - startedAt) / 1000;
        setProgress(progressView(event.payload, elapsedSec));
      });

      const result = await invoke<NewTranscript>("transcribe", {
        path,
        diarize: detectSpeakers,
        numSpeakers,
        model: asrModel,
      });
      // The backend timed this run; pick up the refined estimate.
      refreshDevice();
      await open(result);
      return true;
    } catch (e) {
      setStatus(`error: ${String(e)}`);
      return false;
    } finally {
      unlisten();
      setProgress(null);
    }
  }

  const showEncryptionWarning =
    encryption && encryption.state !== "encrypted" && !encryptionDismissed;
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
            role="alert"
            data-testid="encryption-warning"
            onDismiss={() => setEncryptionDismissed(true)}
            dismissLabel="dismiss encryption warning"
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
          busy={progress !== null || recordingActive || recovering}
          error={recoveryError}
          onRecover={(r) => void recoverRecording(r)}
          onDelete={(r) => void deleteInterrupted(r)}
        />

        <div className="page-content">
          {view === "transcribe" ? (
            <>
              {!state && !progress && (
                <section className="import-card">
                  <h2>Choose a recording to transcribe</h2>
                  <p
                    style={{
                      color: "var(--slate-500)",
                      margin: "var(--space-2) 0 var(--space-5)",
                      maxWidth: 560,
                    }}
                  >
                    Supported audio and video files are processed entirely on this
                    device and saved to Transcripts automatically.
                  </p>
                  {modelsChecked && !asrModel ? (
                    <Banner
                      variant="warning"
                      role="alert"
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
                      <Button size="sm" onClick={() => void chooseRecording()}>
                        Change
                      </Button>
                    </div>
                  ) : (
                    <Button
                      variant="primary"
                      onClick={() => void chooseRecording()}
                      disabled={!modelsChecked}
                      style={{ marginBottom: "var(--space-4)" }}
                    >
                      {modelsChecked ? "Choose recording" : "Checking transcription model…"}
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
                  {selectedPath && device && selectedDuration !== undefined && (
                    <div style={{ marginTop: "var(--space-5)" }}>
                      <ImportEstimate
                        device={device}
                        durationS={selectedDuration}
                        labelSpeakers={detectSpeakers}
                      />
                    </div>
                  )}
                  {selectedPath && (
                    <Button
                      variant="primary"
                      onClick={() => void createTranscript()}
                      style={{ marginTop: "var(--space-5)", minWidth: 180 }}
                    >
                      Create transcript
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
                    <Banner variant="warning" role="alert" style={{ marginTop: "var(--space-3)" }}>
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
              importRunning={progress !== null}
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
            <Library onOpen={(id) => void openSession(id)} onImport={() => void startImport()} />
          )}
        </div>
      </main>
    </div>
  );
}
