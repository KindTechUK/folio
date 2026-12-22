import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "./ui";

const NEVER = "never";
const PERIODS = [
  { days: 7, words: "7 days" },
  { days: 30, words: "30 days" },
  { days: 90, words: "90 days" },
  { days: 365, words: "1 year" },
];

function periodWords(days: number): string {
  return PERIODS.find((p) => p.days === days)?.words ?? `${days} days`;
}

function recordings(n: number): string {
  return n === 1 ? "1 recording" : `${n} recordings`;
}

/**
 * "Deleting recordings" on Models & settings: how old Folio's own recordings
 * may get before their audio is deleted. Choosing a limit that already covers
 * some recordings asks first; the backend then deletes them at once.
 */
export default function DeletingRecordings({
  keep,
  onDeleted,
}: {
  /** The transcript open in the editor: its recording is never deleted. */
  keep: string | null;
  /** Some recordings were deleted, so the Transcripts list has changed. */
  onDeleted: () => void;
}) {
  const [days, setDays] = useState<number | null>(null);
  // The limit just chosen, while the recordings already past it are counted.
  const [counting, setCounting] = useState<number | null>(null);
  const lastChoice = useRef(0);
  // Asking whether to delete the recordings already past `days`.
  const [asking, setAsking] = useState<{ days: number; count: number } | null>(null);
  // How many the last change deleted; null when nothing was changed here.
  const [deletedNow, setDeletedNow] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  // Why the saved setting couldn't be read, shown quietly as the page opens.
  const [readError, setReadError] = useState<string | null>(null);
  // Why a change failed: announced, since the person just made it.
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    void (async () => {
      try {
        const saved = await invoke<number | null>("get_recording_cleanup");
        if (current) setDays(typeof saved === "number" ? saved : null);
      } catch (e) {
        if (current) setReadError(`Couldn't read this setting. Details: ${String(e)}`);
      }
    })();
    return () => {
      current = false;
    };
  }, []);

  async function save(next: number | null) {
    setBusy(true);
    setError(null);
    try {
      const deleted = await invoke<number>("set_recording_cleanup", { days: next, keep });
      setDays(next);
      setDeletedNow(deleted);
      if (deleted > 0) onDeleted();
    } catch (e) {
      // The limit is saved before the older recordings are deleted, so it may
      // have been saved even though deleting failed: show what's saved.
      const saved = await invoke<number | null>("get_recording_cleanup").catch(() => undefined);
      if (saved === next) {
        setDays(next);
        setDeletedNow(null);
        setError(
          `Saved, but Folio couldn't delete the older recordings just now. It tries again when it next starts. Details: ${String(e)}`,
        );
      } else {
        setError(`Couldn't save this setting. Details: ${String(e)}`);
      }
    } finally {
      setAsking(null);
      setBusy(false);
    }
  }

  async function choose(value: string) {
    // The list isn't disabled while a choice is saved, which would lose the
    // keyboard's place: it just doesn't take another until then.
    if (busy) return;
    // A count answered after another choice must not save the one before it.
    const choice = ++lastChoice.current;
    const next = value === NEVER ? null : Number(value);
    setError(null);
    setCounting(next);
    if (next !== null) {
      let count: number;
      try {
        count = await invoke<number>("count_old_recordings", { days: next, keep });
      } catch (e) {
        if (choice !== lastChoice.current) return;
        setCounting(null);
        setError(`Couldn't check which recordings are older. Details: ${String(e)}`);
        return;
      }
      if (choice !== lastChoice.current) return;
      if (count > 0) {
        setCounting(null);
        setAsking({ days: next, count });
        return;
      }
    }
    await save(next);
    setCounting(null);
  }

  const shown = asking?.days ?? counting ?? days;
  const status =
    days === null
      ? "Off. Recordings are kept until you delete them."
      : `On. Recordings older than ${periodWords(days)} are deleted when Folio starts, and once a day while it runs.` +
        (deletedNow === null
          ? ""
          : deletedNow === 0
            ? " None needed deleting yet."
            : ` ${recordings(deletedNow)} deleted just now.`);

  return (
    <section className="model-card" aria-labelledby="deleting-recordings-title">
      <h2 id="deleting-recordings-title">Deleting recordings</h2>
      <p className="model-card-text">
        Folio can delete the audio of recordings made in Folio once they're old enough. Their
        transcripts and your notes stay. Files you imported are never deleted automatically: they
        stay where they are.
      </p>
      <div className="cleanup-row">
        <label htmlFor="delete-recordings">Delete recordings</label>
        <select
          id="delete-recordings"
          value={shown === null ? NEVER : String(shown)}
          onChange={(e) => void choose(e.target.value)}
        >
          <option value={NEVER}>Never (keep them)</option>
          {PERIODS.map((p) => (
            <option key={p.days} value={String(p.days)}>
              Older than {p.words}
            </option>
          ))}
          {shown !== null && !PERIODS.some((p) => p.days === shown) && (
            <option value={String(shown)}>Older than {periodWords(shown)}</option>
          )}
        </select>
      </div>
      <p className={days === null ? "cleanup-status" : "cleanup-status on"} role="status">
        {status}
      </p>
      {readError && <p className="cleanup-error">{readError}</p>}
      {error && (
        <p className="cleanup-error" role="alert">
          {error}
        </p>
      )}
      <div className="cleanup-notes">
        <span>
          Age counts from the last time you recorded into it. A recording isn't deleted while it's
          being recorded, transcribed or played.
        </span>
        <span>
          In Transcripts, its Audio shows <span className="chip chip--neutral">Deleted</span>, and
          the editor says when it was deleted, in place of the player.
        </span>
      </div>
      {asking && (
        <ConfirmDelete
          count={asking.count}
          olderThan={periodWords(asking.days)}
          busy={busy}
          onCancel={() => setAsking(null)}
          onConfirm={() => void save(asking.days)}
        />
      )}
    </section>
  );
}

/** Asks before recordings are deleted. The rest of Folio is inert while it's open. */
function ConfirmDelete({
  count,
  olderThan,
  busy,
  onCancel,
  onConfirm,
}: {
  count: number;
  olderThan: string;
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  // Read while rendering, before the page behind becomes inert and loses it.
  const [focusedBefore] = useState(() => document.activeElement);

  // The safe choice has the focus.
  useEffect(() => {
    const page = document.getElementById("root");
    page?.setAttribute("inert", "");
    cancelRef.current?.focus();
    return () => {
      page?.removeAttribute("inert");
      if (focusedBefore instanceof HTMLElement && focusedBefore.isConnected) focusedBefore.focus();
    };
  }, [focusedBefore]);

  return createPortal(
    <div className="quit-backdrop">
      <div
        className="quit-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-delete-title"
        aria-describedby="confirm-delete-detail"
        onKeyDown={(e) => {
          if (e.key === "Escape" && !busy) onCancel();
        }}
      >
        <h2 id="confirm-delete-title">Delete {recordings(count)} now?</h2>
        <div id="confirm-delete-detail" className="confirm-detail">
          <p>
            {recordings(count)} made in Folio {count === 1 ? "is" : "are"} older than {olderThan}.
          </p>
          <p>
            {count === 1
              ? "Its transcript and your notes stay, but you won't be able to play it or record more into it."
              : "Their transcripts and your notes stay, but you won't be able to play them or record more into them."}{" "}
            This can't be undone.
          </p>
        </div>
        <div className="quit-actions">
          <Button ref={cancelRef} onClick={onCancel} disabled={busy}>
            Cancel
          </Button>
          <Button variant="danger" onClick={onConfirm} disabled={busy}>
            Delete {recordings(count)}
          </Button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
