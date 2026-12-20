import type { EditorState } from "@core/editor";

/** Seconds as m:ss (negative clamps to 0:00). */
export function mmss(t: number): string {
  const s = Math.max(0, t);
  const m = Math.floor(s / 60);
  return `${m}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/**
 * A recording Folio made, as people know it: "Recording 2026-12-17 14-02-33" is
 * "Recording 17 Dec 14:02". Other names come back as they are.
 */
export function recordingLabel(name: string): string {
  const made = /^Recording \d{4}-(\d\d)-(\d\d) (\d\d)-(\d\d)-\d\d$/.exec(name);
  if (!made) return name;
  const [, month, day, hours, minutes] = made;
  return `Recording ${Number(day)} ${MONTHS[Number(month) - 1]} ${hours}:${minutes}`;
}

/** An ISO time on this computer's clock: "10:30". */
export function clockTime(iso: string): string {
  const at = new Date(iso);
  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
}

/** The day of an ISO time on this computer's clock: "17 Dec". */
export function dayMonth(iso: string): string {
  const at = new Date(iso);
  return `${at.getDate()} ${MONTHS[at.getMonth()]}`;
}

/** An ISO time on this computer's clock, with the day: "17 Dec, 10:30". */
export function dayAndTime(iso: string): string {
  const at = new Date(iso);
  return `${at.getDate()} ${MONTHS[at.getMonth()]}, ${clockTime(iso)}`;
}

/** A speaker's renamed label, or its positional id if not renamed. */
export function displayName(state: EditorState, id: string): string {
  return state.renameMap[id] ?? id;
}
