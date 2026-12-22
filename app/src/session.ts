// Persisted-session types and builder (one JSON file per transcript, written by
// the Rust `save_session` command).

import type { EditorState } from "@core/editor";

/** A saved transcript session as stored on disk (one JSON file per session). */
export interface SessionJson {
  id: string;
  createdAt: string; // ISO-8601
  updatedAt: string; // ISO-8601
  audioPath: string; // original file path (referenced, not copied)
  audioFilename: string; // basename of audioPath, for display
  diarized: boolean;
  segments: number; // sentence count, for the library list
  editorState: EditorState;
  /** The user's private notes ("Your notes"). Absent in sessions saved before notes existed. */
  notes?: string;
  /**
   * When recording was last picked up again to add to this transcript (as the
   * backend gave it): that addition is in `editorState`, so a copy of it left
   * on disk is never added twice.
   */
  lastAddition?: string;
}

/** Library list-row metadata returned by the Rust `list_sessions` command. */
export interface SessionMeta {
  id: string;
  createdAt: string;
  updatedAt: string;
  audioFilename: string;
  diarized: boolean;
  segments: number;
  /** The player can load the recording. */
  audioAvailable: boolean;
  /** Something is at the saved path (it may still not be playable). */
  audioExists: boolean;
  /** Folio deleted the recording, as chosen in Models & settings. */
  audioDeleted?: boolean;
}

/** A saved transcript the Rust `search_sessions` command found words in. */
export interface SearchHit {
  id: string;
  /** Matches in the words said and the notes together, as Find counts them. */
  count: number;
  /** Of `count`, the matches in the notes. */
  notesCount: number;
  /** The first match, with words either side ("…" where cut). */
  first: {
    /** When it was said, in seconds; null when it's in the notes. */
    at: number | null;
    before: string;
    hit: string;
    after: string;
  };
}

/** What a transcript opened from a search should show: Find holding `text`. */
export interface FoundIn {
  text: string;
  /** Every match is in the notes, so open the notes. */
  notesOnly: boolean;
}

/** A new transcript's id. */
export function newId(): string {
  return (
    globalThis.crypto?.randomUUID?.() ??
    `s-${Date.now()}-${Math.floor(Math.random() * 1e9)}`
  );
}

/** Extract the filename from a path (handles both `/` and Windows `\` separators). */
export function basename(path: string): string {
  const lastSlash = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return lastSlash === -1 ? path : path.slice(lastSlash + 1);
}

/** Assemble a `SessionJson`; id and timestamps are caller-supplied to keep this deterministic. */
export function buildSession(input: {
  id: string;
  createdAt: string;
  updatedAt: string;
  audioPath: string;
  diarized: boolean;
  state: EditorState;
  notes: string;
  lastAddition?: string;
}): SessionJson {
  return {
    id: input.id,
    createdAt: input.createdAt,
    updatedAt: input.updatedAt,
    audioPath: input.audioPath,
    audioFilename: basename(input.audioPath),
    diarized: input.diarized,
    segments: input.state.sentences.length,
    editorState: input.state,
    notes: input.notes,
    ...(input.lastAddition ? { lastAddition: input.lastAddition } : {}),
  };
}
