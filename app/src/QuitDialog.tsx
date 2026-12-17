import { useEffect, useRef, useState } from "react";
import { mmss } from "./format";
import type { ProgressView } from "./progress";
import { Button } from "./ui";

interface Props {
  /** Asking whether to quit, or saving the transcript before quitting. */
  step: "asking" | "saving";
  /** How long Folio had recorded when it asked. */
  elapsedS: number;
  progress: ProgressView | null;
  onKeepRecording: () => void;
  onStopAndQuit: () => void;
  onQuitNow: () => void;
}

// Shown when someone quits Folio while it records. App makes everything behind
// it inert while it is open.
export default function QuitDialog({
  step,
  elapsedS,
  progress,
  onKeepRecording,
  onStopAndQuit,
  onQuitNow,
}: Props) {
  const asking = step === "asking";
  const boxRef = useRef<HTMLDivElement | null>(null);
  const keepRef = useRef<HTMLButtonElement | null>(null);
  // Read while rendering, before the page behind becomes inert and loses it.
  const [focusedBefore] = useState(() => document.activeElement);

  // The safe choice has the focus; while saving, the dialog itself, so a key
  // pressed twice doesn't quit early.
  useEffect(() => {
    (asking ? keepRef.current : boxRef.current)?.focus();
  }, [asking]);
  useEffect(
    () => () => {
      if (focusedBefore instanceof HTMLElement && focusedBefore.isConnected) focusedBefore.focus();
    },
    [focusedBefore],
  );

  return (
    <div className="quit-backdrop">
      <div
        className="quit-dialog"
        ref={boxRef}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="quit-title"
        aria-describedby="quit-detail"
        tabIndex={-1}
        onKeyDown={(e) => {
          if (asking && e.key === "Escape") onKeepRecording();
        }}
      >
        <h2 id="quit-title">{asking ? "Stop recording and quit?" : "Saving the transcript…"}</h2>
        <p id="quit-detail">
          {asking
            ? `Folio is recording (${mmss(elapsedS)}). If you stop now, Folio finishes the transcript and saves it to Transcripts before it closes.`
            : "Adding the last few seconds of speech. Folio closes when it's saved."}
        </p>
        {asking ? (
          <div className="quit-actions">
            <Button ref={keepRef} onClick={onKeepRecording}>
              Keep recording
            </Button>
            <Button variant="primary" onClick={onStopAndQuit}>
              Stop, save and quit
            </Button>
          </div>
        ) : (
          <>
            <progress
              value={progress?.fraction}
              max={1}
              aria-label="Saving progress"
              style={{ width: "100%", height: 8 }}
            />
            <div className="quit-actions">
              <Button variant="ghost" onClick={onQuitNow}>
                Quit now, finish next time
              </Button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
