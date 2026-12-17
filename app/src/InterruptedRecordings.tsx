import { useState } from "react";
import type { Segment } from "@core/types";
import { mmss, recordingLabel } from "./format";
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
    `Its transcript is saved up to ${mmss(savedThroughSec ?? 0)}, and Folio transcribes the ` +
    `rest from the recording.${hasNotes ? " Your notes are saved too." : ""}`
  );
}

function durationLabel(sec: number): string {
  return sec < 60 ? `${Math.round(sec)} s` : `${Math.round(sec / 60)} min`;
}

interface Props {
  recordings: InterruptedRecording[];
  /** Recovery or deletion can't start now (e.g. a transcription is running). */
  busy: boolean;
  error: RecoveryError | null;
  onOpen: (recording: InterruptedRecording) => void;
  onContinue: (recording: InterruptedRecording) => void;
  onRecover: (recording: InterruptedRecording) => void;
  onDelete: (recording: InterruptedRecording) => void;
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
  onRecover,
  onDelete,
}: Props) {
  const [confirming, setConfirming] = useState<string | null>(null);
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
            {confirming === r.audioPath ? (
              <span className="interrupted-actions" role="group" aria-label="Confirm delete">
                <span>Delete this recording permanently?</span>
                <Button size="sm" onClick={() => setConfirming(null)}>
                  Keep
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={busy}
                  onClick={() => {
                    setConfirming(null);
                    onDelete(r);
                  }}
                >
                  Delete permanently
                </Button>
              </span>
            ) : (
              <span className="interrupted-actions">
                {hasSavedTranscript(r) ? (
                  <Button size="sm" variant="primary" disabled={busy} onClick={() => onOpen(r)}>
                    Open transcript
                  </Button>
                ) : (
                  <Button size="sm" variant="primary" disabled={busy} onClick={() => onRecover(r)}>
                    Recover transcript
                  </Button>
                )}
                {/* One added to a saved transcript is opened with it, which has
                    Record more and Delete itself. */}
                {hasSavedTranscript(r) && !r.sessionId && (
                  <Button size="sm" disabled={busy} onClick={() => onContinue(r)}>
                    Continue recording
                  </Button>
                )}
                {!r.sessionId && (
                  <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirming(r.audioPath)}>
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
