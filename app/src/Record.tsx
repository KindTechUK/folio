import { memo, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";
import type { Transcript } from "@core/types";
import { liveJoinLabel } from "./continued";
import type { Continuing, Join, Line, RecordedTranscript } from "./continued";
import { mmss } from "./format";
import { useInlineConfirm } from "./inlineConfirm";
import { withProgress } from "./progress";
import type { ProgressView } from "./progress";
import MicrophoneChoice from "./MicrophoneChoice";
import SpeakerBar, { requestedSpeakers } from "./SpeakerBar";
import Tabs, { VIEW_TABS } from "./Tabs";
import { Banner, Button } from "./ui";
import { RecordHint } from "./Device";
import type { DeviceProfile } from "./Device";

/** One utterance as the backend emits it (`record-utterance`). */
interface Utterance {
  start: number;
  end: number;
  text: string;
}

interface Level {
  level: number;
  speaking: boolean;
  elapsedS: number;
  /** Seconds of speech waiting to be transcribed. */
  backlogS: number;
}

interface Warnings {
  silent: boolean;
  narrowband: boolean;
}

interface Status {
  message: string | null;
  transient: boolean;
}

/** A stretch the computer slept through while recording (`record-slept`), in local clock time. */
interface Slept {
  from: string;
  to: string;
}

/** What `start_recording` returns. */
interface StartedRecording {
  audioPath: string;
  /** The system was asked to stay awake while recording (macOS and Windows). */
  keepsAwake: boolean;
  /** Where in the recording it was picked up again, when it was. */
  resumedAtSec?: number | null;
  /** The speech model was ready, so live text is too. */
  liveReady?: boolean;
}

/** Something the Record page is asked to do from outside it (quitting, the tray). */
export interface RecordRequest {
  kind: "start" | "pause" | "resume" | "stop";
  /** Each request has its own: the page acts once per id. */
  id: number;
}

/** What `transcribe` returns, and `stop_recording` as part of its result. */
export interface NewTranscript {
  transcript: Transcript;
  speakersLabelled: boolean;
  /** Something the user should know about the result (e.g. labelling failed). */
  note: string | null;
  /** Speakers were asked for, but no speaker-detection pack is installed. */
  speakerPackMissing: boolean;
}

/** What a finished recording hands to the transcript view. */
export interface FinishedRecording extends RecordedTranscript {
  audioPath: string;
  notes: string;
}

const SILENT_MESSAGE =
  "Folio is receiving no sound from the microphone. Check that it isn't muted, and on Windows " +
  "that Settings > Privacy & security > Microphone allows desktop apps.";
const NARROWBAND_MESSAGE =
  "This looks like a headset microphone. Headsets are tuned to pick up only the wearer, so other " +
  "people in the room may be missed. For a conversation in a room, use the computer's built-in " +
  "microphone or a USB desk microphone.";
const OPENING_MESSAGE = "Opening the microphone…";
const OPENING_HINT =
  "Bluetooth headsets can take a few seconds to connect. If your computer asks whether Folio " +
  "can use the microphone, choose Allow.";
/** Add the hint once opening the microphone has taken this long (ms). */
const OPENING_HINT_DELAY = 2500;
/** What the live text panel says until the first words arrive. */
const LIVE_EMPTY = {
  loading:
    "Live text starts in a moment, once the speech model has loaded. Everything said from now " +
    "on is already being recorded.",
  ready: "Text appears here a few seconds after someone speaks.",
  failed: "Live text isn't available for this recording.",
};
/** Save notes this long after the last keystroke (ms). */
const NOTES_SAVE_DELAY = 800;
/** Show the catching-up note once live text is this far behind (seconds). */
const BACKLOG_NOTE_S = 15;
/** Said once when it starts: the note on screen counts the seconds, which would be read out each one. */
const CATCHING_UP = "Live text is catching up. The recording itself is safe.";
const IDLE_LEVEL: Level = { level: 0, speaking: false, elapsedS: 0, backlogS: 0 };
const NO_WARNINGS: Warnings = { silent: false, narrowband: false };

type Phase = "idle" | "starting" | "recording" | "paused" | "stopping" | "discarding";

/** One thing said, with its time. */
function LiveLine({ line, earlier = false }: { line: Line; earlier?: boolean }) {
  return (
    <p className={earlier ? "live-utterance earlier" : "live-utterance"}>
      <span className="tabular live-time">{mmss(line.start)}</span>
      <span>{line.text}</span>
    </p>
  );
}

/**
 * Everything said so far, under what came before if the recording was picked up
 * again. The microphone's level changes ten times a second; this only renders
 * when something is said.
 */
const LiveLines = memo(function LiveLines({
  utterances,
  continuing,
  join,
}: {
  utterances: Utterance[];
  continuing: Continuing | null;
  join: Join | null;
}) {
  // Anything said before the recording was picked up again goes above the line
  // that marks it, with the last lines from then.
  const before = join ? utterances.filter((u) => u.start < join.atSec) : [];
  const since = join ? utterances.filter((u) => u.start >= join.atSec) : utterances;
  return (
    <>
      {continuing && join && (
        <>
          {[...continuing.lastLines, ...before].map((line, i) => (
            <LiveLine key={`${line.start}-${i}`} line={line} earlier />
          ))}
          <div className="join-line">{liveJoinLabel(continuing.kind, join)}</div>
        </>
      )}
      {since.map((u, i) => (
        <LiveLine key={`${u.start}-${i}`} line={u} />
      ))}
    </>
  );
});

export default function Record({
  asrModel,
  modelsChecked,
  modelLabel,
  onOpenModels,
  detectSpeakers,
  onDetectSpeakers,
  speakerCount,
  onSpeakerCount,
  leaveBlocked,
  importRunning,
  onActiveChange,
  onFinished,
  device,
  hintDismissed,
  onDismissHint,
  continuing,
  onCancelContinuing,
  request,
  onRequestHandled,
  onStopFailed,
  onElapsed,
  onProgress,
}: {
  asrModel: string | null;
  modelsChecked: boolean;
  modelLabel: string;
  onOpenModels: () => void;
  detectSpeakers: boolean;
  onDetectSpeakers: (on: boolean) => void;
  speakerCount: string;
  onSpeakerCount: (count: string) => void;
  /** Someone tried to leave the page while recording. */
  leaveBlocked: boolean;
  /** An imported file is still being transcribed. */
  importRunning: boolean;
  /** `finishing`: Stop was pressed, and the transcript is still being made. */
  onActiveChange: (active: boolean, finishing: boolean) => void;
  onFinished: (recording: FinishedRecording) => void;
  /** This computer's tier; null while the check is still running. */
  device: DeviceProfile | null;
  hintDismissed: boolean;
  onDismissHint: () => void;
  /** Record on at the end of this recording, rather than start a new one. */
  continuing: Continuing | null;
  /** Leave that recording as it was: cancelled, or the new part discarded. */
  onCancelContinuing: () => void;
  /** Acted on once per id, as soon as it can be. */
  request: RecordRequest | null;
  onRequestHandled: () => void;
  /** Stop made no transcript. The page says why, and the recording is kept. */
  onStopFailed: () => void;
  onElapsed: (seconds: number) => void;
  /** How far Stop has got. */
  onProgress: (progress: ProgressView | null) => void;
}) {
  const [phase, setPhase] = useState<Phase>("idle");
  const [utterances, setUtterances] = useState<Utterance[]>([]);
  const [level, setLevel] = useState<Level>(IDLE_LEVEL);
  const [warnings, setWarnings] = useState<Warnings>(NO_WARNINGS);
  const [deviceStatus, setDeviceStatus] = useState<string | null>(null);
  const [deviceName, setDeviceName] = useState<string | null>(null);
  const statusTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const discardConfirm = useInlineConfirm();
  const [progress, setProgress] = useState<ProgressView | null>(null);
  const [tab, setTab] = useState<"transcript" | "notes">("transcript");
  const [notes, setNotes] = useState("");
  // The latest notes, read when Stop finishes (typing can continue meanwhile).
  const notesRef = useRef("");
  const [notesError, setNotesError] = useState<string | null>(null);
  const notesTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The last save of this recording's notes file, done or not; null when there was none.
  const notesSave = useRef<Promise<void> | null>(null);
  const audioPathRef = useRef<string | null>(null);
  const unlistenRef = useRef<UnlistenFn[]>([]);
  const listRef = useRef<HTMLDivElement | null>(null);
  // Getting ready: the microphone is slow to open, so say why.
  const [openingSlow, setOpeningSlow] = useState(false);
  const openingTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The speech model loads while recording starts, unless it was ready; live
  // text follows once it has.
  const [live, setLive] = useState<keyof typeof LIVE_EMPTY>("loading");
  const [keepsAwake, setKeepsAwake] = useState(false);
  const [slept, setSlept] = useState<Slept | null>(null);
  // Where and when this recording was picked up again, if it was.
  const [join, setJoin] = useState<Join | null>(null);
  const adding = continuing?.kind === "transcript";
  const continuingTitleRef = useRef<HTMLHeadingElement | null>(null);
  const handledRequest = useRef<number | null>(null);
  const startButtonRef = useRef<HTMLButtonElement | null>(null);
  const statusRef = useRef<HTMLElement | null>(null);
  // Where focus goes once the next screen is up: the card that held it has gone.
  const focusNext = useRef<RefObject<HTMLElement | null> | null>(null);

  const active = phase !== "idle";
  const finishing = phase === "stopping";

  useEffect(() => {
    onActiveChange(active, finishing);
  }, [active, finishing]); // onActiveChange is a fresh closure each render; only changes matter

  useEffect(() => {
    onElapsed(level.elapsedS);
  }, [level.elapsedS]);

  useEffect(() => {
    onProgress(progress);
  }, [progress]);

  // The button that opened this has gone with its page: start from the title.
  useEffect(() => {
    continuingTitleRef.current?.focus();
  }, [continuing]);

  useEffect(() => {
    if (!request || request.id === handledRequest.current) return;
    // Wait until it can be acted on: Start needs the model check, and the rest
    // a microphone that has finished opening.
    if (phase === "starting" || !modelsChecked) return;
    handledRequest.current = request.id;
    onRequestHandled();
    if (request.kind === "start") {
      if (!importRunning) void start();
    } else if (request.kind === "stop") {
      if (phase === "recording" || phase === "paused") void stop();
    } else if (phase === (request.kind === "pause" ? "recording" : "paused")) {
      void togglePause();
    }
  }, [request, phase, modelsChecked]); // acts once per request, when the page is ready for it

  useEffect(() => () => stopListening(), []);

  // Get the speech model ready while the page is open, so live text needn't
  // wait for it once recording starts. Not while an import is transcribing: it
  // has a model of its own loaded.
  useEffect(() => {
    if (asrModel && !importRunning && phase === "idle") {
      invoke("prepare_speech_model", { model: asrModel }).catch(() => {
        // Recording loads the model itself, and says if it can't.
      });
    }
  }, [asrModel, importRunning]); // on opening, and once the model is known or an import ends

  useEffect(() => {
    const target = focusNext.current?.current;
    if (target) {
      focusNext.current = null;
      target.focus();
    }
  }, [phase]);

  useEffect(() => {
    const el = listRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [utterances.length]);

  function stopListening() {
    for (const off of unlistenRef.current) off();
    unlistenRef.current = [];
    if (statusTimer.current) clearTimeout(statusTimer.current);
    if (notesTimer.current) clearTimeout(notesTimer.current);
    if (openingTimer.current) clearTimeout(openingTimer.current);
  }

  function showStatus(status: Status) {
    if (statusTimer.current) clearTimeout(statusTimer.current);
    setDeviceStatus(status.message);
    if (status.transient) statusTimer.current = setTimeout(() => setDeviceStatus(null), 6000);
  }

  function reset() {
    stopListening();
    audioPathRef.current = null;
    setUtterances([]);
    setLevel(IDLE_LEVEL);
    setWarnings(NO_WARNINGS);
    setDeviceStatus(null);
    setDeviceName(null);
    discardConfirm.close();
    setProgress(null);
    setTab("transcript");
    notesRef.current = "";
    notesSave.current = null;
    setNotes("");
    setNotesError(null);
    setOpeningSlow(false);
    setLive("loading");
    setKeepsAwake(false);
    setSlept(null);
    setJoin(null);
    setPhase("idle");
  }

  // Keep a copy of the notes next to the recording while it runs, so a crash
  // doesn't lose them. The notes in this page are what gets saved on Stop.
  function editNotes(text: string) {
    notesRef.current = text;
    setNotes(text);
    if (notesTimer.current) clearTimeout(notesTimer.current);
    notesTimer.current = setTimeout(saveNotesNow, NOTES_SAVE_DELAY);
  }

  /** Save now any notes still waiting for their save timer. */
  function flushNotes() {
    if (notesTimer.current) {
      clearTimeout(notesTimer.current);
      saveNotesNow();
    }
  }

  function saveNotesNow() {
    notesTimer.current = null;
    const audioPath = audioPathRef.current;
    if (!audioPath) return;
    notesSave.current = invoke("save_recording_notes", { audioPath, text: notesRef.current }).then(
      () => setNotesError(null),
      (e) => setNotesError(String(e)),
    );
  }

  async function start() {
    if (!asrModel || phase !== "idle") return;
    setError(null);
    setUtterances([]);
    setPhase("starting");
    openingTimer.current = setTimeout(() => setOpeningSlow(true), OPENING_HINT_DELAY);
    try {
      unlistenRef.current = await Promise.all([
        listen<Utterance>("record-utterance", (e) =>
          setUtterances((list) => [...list, e.payload]),
        ),
        listen<Level>("record-level", (e) => setLevel(e.payload)),
        listen<string>("record-error", (e) => setError(e.payload)),
        listen<Warnings>("record-warnings", (e) => setWarnings(e.payload)),
        listen<Status>("record-status", (e) => showStatus(e.payload)),
        listen<string>("record-device", (e) => setDeviceName(e.payload)),
        listen<null>("record-live-ready", () => setLive("ready")),
        listen<null>("record-live-failed", () => setLive("failed")),
        listen<Slept>("record-slept", (e) => setSlept(e.payload)),
      ]);
      const started = await invoke<StartedRecording>("start_recording", {
        model: asrModel,
        continueFrom: continuing?.audioPath,
        addTo: continuing?.kind === "transcript" ? continuing.sessionId : undefined,
      });
      audioPathRef.current = started.audioPath;
      if (started.liveReady) setLive("ready");
      if (continuing) {
        const atSec = started.resumedAtSec ?? continuing.endsAtSec;
        setJoin({ atSec, resumedAt: new Date().toISOString() });
        // The clock carries on from there, even before the first level arrives.
        setLevel((l) => (l.elapsedS > 0 ? l : { ...l, elapsedS: atSec }));
        notesRef.current = continuing.notes;
        setNotes(continuing.notes);
      }
      if (openingTimer.current) clearTimeout(openingTimer.current);
      setKeepsAwake(started.keepsAwake);
      focusNext.current = statusRef;
      setPhase("recording");
    } catch (e) {
      reset();
      setError(String(e));
    }
  }

  async function togglePause() {
    const pausing = phase === "recording";
    try {
      await invoke(pausing ? "pause_recording" : "resume_recording");
      setPhase(pausing ? "paused" : "recording");
    } catch (e) {
      setError(String(e));
    }
  }

  async function stop() {
    const audioPath = audioPathRef.current;
    if (!audioPath) return;
    setPhase("stopping");
    discardConfirm.close();
    // Back up what was typed just before Stop; typing can carry on while it finishes.
    flushNotes();
    setProgress({ fraction: 0.95, label: "Finishing transcript…" });
    // What goes on the end of a transcript has speakers if the rest does.
    const options =
      continuing?.kind === "transcript"
        ? { diarize: continuing.earlier !== undefined, earlier: continuing.earlier }
        : {
            diarize: detectSpeakers,
            numSpeakers: requestedSpeakers(detectSpeakers, speakerCount),
          };
    try {
      const stopped = await withProgress(
        () => invoke<RecordedTranscript>("stop_recording", options),
        setProgress,
      );
      const finished: FinishedRecording = { ...stopped, audioPath, notes: notesRef.current };
      reset();
      onFinished(finished);
    } catch (e) {
      // The recording is kept for later: back up what was typed while it finished.
      flushNotes();
      focusNext.current = startButtonRef;
      reset();
      setError(String(e));
      onStopFailed();
    }
  }

  async function discard() {
    if (phase !== "recording" && phase !== "paused") return;
    setPhase("discarding");
    if (notesTimer.current) clearTimeout(notesTimer.current);
    notesTimer.current = null;
    focusNext.current = startButtonRef;
    try {
      // A save still on its way would bring the discarded notes back.
      if (notesSave.current) await notesSave.current;
      await invoke("discard_recording");
      reset();
      if (continuing) onCancelContinuing();
    } catch (e) {
      reset();
      setError(String(e));
    }
  }

  // Announced once recording has really started; kept in place across both cards.
  const announcer = (
    <p className="sr-only" role="status">
      {active && phase !== "starting" ? "Recording started" : ""}
    </p>
  );

  const starting = phase === "starting";
  const noModel = (
    <Banner variant="warning" role="status" style={{ marginBottom: "var(--space-4)" }}>
      A verified transcription model must be installed before recording.{" "}
      <Button size="sm" onClick={onOpenModels} style={{ marginLeft: "var(--space-2)" }}>
        Open Models &amp; settings
      </Button>
    </Banner>
  );
  const tellEveryone = (
    <Banner variant="info" role="note" style={{ marginBottom: "var(--space-4)" }}>
      Tell everyone present that you are recording.
    </Banner>
  );
  const waitForImport = importRunning && (
    <Banner variant="info" role="note" style={{ marginBottom: "var(--space-4)" }}>
      An imported recording is still being transcribed. You can record when it finishes.
    </Banner>
  );
  // Start stays put while Folio gets ready, so focus stays on it.
  const startButton = (
    <Button
      variant="primary"
      ref={startButtonRef}
      onClick={() => void start()}
      disabled={!modelsChecked || importRunning}
      aria-disabled={starting || undefined}
    >
      {starting && <span className="spinner" aria-hidden="true" />}
      {starting
        ? "Starting…"
        : !modelsChecked
          ? "Checking transcription model…"
          : continuing?.kind === "interrupted"
            ? "Continue recording"
            : "Start recording"}
    </Button>
  );
  const startStatus = (
    <p className="start-status" role="status">
      {starting && (openingSlow ? `${OPENING_MESSAGE} ${OPENING_HINT}` : OPENING_MESSAGE)}
    </p>
  );
  const startError = error && (
    <Banner variant="warning" role="alert" style={{ marginBottom: "var(--space-4)" }}>
      {error}
    </Banner>
  );

  if (continuing && (phase === "idle" || starting)) {
    const endsAt = mmss(continuing.endsAtSec);
    return (
      <>
      {announcer}
      <section className="import-card">
        <h2 ref={continuingTitleRef} tabIndex={-1}>
          {adding ? `Record more into ${continuing.title}` : `Continue ${continuing.title}`}
        </h2>
        <p className="card-intro">
          {adding
            ? `What you record now goes at the end of this transcript and its recording, from ${endsAt}.`
            : `Folio adds to the same recording and transcript, carrying on from ${endsAt}. Your notes come too.`}
        </p>
        {tellEveryone}
        {continuing.lastLines.length > 0 && (
          <div className="earlier-lines">
            <h3>{adding ? "Where it ends" : "Where it stopped"}</h3>
            {continuing.lastLines.map((line) => (
              <LiveLine key={line.start} line={line} />
            ))}
          </div>
        )}
        {waitForImport}
        {modelsChecked && !asrModel && noModel}
        <div className="start-actions">
          {(asrModel || !modelsChecked) && startButton}
          <Button variant="ghost" onClick={onCancelContinuing} disabled={starting}>
            Cancel
          </Button>
        </div>
        {startStatus}
        {startError}
      </section>
      </>
    );
  }

  if (phase === "idle" || starting) {
    return (
      <>
      {announcer}
      {device && !hintDismissed && <RecordHint device={device} onDismiss={onDismissHint} />}
      <section className="import-card">
        <h2>Record a conversation</h2>
        <p className="card-intro">
          Audio is recorded and transcribed on this device. Text appears a few seconds after each
          person finishes speaking, and the recording is saved to Transcripts when you stop.
        </p>
        {modelsChecked && !asrModel ? (
          noModel
        ) : (
          <>
            {tellEveryone}
            {asrModel && (
              <div className="model-ready">
                <div>
                  <div className="field-label">Transcription model</div>
                  <strong>{modelLabel}</strong>
                  <span> · Ready on this device</span>
                </div>
              </div>
            )}
            <MicrophoneChoice disabled={starting} />
            <SpeakerBar
              labelSpeakers={detectSpeakers}
              onLabelSpeakers={onDetectSpeakers}
              speakerCount={speakerCount}
              onSpeakerCount={onSpeakerCount}
            />
            {waitForImport}
            <div className="start-actions">{startButton}</div>
            {startStatus}
          </>
        )}
        {startError}
      </section>
      </>
    );
  }

  const busy = phase === "stopping" || phase === "discarding";
  const stateLabel =
    phase === "paused"
      ? "Paused"
      : phase === "stopping"
        ? "Finishing…"
        : phase === "discarding"
          ? "Discarding…"
          : "Recording";
  const catchingUp = level.backlogS > BACKLOG_NOTE_S && phase === "recording";
  const nothingSaid = !utterances.some((u) => !join || u.start >= join.atSec);

  return (
    <>
    {announcer}
    <section className="recording-card" aria-label="Recording">
      <div className="recording-status">
        <span
          className={phase === "recording" ? "recording-dot live" : "recording-dot"}
          aria-hidden="true"
        />
        <strong data-testid="recording-state" tabIndex={-1} ref={statusRef}>
          {stateLabel}
        </strong>
        {continuing ? (
          <span className="recording-device">
            {adding ? "Adding to" : "Continuing"} {continuing.title}
          </span>
        ) : (
          deviceName && (
            <span className="recording-device" data-testid="recording-device" title="Microphone">
              {deviceName}
            </span>
          )
        )}
        <span className="tabular" data-testid="recording-elapsed">
          {mmss(level.elapsedS)}
        </span>
        <div
          className="level-meter"
          role="meter"
          aria-label="Input level"
          aria-valuemin={0}
          aria-valuemax={1}
          aria-valuenow={phase === "recording" ? level.level : 0}
        >
          <div style={{ width: `${Math.round((phase === "recording" ? level.level : 0) * 100)}%` }} />
        </div>
      </div>
      {keepsAwake && (
        <p className="recording-hint">
          The screen can lock while Folio records. If the computer goes to sleep, recording pauses
          until it wakes.
        </p>
      )}

      <Tabs label="Recording view" tabs={VIEW_TABS} selected={tab} onSelect={setTab} />

      {/* What is added to a transcript has speakers if the transcript does. */}
      {!adding && (
        <SpeakerBar
          labelSpeakers={detectSpeakers}
          onLabelSpeakers={onDetectSpeakers}
          speakerCount={speakerCount}
          onSpeakerCount={onSpeakerCount}
          disabled={busy}
        />
      )}

      <div
        className="notes-panel"
        role="tabpanel"
        id="panel-notes"
        aria-labelledby="tab-notes"
        hidden={tab !== "notes"}
      >
        <textarea
          className="notes-input"
          aria-label="Your notes"
          aria-describedby="notes-privacy"
          placeholder="Write anything you want to remember. Only you see these notes."
          value={notes}
          onChange={(e) => editNotes(e.target.value)}
        />
        <p id="notes-privacy" className="notes-privacy">
          Private to you. Saved on this device with the transcript.
        </p>
        {notesError && (
          <p className="notes-privacy" role="alert">
            Notes couldn't be saved yet: {notesError}
          </p>
        )}
      </div>

      <div
        className="live-transcript"
        ref={listRef}
        aria-live="polite"
        data-testid="live-transcript"
        role="tabpanel"
        id="panel-transcript"
        aria-labelledby="tab-transcript"
        hidden={tab !== "transcript"}
      >
        <LiveLines utterances={utterances} continuing={continuing} join={join} />
        {nothingSaid && phase !== "stopping" && (
          <p className="live-empty">
            {live === "loading" && <span className="spinner" aria-hidden="true" />}
            {LIVE_EMPTY[live]}
          </p>
        )}
        {/* Not read out: the live region should say only what was said. */}
        {phase === "recording" && level.speaking && (
          <p className="live-listening" aria-hidden="true">
            Listening…
          </p>
        )}
      </div>

      {progress && phase === "stopping" && (
        <div className="recording-finish" aria-live="polite">
          <span>{progress.label}</span>
          <progress
            value={progress.fraction}
            max={1}
            aria-label="Finishing progress"
            style={{ width: "100%", height: 8 }}
          />
        </div>
      )}

      {discardConfirm.confirming !== null ? (
        <div key="confirm" className="recording-actions" role="group" aria-label="Confirm discard">
          <span>
            {continuing
              ? "Delete what you've just recorded? The transcript stays as it was."
              : "Delete this recording? Nothing will be saved."}
          </span>
          {/* The safe choice comes first, where the pointer was over Discard. */}
          <Button ref={discardConfirm.keepRef} onClick={discardConfirm.keep} disabled={busy}>
            Keep recording
          </Button>
          <Button variant="danger" onClick={() => void discard()} disabled={busy}>
            {continuing ? "Delete new recording" : "Delete recording"}
          </Button>
        </div>
      ) : (
        <div key="actions" className="recording-actions">
          <Button onClick={() => void togglePause()} disabled={busy}>
            {phase === "paused" ? "Resume" : "Pause"}
          </Button>
          <Button variant="primary" onClick={() => void stop()} disabled={busy}>
            {adding ? "Stop and add to transcript" : "Stop and create transcript"}
          </Button>
          <Button
            variant="ghost"
            ref={discardConfirm.triggerRef()}
            onClick={() => discardConfirm.ask()}
            disabled={busy}
          >
            Discard
          </Button>
        </div>
      )}

      {/* Notices sit below the buttons so they never move under the pointer. */}
      {leaveBlocked && (
        <Banner variant="info" role="note" style={{ marginBottom: 0 }}>
          Stop or discard the recording before leaving this page.
        </Banner>
      )}
      {error && (
        <Banner variant="warning" role="alert" style={{ marginBottom: 0 }}>
          {error}
        </Banner>
      )}
      {deviceStatus && (
        <Banner variant="info" role="status" style={{ marginBottom: 0 }}>
          {deviceStatus}
        </Banner>
      )}
      {slept && (
        <Banner variant="info" role="status" style={{ marginBottom: 0 }}>
          This computer was asleep from {slept.from} to {slept.to}, so that part wasn't recorded.
          Recording resumed when it woke.
        </Banner>
      )}
      {warnings.silent && phase === "recording" && (
        <Banner variant="warning" role="alert" style={{ marginBottom: 0 }}>
          {SILENT_MESSAGE}
        </Banner>
      )}
      {warnings.narrowband && (
        <Banner variant="info" role="note" style={{ marginBottom: 0 }}>
          {NARROWBAND_MESSAGE}
        </Banner>
      )}
      {catchingUp && (
        <p className="live-backlog">
          Live text is catching up (about {Math.round(level.backlogS)} s behind). The recording
          itself is safe.
        </p>
      )}
      <p className="sr-only" role="status">
        {catchingUp ? CATCHING_UP : ""}
      </p>

    </section>
    </>
  );
}
