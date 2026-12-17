// Carrying on a recording: one Folio closed during, or one that already has a
// transcript. Shared by App, Record and the editor.

import { invoke } from "@tauri-apps/api/core";
import { appendRecording, loadTranscript } from "@core/editor";
import type { EditorSentence, EditorState } from "@core/editor";
import type { Segment, SpeakerId } from "@core/types";
import { clockTime, dayAndTime, mmss } from "./format";
import { withProgress } from "./progress";
import type { ProgressView } from "./progress";
import type { NewTranscript } from "./Record";

/** Something said, as the Record page lists it. */
export interface Line {
  start: number;
  text: string;
}

/** A point where a recording was picked up again. */
export interface Join {
  atSec: number;
  /** ISO-8601. */
  resumedAt: string;
}

/** What `stop_recording` and `open_interrupted_recording` return. */
export interface RecordedTranscript extends NewTranscript {
  joins?: Join[];
  /** How much of the recording the transcript covers, in seconds. */
  recordedSec?: number;
}

/** A recording about to be recorded on, at its end. */
export type Continuing = {
  audioPath: string;
  title: string;
  endsAtSec: number;
  lastLines: Line[];
  notes: string;
} & (
  | { /** Folio closed during it. */ kind: "interrupted" }
  | {
      /** More is being added to the saved transcript `sessionId`. */
      kind: "transcript";
      sessionId: string;
      /**
       * What it says, when it has speakers: the new part then gets speakers too,
       * and the transcript's carry over.
       */
      earlier?: EarlierTranscript;
    }
);

/** A transcript's speakers, as the backend needs them to label what is added to it. */
export interface EarlierTranscript {
  /** When each word was said, and by whom. */
  words: { start: number; end: number; speaker: SpeakerId }[];
  /** Speakers with a name of their own, even if no word is theirs any more. */
  named: SpeakerId[];
}

export function earlierTranscript(state: EditorState): EarlierTranscript {
  return {
    words: state.sentences.flatMap((s) =>
      s.words.map(({ start, end, speaker }) => ({ start, end, speaker })),
    ),
    named: Object.keys(state.renameMap),
  };
}

/**
 * Make a recording Folio closed during whole, to open it or carry on. Returns
 * the notes typed during it, or null when there were none.
 */
export async function recoverNotes(audioPath: string): Promise<string | null> {
  return (await invoke<{ notes: string | null }>("recover_recording", { audioPath })).notes;
}

/**
 * The transcript of a recording Folio closed during (`recoverNotes` comes
 * first). Only what wasn't saved yet is transcribed now.
 */
export function openInterrupted(
  audioPath: string,
  options: {
    model: string;
    diarize: boolean;
    numSpeakers?: number;
    earlier?: EarlierTranscript;
  },
  onProgress: (progress: ProgressView) => void,
): Promise<RecordedTranscript> {
  return withProgress(
    () => invoke<RecordedTranscript>("open_interrupted_recording", { audioPath, ...options }),
    onProgress,
  );
}

/** The last two things said. */
export function lastLines(state: EditorState): Line[] {
  return state.sentences
    .filter((s) => s.words.length > 0)
    .slice(-2)
    .map((s) => ({ start: s.words[0]!.start, text: s.words.map((w) => w.text).join(" ") }));
}

/**
 * The editor state for a recording that was picked up again, marked at each
 * place that happened. With `transcript`, what was recorded goes on its end;
 * without, Folio had closed at each of those places.
 */
export function continuedState(
  { transcript: { segments }, joins = [] }: RecordedTranscript,
  transcript?: EditorState,
): EditorState {
  // No segment crosses a join, but times are rounded: compare the middles.
  const between = (from: number, to: number): { segments: Segment[] } => ({
    segments: segments.filter((s) => {
      const middle = (s.start + s.end) / 2;
      return middle >= from && middle < to;
    }),
  });
  const before = between(-Infinity, joins[0]?.atSec ?? Infinity);
  return joins.reduce(
    (state, { atSec, resumedAt }, i) =>
      appendRecording(
        state,
        between(atSec, joins[i + 1]?.atSec ?? Infinity),
        resumedAt,
        transcript ? undefined : atSec,
      ),
    transcript ?? loadTranscript(before),
  );
}

/** What the line in a transcript says, where its recording was picked up again. */
export function joinLabel({ resumedAt, closedAtSec }: EditorSentence): string | null {
  if (resumedAt === undefined) return null;
  return closedAtSec === undefined
    ? `Recording continued · ${dayAndTime(resumedAt)}`
    : `Folio closed at ${mmss(closedAtSec)} · recording continued ${dayAndTime(resumedAt)}`;
}

/** The same line while still recording, when the day goes without saying. */
export function liveJoinLabel(kind: Continuing["kind"], { atSec, resumedAt }: Join): string {
  return kind === "transcript"
    ? `Recording continued · ${clockTime(resumedAt)}`
    : `Folio closed at ${mmss(atSec)} · continued ${clockTime(resumedAt)}`;
}
