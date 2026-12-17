import { useId, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { loadTranscript } from "@core/editor";
import { progressView } from "./progress";
import type { Progress, ProgressView } from "./progress";
import { basename, buildSession, newId } from "./session";
import type { NewTranscript } from "./Record";
import { Banner, Button, Chip } from "./ui";

// Several recordings chosen at once: transcribed one at a time, each saved to
// Transcripts as it finishes, without opening it in the editor.

type QueueStatus = "waiting" | "running" | "saved" | "failed" | "stopped";

interface ChosenRecording {
  path: string;
  /** Length in seconds; null when the file doesn't say, undefined while reading it. */
  durationS: number | null | undefined;
}

interface QueueItem extends ChosenRecording {
  status: QueueStatus;
  /** The latest progress while running. */
  progress: ProgressView | null;
  /** The saved transcript, once saved. */
  sessionId?: string;
  /** Why the saved transcript has no speakers, when they were asked for. */
  note?: string | null;
  /** That is because no speaker-detection pack is installed. */
  speakerPackMissing?: boolean;
  /** Why it couldn't be transcribed, once failed. */
  error?: string;
}

export interface TranscribeOptions {
  diarize: boolean;
  numSpeakers: number | undefined;
  model: string;
}

/**
 * Transcribe one recording, reporting progress as the backend sends it.
 * Rejects with the reason it couldn't be transcribed.
 */
export function transcribeWithProgress(
  path: string,
  options: TranscribeOptions,
  onProgress: (progress: ProgressView) => void,
): Promise<NewTranscript> {
  return withProgress(() => invoke<NewTranscript>("transcribe", { path, ...options }), onProgress);
}

/** Run a command that makes a transcript, reporting its progress. */
export async function withProgress<T>(
  run: () => Promise<T>,
  onProgress: (progress: ProgressView) => void,
): Promise<T> {
  // Unlisten in `finally` so the progress listener never leaks.
  let unlisten = () => {};
  const startedAt = Date.now();
  try {
    unlisten = await listen<Progress>("transcribe-progress", (event) => {
      onProgress(progressView(event.payload, (Date.now() - startedAt) / 1000));
    });
    return await run();
  } finally {
    unlisten();
  }
}

/**
 * Transcribe one recording and save it as a new transcript in the library,
 * without opening it. Resolves to the new transcript's id, with why it has no
 * speakers if they were asked for; rejects with the reason it couldn't be
 * transcribed or saved.
 */
async function transcribeToLibrary(
  path: string,
  options: TranscribeOptions,
  onProgress: (progress: ProgressView) => void,
): Promise<Pick<QueueItem, "sessionId" | "note" | "speakerPackMissing">> {
  const result = await transcribeWithProgress(path, options, onProgress);
  const now = new Date().toISOString();
  const id = newId();
  await invoke("save_session", {
    session: buildSession({
      id,
      createdAt: now,
      updatedAt: now,
      audioPath: path,
      diarized: result.speakersLabelled,
      state: loadTranscript(result.transcript),
      notes: "",
    }),
  });
  // Speakers asked for and not labelled: the note says why.
  const unlabelled = options.diarize && !result.speakersLabelled;
  return {
    sessionId: id,
    note: unlabelled ? result.note : null,
    speakerPackMissing: unlabelled && result.speakerPackMissing,
  };
}

/** Transcribing, or waiting its turn. */
function pending(item: QueueItem): boolean {
  return item.status === "running" || item.status === "waiting";
}

/**
 * The queue's state and actions. Call it from App, so the queue keeps running
 * while the person is on another page. `onTranscribed` runs after each
 * recording, saved or not.
 */
export function useImportQueue(onTranscribed: (saved: boolean) => void) {
  const [items, setItems] = useState<QueueItem[]>([]);
  // Mirrors `items` synchronously, for the running loop.
  const itemsRef = useRef<QueueItem[]>([]);
  const [stopping, setStopping] = useState(false);
  const stoppingRef = useRef(false);
  const runningRef = useRef(false);
  const optionsRef = useRef<TranscribeOptions | null>(null);

  function update(change: (list: QueueItem[]) => QueueItem[]) {
    itemsRef.current = change(itemsRef.current);
    setItems(itemsRef.current);
  }
  function patch(path: string, change: Partial<QueueItem>) {
    update((list) => list.map((item) => (item.path === path ? { ...item, ...change } : item)));
  }
  function setStop(on: boolean) {
    stoppingRef.current = on;
    setStopping(on);
  }

  // One recording at a time, in list order, until none is waiting or the
  // person asked to stop after the current one.
  async function run() {
    const options = optionsRef.current;
    if (runningRef.current || !options) return;
    runningRef.current = true;
    try {
      for (;;) {
        if (stoppingRef.current) break;
        const next = itemsRef.current.find((item) => item.status === "waiting");
        if (!next) break;
        patch(next.path, { status: "running", progress: null, error: undefined });
        try {
          const saved = await transcribeToLibrary(next.path, options, (progress) =>
            patch(next.path, { progress }),
          );
          patch(next.path, { status: "saved", progress: null, ...saved });
          onTranscribed(true);
        } catch (e) {
          patch(next.path, { status: "failed", progress: null, error: String(e) });
          onTranscribed(false);
        }
      }
    } finally {
      runningRef.current = false;
      update((list) =>
        list.map((item) => (item.status === "waiting" ? { ...item, status: "stopped" } : item)),
      );
      setStop(false);
    }
  }

  return {
    items,
    stopping,
    /** Something is transcribing or waiting its turn. */
    running: items.some(pending),
    start(chosen: ChosenRecording[], options: TranscribeOptions) {
      if (runningRef.current) return;
      optionsRef.current = options;
      setStop(false);
      update(() => chosen.map((c) => ({ ...c, status: "waiting", progress: null })));
      void run();
    },
    stopAfterCurrent: () => setStop(true),
    // A stop asked for while running still holds: the retried recording then
    // waits with the rest, for "Transcribe the rest".
    retry(path: string) {
      patch(path, { status: "waiting", error: undefined });
      void run();
    },
    resume() {
      setStop(false);
      update((list) =>
        list.map((item) => (item.status === "stopped" ? { ...item, status: "waiting" } : item)),
      );
      void run();
    },
    /** Forget a finished queue. */
    clear() {
      if (!runningRef.current) update(() => []);
    },
    /** Forget a finished queue when it left nothing to act on. */
    clearIfAllSaved() {
      if (!runningRef.current && itemsRef.current.every((item) => item.status === "saved")) {
        update(() => []);
      }
    },
  };
}

const VIDEO_EXTENSIONS = new Set(["mp4", "mov"]);

/** "M4A audio", "MP4 video". */
function recordingKind(path: string): string {
  const ext = /\.([^./\\]+)$/.exec(path)?.[1];
  if (!ext) return "Recording";
  return `${ext.toUpperCase()} ${VIDEO_EXTENSIONS.has(ext.toLowerCase()) ? "video" : "audio"}`;
}

/** "0:24", "1:00:00". */
function recordingLength(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** "these 3 transcripts have", or while the queue runs "the 1 transcript saved so far has". */
function transcriptsHave(count: number, busy: boolean): string {
  const transcripts = count === 1 ? "transcript" : "transcripts";
  const have = count === 1 ? "has" : "have";
  if (busy) return `the ${count} ${transcripts} saved so far ${have}`;
  return count === 1 ? `1 ${transcripts} ${have}` : `these ${count} ${transcripts} ${have}`;
}

function timeLeft(seconds: number): string {
  const s = Math.max(1, Math.ceil(seconds));
  return s < 60 ? `about ${s} s left` : `about ${Math.round(s / 60)} min left`;
}

function WaveIcon() {
  return (
    <svg
      className="queue-icon"
      width="22"
      height="22"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M4 10v4M8 7v10M12 4v16M16 8v8M20 11v2" />
    </svg>
  );
}

function SavedIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="12" cy="12" r="11" fill="currentColor" />
      <path
        d="M7 12.5l3.2 3.2L17 9"
        fill="none"
        stroke="var(--surface)"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

/** One recording's name, length and kind, with whatever belongs on its right. */
function RecordingRow({
  item,
  nameId,
  children,
}: {
  item: ChosenRecording;
  /** The name's id, for buttons in `children` to point at. */
  nameId?: string;
  children?: React.ReactNode;
}) {
  const name = basename(item.path);
  const length = typeof item.durationS === "number" ? recordingLength(item.durationS) : null;
  return (
    <li className="queue-row" data-testid="queue-row">
      <WaveIcon />
      <div className="queue-file">
        <div className="queue-name" id={nameId} title={item.path}>
          {name}
        </div>
        <div className="queue-meta">
          {length && <span className="tabular">{length} · </span>}
          {recordingKind(item.path)}
        </div>
      </div>
      {children && <div className="queue-state">{children}</div>}
    </li>
  );
}

/** The recordings chosen together, before they are transcribed. */
export function ChosenRecordings({ recordings }: { recordings: ChosenRecording[] }) {
  return (
    <ul className="queue-list" aria-label="Chosen recordings">
      {recordings.map((r) => (
        <RecordingRow key={r.path} item={r} />
      ))}
    </ul>
  );
}

function QueueRowState({
  item,
  nameId,
  onOpen,
  onRetry,
}: {
  item: QueueItem;
  nameId: string;
  onOpen: () => void;
  onRetry: () => void;
}) {
  switch (item.status) {
    case "waiting":
      return <span className="queue-quiet">Waiting</span>;
    case "stopped":
      return <span className="queue-quiet">Not started</span>;
    case "running": {
      const fraction = item.progress?.fraction ?? 0;
      const eta = item.progress?.etaSeconds;
      return (
        <div className="queue-running">
          <span className="tabular">
            Transcribing {Math.round(fraction * 100)}%{eta !== undefined && ` · ${timeLeft(eta)}`}
          </span>
          <div className="queue-bar">
            <div style={{ width: `${fraction * 100}%` }} />
          </div>
        </div>
      );
    }
    case "saved":
      return (
        <>
          <span className="queue-saved">
            <SavedIcon />
            Saved
          </span>
          {item.note && <Chip tone="warning">No speakers</Chip>}
          <Button size="sm" onClick={onOpen} aria-describedby={nameId}>
            Open
          </Button>
        </>
      );
    case "failed":
      return (
        <>
          <span className="queue-failed">Couldn't transcribe: {item.error}</span>
          <Button size="sm" onClick={onRetry} aria-describedby={nameId}>
            Try again
          </Button>
        </>
      );
  }
}

/** The queue: each recording's state, and the whole run's. */
export function ImportQueue({
  items,
  stopping,
  onOpen,
  onRetry,
  onStop,
  onResume,
  onChooseOthers,
  onGoToTranscripts,
}: {
  items: QueueItem[];
  stopping: boolean;
  /** Open a saved transcript, with why it has no speakers if it was asked for them. */
  onOpen: (sessionId: string, note: string | null) => void;
  onRetry: (path: string) => void;
  onStop: () => void;
  onResume: () => void;
  onChooseOthers: () => void;
  onGoToTranscripts: () => void;
}) {
  const id = useId();
  const total = items.length;
  const saved = items.filter((item) => item.status === "saved").length;
  const failed = items.filter((item) => item.status === "failed").length;
  const busy = items.some(pending);
  const stopped = items.some((item) => item.status === "stopped");
  // Saved without the speakers asked for: for want of the pack (all alike), or
  // because labelling failed (each its own reason).
  const unlabelled = items.filter((item) => item.status === "saved" && item.note);
  const packMissing = unlabelled.filter((item) => item.speakerPackMissing).length;
  const labellingFailed = unlabelled.filter((item) => !item.speakerPackMissing);

  let heading = `Transcribing ${total} recordings`;
  if (!busy && stopped) heading = `Stopped: ${saved} saved, the rest not started`;
  else if (!busy && failed) heading = `Finished: ${saved} saved, ${failed} couldn't be transcribed`;
  else if (!busy) heading = `Finished: all ${saved} saved to Transcripts`;

  // Finished recordings, and how far the running one has got.
  const finished = saved + failed;
  const done =
    finished + (items.find((item) => item.status === "running")?.progress?.fraction ?? 0);

  return (
    <section className="import-card queue-card" data-testid="import-queue">
      <div className="queue-head" aria-live="polite">
        <h2>{heading}</h2>
        <span className="tabular">
          {finished} of {total} done
        </span>
      </div>
      <div className="queue-bar">
        <div style={{ width: `${total ? (done / total) * 100 : 0}%` }} />
      </div>
      {unlabelled.length > 0 && (
        <Banner variant="warning" role="status">
          {packMissing > 0 && (
            <span style={{ display: "block" }}>
              {`The speaker-detection pack isn't installed, so ${transcriptsHave(packMissing, busy)} no speakers. Add it on the Models page.`}
            </span>
          )}
          {labellingFailed.map((item) => (
            <span key={item.path} style={{ display: "block" }}>
              {`${basename(item.path)}: ${item.note}`}
            </span>
          ))}
        </Banner>
      )}
      <ul className="queue-list" aria-label="Recordings">
        {items.map((item, i) => (
          <RecordingRow key={item.path} item={item} nameId={`${id}-${i}`}>
            <QueueRowState
              item={item}
              nameId={`${id}-${i}`}
              onOpen={() => item.sessionId && onOpen(item.sessionId, item.note ?? null)}
              onRetry={() => onRetry(item.path)}
            />
          </RecordingRow>
        ))}
      </ul>
      <div className="queue-foot">
        <p>
          One at a time, so each gets the whole processor. Each is saved to Transcripts as soon
          as it's ready, and you can open it while the rest carry on.
        </p>
        {busy && !stopping && <Button onClick={onStop}>Stop after this one</Button>}
        {!busy && <Button onClick={onChooseOthers}>Choose other recordings</Button>}
        {!busy && stopped && <Button onClick={onResume}>Transcribe the rest</Button>}
        {!busy && !stopped && (
          <Button variant="primary" onClick={onGoToTranscripts}>
            Go to Transcripts
          </Button>
        )}
      </div>
    </section>
  );
}
