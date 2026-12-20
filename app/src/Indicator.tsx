import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { emit, listen } from "@tauri-apps/api/event";
import { mmss } from "./format";
import { progressView } from "./progress";
import type { Progress } from "./progress";
import { Button } from "./ui";

// The tab on the right edge of the screen while Folio records and another app
// is in front. It runs in a small window of its own, which can only listen to
// events and send them (src-tauri/capabilities/indicator.json).

/** Mirrors the Rust `TabStatus` (`recording-status`). */
interface RecordingStatus {
  phase: "idle" | "recording" | "paused" | "finishing" | "saved";
  elapsedS: number;
  /** "Recording 17 Dec 15:10". */
  name: string;
}

const STATE_LABELS: Record<RecordingStatus["phase"], string> = {
  idle: "",
  recording: "Recording",
  paused: "Paused",
  finishing: "Finishing",
  saved: "Transcript saved",
};

/** What Folio's own window and menus send too; see src-tauri/src/anywhere/mod.rs. */
function send(command: "pause" | "resume" | "stop" | "open") {
  void emit("tray-command", command);
}

export default function Indicator() {
  const [status, setStatus] = useState<RecordingStatus | null>(null);
  const [level, setLevel] = useState(0);
  const [progress, setProgress] = useState(0);
  const [open, setOpen] = useState(false);
  const tabRef = useRef<HTMLDivElement | null>(null);
  const phase = status?.phase;

  useEffect(() => {
    const listening = Promise.all([
      listen<RecordingStatus>("recording-status", (e) => setStatus(e.payload)),
      listen<Progress>("transcribe-progress", (e) =>
        setProgress(progressView(e.payload, 0).fraction),
      ),
    ]);
    // Folio answers with the status, which may have changed while this loaded.
    void listening.then(() => emit("indicator-ready"));
    return () => void listening.then((offs) => offs.forEach((off) => off()));
  }, []);

  // The level shows only on the open controls of a recording. Listened to only
  // then: it comes many times a second.
  const metering = open && phase === "recording";
  useEffect(() => {
    if (!metering) return;
    const listening = listen<{ level: number }>("record-level", (e) => setLevel(e.payload.level));
    return () => {
      setLevel(0);
      void listening.then((off) => off());
    };
  }, [metering]);

  // Stopping shows what happens next: the transcript being saved, then where it
  // is. The next recording starts small again, in the same window, even when it
  // starts while that is still showing.
  const lastPhase = useRef(phase);
  useEffect(() => {
    const ended = lastPhase.current === "finishing" || lastPhase.current === "saved";
    lastPhase.current = phase;
    if (phase === "idle" || (phase === "recording" && ended)) setOpen(false);
    if (phase === "finishing") setProgress(0);
    // Open again for where it is, if it was made small while being saved.
    if (phase === "finishing" || phase === "saved") setOpen(true);
  }, [phase]);

  /** Show or hide the controls, keeping the keyboard on the button that does it. */
  function toggle(show: boolean) {
    flushSync(() => setOpen(show));
    tabRef.current?.querySelector("button")?.focus();
  }

  // The window is as big as what it shows, so it covers nothing else.
  const shown = phase !== undefined && phase !== "idle";
  useEffect(() => {
    const tab = tabRef.current;
    if (!tab) return;
    const observer = new ResizeObserver(() => {
      const { width, height } = tab.getBoundingClientRect();
      void emit("indicator-size", { width: Math.ceil(width), height: Math.ceil(height) });
    });
    observer.observe(tab);
    return () => observer.disconnect();
  }, [shown]);

  if (!status || !phase || phase === "idle") return null;

  const time = mmss(status.elapsedS);
  const dot = (
    <span
      className={phase === "recording" ? "recording-dot live" : "recording-dot"}
      aria-hidden="true"
    />
  );

  if (!open) {
    const doing = {
      recording: `recording ${time}`,
      paused: `paused at ${time}`,
      finishing: `finishing ${time}`,
      saved: "transcript saved",
    }[phase];
    const label = `Folio, ${doing}. Show controls`;
    return (
      <div className="indicator" ref={tabRef}>
        <button
          type="button"
          className="indicator-tab tabular"
          aria-label={label}
          onClick={() => toggle(true)}
        >
          {dot}
          {time}
        </button>
      </div>
    );
  }

  const live = phase === "recording" || phase === "paused";
  return (
    <div className="indicator" ref={tabRef}>
      <section className="indicator-panel" aria-label="Folio recording">
        <div className="indicator-head">
          {dot}
          <strong role="status">{STATE_LABELS[phase]}</strong>
          {phase !== "saved" && <span className="tabular">{time}</span>}
          <button
            type="button"
            className="indicator-hide"
            aria-label={phase === "saved" ? "Close" : "Hide controls"}
            onClick={() => (phase === "saved" ? void emit("indicator-done") : toggle(false))}
          >
            <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
              <path d="M4 2l4 4-4 4" fill="none" stroke="currentColor" strokeWidth="1.5" />
            </svg>
          </button>
        </div>
        {live && (
          <>
            <div className="indicator-bar" aria-hidden="true">
              <div style={{ width: `${phase === "recording" ? Math.round(level * 100) : 0}%` }} />
            </div>
            <div className="indicator-actions">
              <Button size="sm" onClick={() => send(phase === "paused" ? "resume" : "pause")}>
                {phase === "paused" ? "Resume" : "Pause"}
              </Button>
              <Button size="sm" variant="primary" onClick={() => send("stop")}>
                Stop
              </Button>
              <Button
                size="sm"
                onClick={() => {
                  send("open");
                  // Small again for when they go back to the other app.
                  setOpen(false);
                }}
              >
                Open Folio
              </Button>
            </div>
          </>
        )}
        {phase === "finishing" && (
          <>
            <span className="indicator-text">Saving the transcript…</span>
            <div
              className="indicator-bar saving"
              role="progressbar"
              aria-label="Saving the transcript"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(progress * 100)}
            >
              <div style={{ width: `${Math.round(progress * 100)}%` }} />
            </div>
          </>
        )}
        {phase === "saved" && (
          <>
            <span className="indicator-text">{status.name} is in Transcripts.</span>
            <div className="indicator-actions">
              <Button size="sm" variant="primary" onClick={() => send("open")}>
                Open transcript
              </Button>
              <Button size="sm" onClick={() => void emit("indicator-done")}>
                Done
              </Button>
            </div>
          </>
        )}
      </section>
    </div>
  );
}
