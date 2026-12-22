import { useEffect, useRef } from "react";
import type { Segment } from "@core/types";
import { mmss, recordingLabel } from "./format";
import { useInlineConfirm } from "./inlineConfirm";
import { Banner, Button } from "./ui";

// Mirrors the Rust `InterruptedRecording` returned by `list_interrupted_recordings`.
export interface InterruptedRecording {
  audioPath: string;
  name: string;
  durationSec: number;
  hasNotes: boolean;
  /**
   * How far the transcript made while recording was saved. Null when only the
   * audio was: the recording has to be transcribed again.
   */
  savedThroughSec?: number | null;
  /** The end of that transcript. */
  lastSegments?: Segment[];
  /** The saved transcript it was being added to when Folio closed. */
  sessionId?: string | null;
}

/** Whether its transcript was saved as it was made, so it can be opened or carried on. */
export function hasSavedTranscript(recording: InterruptedRecording): boolean {
  return recording.savedThroughSec != null;
}

/** Why recovering or deleting one recording failed. */
export interface RecoveryError {
  audioPath: string;
  message: string;
}

export const RECOVERED_NOTE =
  "Recovered from a recording that had no transcript. The last moment of audio may be missing.";

/**
 * Text trails the sound by up to half a minute (a piece is about 15 s, and the
 * one before it may still be being transcribed). Past that, say so.
 */
const TRAILING_TEXT_S = 30;

/** How much of a recording's transcript was saved, and its notes. */
function savedLabel({ durationSec, savedThroughSec, hasNotes }: InterruptedRecording): string {
  if (durationSec - (savedThroughSec ?? 0) <= TRAILING_TEXT_S) {
    return `Its transcript ${hasNotes ? "and your notes are" : "is"} saved up to there.`;
  }
  return (
    `Its transcript is saved up to ${mmss(savedThroughSec ?? 0)}. When you open it, Folio ` +
    `transcribes the rest from the recording.${hasNotes ? " Your notes are saved too." : ""}`
  );
}

/** With a no-break space, so "2 min" never splits across two lines. */
function durationLabel(sec: number): string {
  return sec < 60 ? `${Math.round(sec)}\u00a0s` : `${Math.round(sec / 60)}\u00a0min`;
}

interface Props {
  recordings: InterruptedRecording[];
  /** Recovery or deletion can't start now (e.g. a transcription is running). */
  busy: boolean;
  error: RecoveryError | null;
  /** Open its transcript, transcribing what wasn't saved: all of it, if need be. */
  onOpen: (recording: InterruptedRecording) => void;
  onContinue: (recording: InterruptedRecording) => void;
  onDelete: (recording: InterruptedRecording) => void;
  /** The last notice went, with the focus in it: the page puts the focus on its heading. */
  onNoneLeft: () => void;
}

// One notice per recording left without a transcript (the app closed or
// crashed while it was recording). Its transcript was usually saved as it was
// made, so it can be opened or carried on at once; if not, Folio offers to
// transcribe it.
export default function InterruptedRecordings({
  recordings,
  busy,
  error,
  onOpen,
  onContinue,
  onDelete,
  onNoneLeft,
}: Props) {
  const confirm = useInlineConfirm();
  // Each notice's first button, where the focus goes when the notice before it goes.
  const firstButtons = useRef(new Map<string, HTMLButtonElement>());
  const shown = useRef(recordings);
  // The notice to put the focus in ("" for the page heading), once its buttons work again.
  const focusNext = useRef<string | null>(null);

  useEffect(() => {
    const before = shown.current;
    shown.current = recordings;
    const gone = before.findIndex((r) => !recordings.some((x) => x.audioPath === r.audioPath));
    // Only when the focus went with the notice: elsewhere it stays where it is.
    const lost = !document.activeElement || document.activeElement === document.body;
    if (gone >= 0 && lost) {
      focusNext.current = (recordings[gone] ?? recordings[gone - 1])?.audioPath ?? "";
    }
    if (focusNext.current === null || busy) return;
    const next = focusNext.current;
    focusNext.current = null;
    if (next) firstButtons.current.get(next)?.focus();
    else onNoneLeft();
  }, [recordings, busy]);

  return (
    <>
      {recordings.map((r) => (
        <Banner
          key={r.audioPath}
          variant="warning"
          data-testid="interrupted-recording"
          style={{ marginBottom: "var(--space-4)" }}
        >
          <span className="interrupted-recording">
            <span>
              {hasSavedTranscript(r) ? (
                <>
                  <strong>{recordingLabel(r.name)}</strong> stopped at {mmss(r.durationSec)} when
                  Folio closed. {savedLabel(r)}
                </>
              ) : (
                <>
                  <strong>{r.name}</strong> ({durationLabel(r.durationSec)}
                  {r.hasNotes ? ", with notes" : ""}) has no transcript. Folio may have
                  closed while it was recording.
                </>
              )}
              {error?.audioPath === r.audioPath && (
                <span className="interrupted-error" role="alert">
                  {error.message}
                </span>
              )}
            </span>
            {confirm.confirming === r.audioPath ? (
              <span key="confirm" className="interrupted-actions" role="group" aria-label="Confirm delete">
                <span>Delete this recording permanently?</span>
                <Button size="sm" ref={confirm.keepRef} onClick={confirm.keep}>
                  Keep
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={busy}
                  onClick={() => {
                    confirm.close();
                    onDelete(r);
                  }}
                >
                  Delete permanently
                </Button>
              </span>
            ) : (
              <span key="actions" className="interrupted-actions">
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy}
                  ref={(el) => {
                    if (el) firstButtons.current.set(r.audioPath, el);
                    else firstButtons.current.delete(r.audioPath);
                  }}
                  onClick={() => onOpen(r)}
                >
                  {hasSavedTranscript(r) ? "Open transcript" : "Recover transcript"}
                </Button>
                {/* One added to a saved transcript is opened with it, which has
                    Record more and Delete itself. */}
                {hasSavedTranscript(r) && !r.sessionId && (
                  <Button size="sm" disabled={busy} onClick={() => onContinue(r)}>
                    Continue recording
                  </Button>
                )}
                {!r.sessionId && (
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    ref={confirm.triggerRef(r.audioPath)}
                    onClick={() => confirm.ask(r.audioPath)}
                  >
                    Delete
                  </Button>
                )}
              </span>
            )}
          </span>
        </Banner>
      ))}
    </>
  );
}
