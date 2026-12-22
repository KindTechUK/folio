import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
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
import type { FoundIn, SessionJson } from "./session";
import Editor from "./Editor";
import type { AudioProblem } from "./Editor";
import Models, { selectAsrModel } from "./Models";
import type { PackStatus } from "./Models";
import Library from "./Library";
import Vocabulary from "./Vocabulary";
import Record from "./Record";
import { ImportEstimate, UNCHECKED } from "./Device";
import type { DeviceProfile } from "./Device";
import type { FinishedRecording, NewTranscript, RecordRequest } from "./Record";
import {
  continuedState,
  earlierTranscript,
  lastLines,
  openInterrupted,
  recoverNotes,
} from "./continued";
import type { Continuing, RecordedTranscript } from "./continued";
import { clockTime, mmss, recordingLabel } from "./format";
import QuitDialog from "./QuitDialog";
import SpeakerBar, { requestedSpeakers } from "./SpeakerBar";
import Sidebar from "./Sidebar";
import Tabs, { VIEW_TABS } from "./Tabs";
import TitleBar from "./TitleBar";
import type { View } from "./Sidebar";
import { Banner, Button } from "./ui";
import InterruptedRecordings, {
  RECOVERED_NOTE,
  hasSavedTranscript,
} from "./InterruptedRecordings";
import type { InterruptedRecording, RecoveryError } from "./InterruptedRecordings";
import {
  ChosenRecordings,
  ImportQueue,
  transcribeWithProgress,
  useImportQueue,
} from "./ImportQueue";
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
  vocabulary: {
    title: "Vocabulary",
    subtitle:
      "Folio fixes these in every new transcript, after it transcribes. It can’t be taught a name in advance, so each fix says how Folio hears a word and how to write it. Transcripts you already have don’t change.",
  },
};

const MODEL_LABELS: Record<string, string> = {
  parakeet: "Parakeet",
  "small.en": "Whisper small (English)",
  "medium.en": "Whisper medium (English)",
};

type SaveStatus = "saved" | "saving" | "error";

/** How often old recordings are looked for while Folio runs. */
const DAY_MS = 24 * 60 * 60 * 1000;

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
  /** The last addition it holds: see `SessionJson`. */
  lastAddition?: string;
  /** Folio made the recording, so more can be recorded into it. */
  ownRecording: boolean;
}

const SAVE_LABELS: Record<SaveStatus, string> = {
  saved: "Saved locally",
  saving: "Saving locally…",
  error:
    "Local save failed. Your edits are still on screen, and Folio tries again after your next edit.",
};

// The header's badge: the failure's own line says the rest.
const BADGE_LABELS: Record<SaveStatus, string> = { ...SAVE_LABELS, error: "Not saved" };

// `at`: when this window last saved the open transcript. `data-widest` is the
// badge's widest routine state, which theme.css keeps room for, so the header's
// buttons stay put as autosave comes and goes.
function SaveBadge({ status, at }: { status: SaveStatus; at: string | null }) {
  return (
    <span
      className={`save-badge save-badge-${status}`}
      data-testid="save-status"
      data-widest={`${SAVE_LABELS.saved} · 00:00`}
    >
      <span className="save-badge-label">
        {status === "saved" && <CheckIcon />}
        <span>
          {BADGE_LABELS[status]}
          {status === "saved" && at && <span className="tabular"> · {clockTime(at)}</span>}
        </span>
      </span>
    </span>
  );
}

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
  /** Folio made the recording, so more can be recorded into it. */
  ownRecording?: boolean;
  /** Folio closed while adding to it, and what was added isn't in the transcript yet. */
  unsavedAddition?: boolean;
  /** When Folio deleted the recording, as chosen in Models & settings. */
  audioDeletedAt?: string | null;
}

/** Good or neutral news about the transcript just opened. */
interface TranscriptNews {
  variant: "privacy" | "info";
  text: string;
}

/** A transcript's name: its recording's, without the extension. */
function transcriptName(meta: OpenSessionMeta): string {
  return meta.audioFilename.replace(/\.[^.]+$/, "") || "Draft transcript";
}

/** Why a loaded transcript's recording can't be played, or null when it can. */
function audioProblemOf(loaded: LoadedSession): AudioProblem | null {
  if (loaded.audioAvailable) return null;
  if (loaded.audioDeletedAt) {
    return { kind: "deleted", deletedAt: loaded.audioDeletedAt };
  }
  return { kind: loaded.audioExists ? "notApproved" : "missing", path: loaded.session.audioPath };
}

/** What to say on a transcript whose recording Folio closed during, at `sec`. */
function closedNews(sec: number, continuedAt?: string, marked = true): TranscriptNews {
  return {
    variant: "info",
    text: continuedAt
      ? `Folio closed during this recording at ${mmss(sec)}, and the recording was continued at ${clockTime(continuedAt)}.${marked ? " The line marks where." : ""}`
      : `Folio closed during this recording, at ${mmss(sec)}. Everything said before then is here.`,
  };
}

/** What to say once `sec` seconds have gone on the end of a transcript. */
function addedNews(sec: number): TranscriptNews {
  return { variant: "privacy", text: `Added ${mmss(sec)} to the end of this transcript.` };
}

/**
 * The recording's address for the player. It changes when more is recorded into
 * it, or the player could use the shorter file it already loaded.
 */
function audioSrcOf({ audioPath, lastAddition }: { audioPath: string; lastAddition?: string }): string {
  const src = convertFileSrc(audioPath);
  return lastAddition ? `${src}?extended=${encodeURIComponent(lastAddition)}` : src;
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
  // Where the recording has got to, for the quit dialog.
  const recordingRef = useRef({ active: false, finishing: false, elapsedS: 0 });
  const mainRef = useRef<HTMLElement>(null);
  // The page's title: a transcript's name, or the page's own heading.
  const headingRef = useRef<HTMLHeadingElement>(null);
  // What the Record page is asked to do from outside it.
  const [recordRequest, setRecordRequest] = useState<RecordRequest | null>(null);
  const requestIdRef = useRef(0);
  function requestRecord(kind: RecordRequest["kind"]) {
    requestIdRef.current += 1;
    setRecordRequest({ kind, id: requestIdRef.current });
  }
  // Someone is quitting Folio while it records: asking first, or saving the
  // transcript and then closing. Mirrored in a ref for saves under way.
  const [quitting, setQuittingState] = useState<"asking" | "saving" | null>(null);
  const quittingRef = useRef<"asking" | "saving" | null>(null);
  const setQuitting = (step: "asking" | "saving" | null) => {
    quittingRef.current = step;
    setQuittingState(step);
  };
  const [stopProgress, setStopProgress] = useState<ProgressView | null>(null);
  // The recording about to be recorded on, or being recorded on.
  const [continuing, setContinuing] = useState<Continuing | null>(null);
  const [leaveBlocked, setLeaveBlocked] = useState(false);
  const [installedAsrModel, setInstalledAsrModel] = useState<string | null>(null);
  const [debugAsrModel, setDebugAsrModel] = useState<string | null>(null);
  const [modelsChecked, setModelsChecked] = useState(false);
  const asrModel = debugAsrModel ?? installedAsrModel;
  const [saveStatus, setSaveStatus] = useState<SaveStatus>("saved");
  // When a transcript was last saved from this window, for the header's badge.
  // Set anew after each successful write, so the autosave effect re-checks the
  // screen against disk (an undo can land while a write is in flight).
  const [savedAt, setSavedAt] = useState<{ id: string; at: string } | null>(null);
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
  // The addition being finished (`finishAddition`). Only the latest one touches
  // the screen.
  const additionRef = useRef<{ id: string } | null>(null);
  const [reviewTab, setReviewTab] = useState<"transcript" | "notes">("transcript");
  // Find holding the words a search found, for a transcript opened from it.
  const [openFind, setOpenFind] = useState<string | null>(null);
  // A new recording's notes file, kept for crash safety until the transcript
  // holding its notes has been saved once.
  const notesFileRef = useRef<string | null>(null);
  // Something to know about the transcript just created (e.g. speakers couldn't be labelled).
  const [transcriptNote, setTranscriptNote] = useState<string | null>(null);
  const [transcriptNews, setTranscriptNews] = useState<TranscriptNews | null>(null);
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

  // Delete recordings older than the limit chosen in Models & settings, if
  // there is one: now, and once a day while Folio runs. Never the open one.
  useEffect(() => {
    const sweep = () =>
      invoke<number>("sweep_old_recordings", { keep: metaRef.current?.id ?? null }).then(
        (deleted) => {
          if (deleted > 0) setLibrarySaves((n) => n + 1);
        },
        (e) => console.error("deleting old recordings:", e),
      );
    void sweep();
    const daily = setInterval(() => void sweep(), DAY_MS);
    return () => clearInterval(daily);
  }, []);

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

  function refreshInterrupted() {
    invoke<InterruptedRecording[]>("list_interrupted_recordings")
      .then((found) => setInterrupted(found ?? []))
      .catch(() => {
        // Recovery is an offer; a failed check must not disrupt the app.
      });
  }

  // Offer recovery once, at launch: nothing is recording yet.
  useEffect(refreshInterrupted, []);

  // A transcript opens at its top, not where the page before it was scrolled to.
  // A layout effect, so it runs before the editor's effects: one opened from a
  // search then focuses the row with the words, scrolling down to it.
  useLayoutEffect(() => {
    if (view === "transcribe" && mainRef.current) mainRef.current.scrollTop = 0;
  }, [view, currentSessionMeta?.id]);

  // The page that held the focus has gone: start from the transcript's title.
  const openedId = view === "transcribe" && state !== null ? currentSessionMeta?.id : undefined;
  useEffect(() => {
    if (openedId) headingRef.current?.focus({ preventScroll: true });
  }, [openedId]);

  // Folio is being quit while it records (Quit in its icon's menu, ⌘Q, Quit
  // in the Dock): the backend holds it open, so ask.
  useEffect(() => {
    const listening = listen<null>("quit-requested", () => {
      if (quittingRef.current) return;
      const { active, finishing } = recordingRef.current;
      if (finishing) setQuitting("saving");
      else if (active) setQuitting("asking");
      // It finished meanwhile: close once its transcript is saved.
      else void flushPendingSave().then((saved) => saved && quitApp());
    });
    return () => void listening.then((off) => off());
  }, []);

  // Recording controlled without opening Folio: the icon in the tray or menu
  // bar, the shortcut, the tab on the edge of the screen, or right-clicking
  // Folio in the taskbar or the Dock ("open" is the backend's). Through a ref,
  // so the listener always runs the latest.
  const trayCommandRef = useRef<(command: string) => void>(() => {});
  trayCommandRef.current = (command) => {
    if (command === "start" || command === "import") {
      // While recording, the window stays on the recording.
      if (!recordingActive) setWanted(command);
    } else if (command === "pause" || command === "resume" || command === "stop") {
      if (command === "stop") {
        // A start asked for a moment ago that hasn't reached Record: it won't now.
        setWanted((wanted) => (wanted === "start" ? null : wanted));
        startsRef.current += 1;
        // Stopped there rather than in the quit dialog: don't quit as well.
        if (quittingRef.current === "asking") setQuitting(null);
      }
      // Record decides whether there is anything to do. It knows before this
      // page does: `recordingActive` follows a moment after a recording starts.
      requestRecord(command);
    }
  };
  useEffect(() => {
    const listening = listen<string>("tray-command", (e) => trayCommandRef.current(e.payload));
    // The backend sends now what was chosen before this listened.
    void listening.then(() => emit("page-ready"));
    return () => void listening.then((off) => off());
  }, []);

  // "Open transcript" in a notification about one saved while Folio's window
  // was closed (Windows). Folio may show another one by now.
  const openTranscriptRef = useRef<(id: string) => void>(() => {});
  openTranscriptRef.current = (id) => {
    if (recordingActive || transcribing || recovering) return;
    // Already open: keep its undo history.
    if (metaRef.current?.id === id) setView("transcribe");
    else void openSession(id);
  };
  useEffect(() => {
    const listening = listen<string>("open-transcript", (e) => openTranscriptRef.current(e.payload));
    return () => void listening.then((off) => off());
  }, []);

  // A start or an import asked for from elsewhere. Opened at login, or by
  // "Import recordings…" in the taskbar or the Dock, Folio can be asked before
  // it has checked for a model: it waits until it has. Only the latest is kept.
  const [wanted, setWanted] = useState<"start" | "import" | null>(null);
  useEffect(() => {
    if (!wanted || !modelsChecked) return;
    setWanted(null);
    void (wanted === "start" ? startFromElsewhere() : importFromElsewhere());
  }, [wanted, modelsChecked]);

  // Counts starts from elsewhere, and what cancels them (Stop, or an import
  // from elsewhere): a start goes ahead only if neither came after it.
  const startsRef = useRef(0);

  /** The import card, with the file picker open on it. */
  async function importFromElsewhere() {
    if (recordingActive) return;
    // A start from elsewhere that hasn't reached Record yet: it won't now.
    startsRef.current += 1;
    const opening = ++openingRef.current;
    setContinuing(null);
    const cleared = await startImport();
    // Something else was opened meanwhile, such as a start from elsewhere.
    if (openingRef.current !== opening) return;
    // Without a model, the card says how to add one instead.
    if (cleared && asrModel) void chooseRecordings();
  }

  /** Always a new recording, even with "Record more" open. */
  async function startFromElsewhere() {
    const start = ++startsRef.current;
    openingRef.current += 1;
    setContinuing(null);
    const ready = await startRecordView();
    if (startsRef.current !== start) return;
    // It can't start yet. Folio's window says why, and the backend brings it up.
    if (!ready || !asrModel || transcribing || recovering) void emit("start-declined");
    else requestRecord("start");
  }

  function quitApp() {
    void invoke("quit_app");
  }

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
      const updatedAt = new Date().toISOString();
      try {
        await invoke("save_session", {
          session: buildSession({
            id: live.id,
            createdAt: live.createdAt,
            updatedAt,
            audioPath: live.audioPath,
            diarized: live.diarized,
            state: snapshot,
            notes: notesText,
            lastAddition: live.lastAddition,
          }),
        });
        queuedWritesRef.current -= 1;
        if (metaRef.current?.id === meta.id) {
          savedStateRef.current = snapshot;
          savedNotesRef.current = notesText;
          if (notesFileRef.current === meta.audioPath) {
            notesFileRef.current = null;
            // Waited for, so quitting doesn't leave it behind. Best effort: a
            // leftover file is removed with the recording.
            await invoke("forget_recording_notes", { audioPath: meta.audioPath }).catch(() => {});
          }
          setSavedAt({ id: meta.id, at: updatedAt });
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
  }, [state, notes, currentSessionMeta, savedAt]);

  // Open a saved session from the Library: load its JSON, restore the editor
  // and audio, and switch to the review view. When the recording can't be
  // played (moved or deleted, or saved by an older version without approval),
  // the player says so and offers "Find the file…". `note` is shown above it,
  // as when a transcript has just been created: a queue opens its transcripts
  // with why they have no speakers. `found`: it was opened from a search, so
  // Find holds the words, or the notes open when they hold every match.
  async function openSession(id: string, note: string | null = null, found?: FoundIn) {
    const opening = ++openingRef.current;
    setContinuing(null);
    if (additionRef.current?.id === id && metaRef.current?.id === id) {
      // What was added to it is still being transcribed: back to that.
      setView("transcribe");
      return;
    }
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
      setReviewTab(found?.notesOnly ? "notes" : "transcript");
      setOpenFind(found && !found.notesOnly ? found.text : null);
      setTranscriptNote(note);
      setTranscriptNews(null);
      setHistory(initHistory(res.session.editorState));
      setDiarized(res.session.diarized);
      setCurrentSessionMeta({
        id: res.session.id,
        createdAt: res.session.createdAt,
        audioPath: res.session.audioPath,
        audioFilename: res.session.audioFilename,
        diarized: res.session.diarized,
        lastAddition: res.session.lastAddition,
        ownRecording: res.ownRecording ?? false,
      });
      setStatus("idle");
      setAudioSrc(res.audioAvailable ? audioSrcOf(res.session) : undefined);
      setAudioProblem(audioProblemOf(res));
      setView("transcribe");
      if (res.unsavedAddition) await finishAddition(res.session);
    } catch (e) {
      if (openingRef.current !== opening) return;
      setStatus(
        `error: Couldn't open this transcript. Refresh the list in Transcripts, then try again. Details: ${String(e)}`,
      );
    }
  }

  // Put a transcript just made, or just added to, on screen and save it at once.
  // Returns whether it was saved.
  function showAndSave(
    meta: OpenSessionMeta,
    editorState: EditorState,
    shown: { notes: string; note: string | null; news: TranscriptNews | null },
  ): Promise<boolean> {
    setCurrentSessionMeta(meta);
    setHistory(initHistory(editorState));
    notesRef.current = shown.notes;
    setNotes(shown.notes);
    // News is about the transcript: show it there.
    setReviewTab(shown.notes && !shown.news ? "notes" : "transcript");
    setTranscriptNote(shown.note);
    setTranscriptNews(shown.news);
    notesFileRef.current = meta.ownRecording ? meta.audioPath : null;
    setAudioSrc(audioSrcOf(meta));
    setAudioProblem(null);
    setStatus("idle");
    return persist(meta, editorState, shown.notes);
  }

  // Put what was recorded into the open transcript's recording on the end of
  // `before`, its text. Not an edit, so Undo can't take it away.
  function addToTranscript(
    recorded: RecordedTranscript,
    before: EditorState | null,
    newNotes: string,
  ): Promise<boolean> {
    const open = metaRef.current;
    if (!open || !before) return Promise.resolve(false);
    return showAndSave(
      { ...open, lastAddition: recorded.joins?.at(-1)?.resumedAt },
      continuedState(recorded, before),
      { notes: newNotes, note: recorded.note, news: addedNews(recorded.recordedSec ?? 0) },
    );
  }

  // Folio closed while recording more into the transcript just opened: put that
  // part on its end now, whichever page is open by then. Until it is, it stays
  // in its file, for the next time: also when another transcript is opened
  // before it has been transcribed.
  async function finishAddition(session: SessionJson) {
    const { id, audioPath, diarized } = session;
    const addition = { id };
    const latest = () => additionRef.current === addition;
    const stillOpen = () => latest() && metaRef.current?.id === id;
    const missing = (why: string) =>
      setTranscriptNote(`What was recorded before Folio closed isn't in this transcript yet: ${why}`);
    if (!asrModel) {
      missing("install a verified transcription model, on the Models page, then open it again.");
      return;
    }
    additionRef.current = addition;
    setProgress({ fraction: 0, label: "Preparing the recording…" });
    setHistory(null);
    try {
      const typed = await recoverNotes(audioPath);
      const recorded = await openInterrupted(
        audioPath,
        {
          model: asrModel,
          diarize: diarized,
          earlier: diarized ? earlierTranscript(session.editorState) : undefined,
        },
        setProgress,
      );
      if (!stillOpen()) return;
      await addToTranscript(recorded, session.editorState, typed ?? session.notes ?? "");
      // By transcript: the notice has the path in another form on Windows.
      setInterrupted((list) => list.filter((r) => r.sessionId !== id));
    } catch (e) {
      if (!stillOpen()) return;
      setHistory(initHistory(session.editorState));
      missing(String(e));
    } finally {
      if (latest()) {
        additionRef.current = null;
        setProgress(null);
      }
    }
  }

  // Remove a saved transcript, from Transcripts. It joins the write queue, and
  // closes the transcript if it is open, so no save brings it back.
  function removeTranscript(id: string): Promise<void> {
    return enqueueWrite(async () => {
      await invoke("delete_session", { id });
      if (metaRef.current?.id !== id) return;
      setHistory(null);
      setAudioSrc(undefined);
      setCurrentSessionMeta(null);
    });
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
        const moved = {
          ...meta,
          audioPath: path,
          audioFilename: basename(path),
          ownRecording: false,
        };
        setCurrentSessionMeta(moved);
        setAudioProblem(null);
        setAudioSrc(audioSrcOf(moved));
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
  // wasn't saved. Returns whether the empty card shows.
  async function startImport(): Promise<boolean> {
    const leaving = metaRef.current?.id;
    if (progress || !(await flushPendingSave())) {
      setView("transcribe");
      return false;
    }
    // Another transcript was opened while the save ran; leave it alone.
    if (metaRef.current?.id !== leaving) return false;
    setHistory(null);
    setAudioSrc(undefined);
    setCurrentSessionMeta(null);
    setSelection([]);
    setProgress(null);
    setStatus("idle");
    const cleared = queue.clearIfAllSaved();
    setView("transcribe");
    return cleared;
  }

  function navigate(next: View) {
    if (recordingActive && view === "record") {
      if (next !== "record") setLeaveBlocked(true);
      return;
    }
    openingRef.current += 1;
    setContinuing(null);
    if (next === "transcribe") void startImport();
    else if (next === "record") void startRecordView();
    else setView(next);
  }

  // Show the Record page. An open transcript is saved first; if its latest edit
  // can't be saved it stays open (the header shows the failure), because the
  // recording will replace it when it stops. Returns whether it's showing.
  async function startRecordView(): Promise<boolean> {
    if (!(await flushPendingSave())) {
      setView("transcribe");
      return false;
    }
    setView("record");
    return true;
  }

  // "Record more": record on at the end of the open transcript's recording.
  async function recordMore() {
    const meta = metaRef.current;
    // Saved first: an edit that can't be saved keeps the transcript open.
    if (!meta || !(await flushPendingSave())) return;
    const length = await invoke<number | null>("recording_duration", { path: meta.audioPath }).catch(
      () => null,
    );
    const current = stateRef.current;
    if (metaRef.current?.id !== meta.id || !current) return;
    setContinuing({
      kind: "transcript",
      audioPath: meta.audioPath,
      title: recordingLabel(transcriptName(meta)),
      endsAtSec: length ?? current.sentences.at(-1)?.words.at(-1)?.end ?? 0,
      lastLines: lastLines(current),
      notes: notesRef.current,
      sessionId: meta.id,
      earlier: meta.diarized ? earlierTranscript(current) : undefined,
    });
    setView("record");
  }

  // Run `work` on a recording left without a transcript. Nothing else starts on
  // one meanwhile.
  async function whileRecovering(work: () => Promise<void>) {
    recoveringRef.current = true;
    setRecovering(true);
    setRecoveryError(null);
    try {
      await work();
    } finally {
      recoveringRef.current = false;
      setRecovering(false);
    }
  }

  // "Continue recording", on a recording Folio closed during.
  async function continueInterrupted(recording: InterruptedRecording) {
    const { audioPath } = recording;
    if (recoveringRef.current || recordingActive) return;
    await whileRecovering(async () => {
      try {
        if (!(await flushPendingSave())) {
          setView("transcribe");
          return;
        }
        const typed = await recoverNotes(audioPath);
        openingRef.current += 1;
        setContinuing({
          kind: "interrupted",
          audioPath,
          title: recordingLabel(recording.name),
          endsAtSec: recording.durationSec,
          lastLines: lastLines(loadTranscript({ segments: recording.lastSegments ?? [] })),
          notes: typed ?? "",
        });
        setView("record");
      } catch (e) {
        setRecoveryError({ audioPath, message: `Couldn't continue it: ${String(e)}` });
      }
    });
  }

  // Cancelled, or the new part discarded: back to where it was chosen.
  function cancelContinuing() {
    const back = continuing?.kind === "transcript" ? "transcribe" : "library";
    setContinuing(null);
    setView(back);
    if (back === "library") refreshInterrupted();
  }

  function recordingChanged(active: boolean, finishing: boolean) {
    recordingRef.current.active = active;
    recordingRef.current.finishing = finishing;
    setRecordingActive(active);
    if (!active) setLeaveBlocked(false);
  }

  // Stop was pressed and the transcript made: save it, then close Folio if
  // that is what it was stopped for.
  async function recordingFinished(recorded: FinishedRecording) {
    const { audioPath } = recorded;
    const joined = recorded.joins?.at(-1);
    // Opening the transcript takes the Record page away before it can say so.
    recordingChanged(false, false);
    setContinuing(null);
    // It is open now, so it isn't offered as interrupted any more.
    setInterrupted((list) => list.filter((r) => r.audioPath !== audioPath));
    setView("transcribe");
    const saved =
      continuing?.kind === "transcript"
        ? await addToTranscript(recorded, stateRef.current, recorded.notes)
        : await openNewTranscript(recorded, audioPath, {
            notes: recorded.notes,
            news:
              joined &&
              ((state) =>
                closedNews(
                  joined.atSec,
                  joined.resumedAt,
                  // With nothing said since, there is no line to point to.
                  state.sentences.some((s) => s.resumedAt === joined.resumedAt),
                )),
          });
    if (quittingRef.current !== "saving") return;
    // If it couldn't be saved, stay open: the header says so.
    if (saved) quitApp();
    else setQuitting(null);
  }

  // Open a just-created transcript in the editor and save it at once. `made`
  // comes with a recording Folio made. Returns whether it was saved.
  function openNewTranscript(
    result: RecordedTranscript,
    path: string,
    made?: { notes: string; news?: (state: EditorState) => TranscriptNews },
  ): Promise<boolean> {
    const { speakersLabelled, note } = result;
    const editorState = continuedState(result);
    setDiarized(speakersLabelled);
    setSelection([]);
    setView("transcribe");
    return showAndSave(
      {
        id: newId(),
        createdAt: new Date().toISOString(),
        audioPath: path,
        audioFilename: basename(path),
        diarized: speakersLabelled,
        ownRecording: made !== undefined,
      },
      editorState,
      { notes: made?.notes ?? "", note, news: made?.news?.(editorState) ?? null },
    );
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
    const options = transcribeOptions(asrModel);
    await transcribeAndOpen(
      () => transcribeWithProgress(path, options, setProgress),
      (r) => openNewTranscript(r, path),
    );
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

  // Open a recording Folio closed during, with its notes: from the transcript
  // saved while it was made, or if there is none by transcribing it.
  async function recoverRecording(recording: InterruptedRecording) {
    const path = recording.audioPath;
    const saved = hasSavedTranscript(recording);
    const failed = saved ? "Couldn't open it" : "Couldn't recover it";
    if (recoveringRef.current || transcribing || recordingActive) return;
    if (!asrModel) {
      setRecoveryError({
        audioPath: path,
        message: `${failed}: install a verified transcription model first, on the Models page.`,
      });
      return;
    }
    if (recording.sessionId) {
      // Opening its transcript puts what was being added on the end.
      await openSession(recording.sessionId);
      return;
    }
    await whileRecovering(async () => {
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
      let notes: string;
      try {
        notes = (await recoverNotes(path)) ?? "";
      } catch (e) {
        setProgress(null);
        setRecoveryError({ audioPath: path, message: `${failed}: ${String(e)}` });
        return;
      }
      const transcribe = saved ? openInterrupted : transcribeWithProgress;
      const done = await transcribeAndOpen<RecordedTranscript>(
        () => transcribe(path, transcribeOptions(asrModel), setProgress),
        (r) =>
          saved
            ? openNewTranscript(r, path, { notes, news: () => closedNews(recording.durationSec) })
            : openNewTranscript(
                { ...r, note: r.note ? `${RECOVERED_NOTE} ${r.note}` : RECOVERED_NOTE },
                path,
                { notes },
              ),
      );
      if (done) setInterrupted((list) => list.filter((r) => r.audioPath !== path));
    });
  }

  async function deleteInterrupted(recording: InterruptedRecording) {
    if (recoveringRef.current) return;
    const { audioPath } = recording;
    await whileRecovering(async () => {
      try {
        await invoke("delete_interrupted_recording", { audioPath });
        setInterrupted((list) => list.filter((r) => r.audioPath !== audioPath));
      } catch (e) {
        setRecoveryError({ audioPath, message: `Couldn't delete it: ${String(e)}` });
      }
    });
  }

  // Make a transcript with progress shown, then hand it to `open`. Returns
  // whether it got that far; errors go to the status line.
  async function transcribeAndOpen<T extends NewTranscript>(
    transcribe: () => Promise<T>,
    open: (result: T) => Promise<unknown>,
  ): Promise<boolean> {
    setHistory(null);
    setCurrentSessionMeta(null);
    setStatus("transcribing…");
    setProgress({ fraction: 0, label: "Starting…" });
    try {
      const result = await transcribe();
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
  const transcriptTitle = currentSessionMeta ? transcriptName(currentSessionMeta) : "Draft transcript";
  const errorMessage = status.startsWith("error")
    ? status.replace(/^error[^:]*:\s*/, "")
    : null;

  return (
    <>
    <div className="app-shell" inert={quitting !== null}>
      {/* An open transcript belongs to Transcripts, not to Import recording. */}
      <Sidebar view={reviewing ? "library" : view} onNavigate={navigate} />
      <TitleBar />

      <main ref={mainRef} className={reviewing ? "app-main transcript-workspace" : "app-main"}>
        <SaveAnnouncer status={saveStatus} />
        {reviewing ? (
          <header className="draft-header">
            <div style={{ minWidth: 0 }}>
              <h1 ref={headingRef} tabIndex={-1} title={transcriptTitle}>
                {transcriptTitle}
              </h1>
              <div className="draft-meta">Draft transcript</div>
            </div>
            {/* The save badge leads the header's actions, where you look before
                leaving, and wraps with them. */}
            <div className="draft-header-actions">
              <SaveBadge
                status={saveStatus}
                at={savedAt && savedAt.id === currentSessionMeta?.id ? savedAt.at : null}
              />
              {currentSessionMeta?.ownRecording && !audioProblem && (
                <Button onClick={() => void recordMore()}>
                  <MicrophoneIcon /> Record more
                </Button>
              )}
              <Button onClick={() => void startImport()}>Import another</Button>
              <Button
                variant="danger"
                data-testid="delete-transcript"
                onClick={() => void deleteTranscript()}
              >
                Delete transcript and audio
              </Button>
            </div>
            {/* A failure says what happens next on a line of its own, under the
                title and actions. Screen readers hear it from SaveAnnouncer. */}
            {saveStatus === "error" && (
              <p className="save-error" data-testid="save-error">
                {SAVE_LABELS.error}
              </p>
            )}
          </header>
        ) : (
          <header className="page-header">
            <h1 ref={headingRef} tabIndex={-1}>
              {heading.title}
            </h1>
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
          recordings={interrupted.filter(
            (r) => !(view === "record" && r.audioPath === continuing?.audioPath),
          )}
          busy={transcribing || recordingActive || recovering}
          error={recoveryError}
          onOpen={(r) => void recoverRecording(r)}
          onContinue={(r) => void continueInterrupted(r)}
          onDelete={(r) => void deleteInterrupted(r)}
          onNoneLeft={() => headingRef.current?.focus()}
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

                  <SpeakerBar
                    when="transcribe"
                    labelSpeakers={detectSpeakers}
                    onLabelSpeakers={setDetectSpeakers}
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
                  {transcriptNews && (
                    <Banner
                      variant={transcriptNews.variant}
                      role="status"
                      style={{ marginTop: "var(--space-3)" }}
                    >
                      {transcriptNews.text}
                    </Banner>
                  )}
                  {transcriptNote && (
                    <Banner variant="warning" role="status" style={{ marginTop: "var(--space-3)" }}>
                      {transcriptNote}
                    </Banner>
                  )}
                  <Tabs
                    label="Transcript view"
                    idPrefix="review-"
                    tabs={VIEW_TABS}
                    selected={reviewTab}
                    onSelect={setReviewTab}
                    style={{ marginTop: "var(--space-3)" }}
                  />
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
                      openFind={openFind}
                      onFindOpened={() => setOpenFind(null)}
                      onAddFix={async (heard, written) => {
                        await invoke("add_vocabulary_fix", {
                          heard,
                          written,
                          source: `Find & replace in “${transcriptTitle}”`,
                        });
                      }}
                      onRemoveFix={async (heard) => {
                        await invoke("remove_vocabulary_fix", { heard });
                      }}
                      onOpenVocabulary={() => navigate("vocabulary")}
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
              onActiveChange={recordingChanged}
              device={device}
              hintDismissed={recordHintDismissed}
              onDismissHint={() => setRecordHintDismissed(true)}
              onFinished={(r: FinishedRecording) => void recordingFinished(r)}
              continuing={continuing}
              onCancelContinuing={cancelContinuing}
              request={recordRequest}
              onRequestHandled={() => setRecordRequest(null)}
              onStopFailed={() => setQuitting(null)}
              onElapsed={(seconds) => {
                recordingRef.current.elapsedS = seconds;
              }}
              onProgress={setStopProgress}
            />
          ) : view === "models" ? (
            <Models
              onPacksChanged={updateModelStatus}
              device={device}
              onRecord={() => navigate("record")}
              openSessionId={currentSessionMeta?.id ?? null}
              onRecordingsDeleted={() => setLibrarySaves((n) => n + 1)}
            />
          ) : view === "vocabulary" ? (
            <Vocabulary />
          ) : (
            <Library
              onOpen={(id, found) => void openSession(id, null, found)}
              onImport={() => void startImport()}
              onRemove={removeTranscript}
              changes={librarySaves}
            />
          )}
        </div>
      </main>
    </div>
    {quitting && (
      <QuitDialog
        step={quitting}
        elapsedS={recordingRef.current.elapsedS}
        progress={stopProgress}
        onKeepRecording={() => setQuitting(null)}
        onStopAndQuit={() => {
          setQuitting("saving");
          requestRecord("stop");
        }}
        onQuitNow={() => void invoke("quit_now")}
      />
    )}
    </>
  );
}

function CheckIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 16 16"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M3 8.5l3.2 3L13 4.5" />
    </svg>
  );
}

function MicrophoneIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 14 14"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
    >
      <rect x="4.5" y="1" width="5" height="8" rx="2.5" />
      <path d="M2.5 6.5a4.5 4.5 0 0 0 9 0M7 11v2" />
    </svg>
  );
}
