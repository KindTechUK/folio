/**
 * Review-editor view: renders an EditorState and dispatches every edit through
 * the core reducer (core/src/editor.ts).
 */

import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import type { JSX, KeyboardEvent as ReactKeyboardEvent } from "react";
import {
  editParagraph,
  joinSentences,
  splitSentence,
  splitParagraph,
  renameSpeaker,
  reassignSentenceSpeaker,
  groupParagraphs,
  replaceAll,
  countMatches,
  countReplacements,
  sentenceText,
  tokenize,
} from "@core/editor";
import type { EditorState, EditorSentence } from "@core/editor";
import { UNKNOWN_SPEAKER } from "@core/types";
import { activeWordIndex, flatWords } from "./highlight";
import {
  draftDisclaimer,
  exportJSONWithDisclaimer,
  exportTextWithDisclaimer,
} from "./draft";
import { saveDocx } from "./docx";
import { joinLabel } from "./continued";
import { displayName, mmss } from "./format";
import { menuItems, menuKeyDown } from "./menuKeys";
import { Banner, Button } from "./ui";
import { Toolbar, ToolbarGroup } from "./ui/Toolbar";

const SPEEDS = [0.75, 1, 1.25, 1.5, 2] as const;

// VoiceOver drops a polite announcement that comes in the same moment as a
// focus move: it reads the newly focused cell instead. Said this much later, it
// is read once that cell has been. Checked with VoiceOver on macOS: 250 ms was
// enough after a save, but not after a split, a join or a change of speaker.
const ANNOUNCE_AFTER_FOCUS_MS = 900;

/**
 * Why a transcript's recording can't be played, known before trying to load it.
 * `missing`: nothing is at the saved path any more. `notApproved`: the file is
 * there, but an earlier version of Folio saved it without approving it for
 * playback. Both are fixed by finding the file again. `deleted`: it's gone for good.
 */
export type AudioProblem =
  | { kind: "missing" | "notApproved"; path: string }
  /** `deletedAt`: when Folio deleted it, as set in Models & settings (RFC 3339). */
  | { kind: "deleted"; deletedAt: string };

/** What the player says in place of its controls when it can't play. */
interface PlaybackProblem {
  title: string;
  detail: string;
  action: "find" | "show" | null;
}

/** A saved path as people know it: without Windows' `\\?\` prefix. */
function shownPath(path: string): string {
  if (path.startsWith("\\\\?\\UNC\\")) return `\\\\${path.slice(8)}`;
  return path.startsWith("\\\\?\\") ? path.slice(4) : path;
}

function knownProblem(problem: AudioProblem): PlaybackProblem {
  if (problem.kind === "deleted") {
    const day = new Date(problem.deletedAt).toLocaleDateString(undefined, {
      day: "numeric",
      month: "short",
      year: "numeric",
    });
    return {
      title: "This recording was deleted",
      detail: `Folio deleted it on ${day}, as set in Models & settings.`,
      action: null,
    };
  }
  const path = shownPath(problem.path);
  return {
    title: "Can't play this recording",
    detail:
      problem.kind === "missing"
        ? `It isn't at ${path} any more. It may have been moved or deleted.`
        : `An earlier version of Folio saved it at ${path}. Find the file once to play it here.`,
    action: "find",
  };
}

/** A plain reason the player gave up on a file that is there, from its `MediaError` code. */
function failureReason(code: number | undefined): string {
  switch (code) {
    case 2: // MEDIA_ERR_NETWORK: reading the file failed part way.
      return "The file is there, but it couldn't be read. It may be open in another app, or still downloading.";
    case 4: // MEDIA_ERR_SRC_NOT_SUPPORTED
      return "The file is there, but Folio can't play this kind of file.";
    default: // MEDIA_ERR_DECODE, or no detail
      return "The file is there, but its sound couldn't be read. It may be damaged.";
  }
}

/** Folio's play and pause glyphs. */
function PlayIcon({ playing }: { playing: boolean }) {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="currentColor">
      {playing ? (
        <>
          <rect x="6" y="5" width="4" height="14" rx="1" />
          <rect x="14" y="5" width="4" height="14" rx="1" />
        </>
      ) : (
        <path d="M8 5.5v13a1 1 0 0 0 1.5.86l10.5-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z" />
      )}
    </svg>
  );
}

/**
 * Speaker colours, in speaker order. Each carries white text at 5:1 or better,
 * and each differs from the ones before it in lightness or between blue and
 * yellow, so they stay apart for colour-blind eyes too (the closest of the
 * first three is ΔE 16 in the worst of four kinds of vision).
 */
const SPEAKER_COLOURS = ["#2B5C9E", "#8A6300", "#881848", "#504810", "#C04060", "#804870"];

/**
 * A speaker's colour, from the number in its positional id (SPEAKER_00 is the
 * first), so renaming or reassigning never changes it. None for an unknown
 * speaker, whose chip is outlined instead.
 */
function speakerColour(id: string): string | null {
  if (id === UNKNOWN_SPEAKER) return null;
  const i = Number(/(\d+)$/.exec(id)?.[1] ?? 0);
  return SPEAKER_COLOURS[i % SPEAKER_COLOURS.length]!;
}

/** Who a sentence is shown under (positional id): its first word's speaker. */
function speakerOf(sentence: EditorSentence): string {
  return sentence.words[0]?.speaker ?? UNKNOWN_SPEAKER;
}

/** The words of a grid row. */
function rowWords(row: EditorSentence[]): string[] {
  return row.flatMap((s) => s.words.map((w) => w.text));
}

/** One cell of the transcript grid. */
interface GridCell {
  row: number;
  col: number;
}

/** A cell from its `data-cell`, "row:col". */
function parseCell(key: string): GridCell {
  const [row, col] = key.split(":").map(Number) as [number, number];
  return { row, col };
}

function download(content: string, name: string, type: string): void {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([content], { type }));
  a.download = name;
  a.click();
  URL.revokeObjectURL(a.href);
}

export interface EditorProps {
  state: EditorState;
  setState: (next: EditorState) => void;
  /** Audio source URL (use `convertFileSrc(path)` in the Tauri app). */
  audioSrc?: string;
  /** Why the recording can't be played, when that is known before loading it. */
  audioProblem?: AudioProblem | null;
  /** "Find the file…": choose the recording again (for `audioProblem`). */
  onFindRecording?: () => void;
  /** "Show in folder": for a recording that is there but won't load. */
  onShowRecording?: () => void;
  /** The player gave up on `audioSrc`: the recording may have gone since it loaded. */
  onPlaybackFailed?: () => void;
  /**
   * Whether the transcript was produced with speaker diarization. When `false`
   * (the default — paragraph QA mode) the grid has one row per pause-based
   * paragraph and no speakers; when `true`, one row per sentence, with a speaker
   * menu. Karaoke highlight + double-click edit work in both.
   */
  diarized?: boolean;
  /** App-owned edit history. Optional so the Editor can render without it. */
  onUndo?: () => void;
  onRedo?: () => void;
  canUndo?: boolean;
  canRedo?: boolean;
  /**
   * Open Find holding these words, and focus the first row with them: the
   * transcript was opened from a search.
   */
  openFind?: string | null;
  /**
   * `openFind` was done. The request is for one opening, so drop it: the
   * editor mounts again for the next transcript, and must not repeat it there.
   */
  onFindOpened?: () => void;
  /**
   * Find & replace's "Also fix in future transcripts": save the pair as a
   * vocabulary fix. Rejects with why it wasn't saved. Without it, the box
   * isn't shown.
   */
  onAddFix?: (heard: string, written: string) => Promise<void>;
  /** Take back a fix `onAddFix` saved. Rejects with why it couldn't. */
  onRemoveFix?: (heard: string) => Promise<void>;
  /** Show the Vocabulary page. */
  onOpenVocabulary?: () => void;
}

/** What the last Replace all did, and what became of its vocabulary fix. */
type Replaced = {
  count: number;
  fix?: {
    heard: string;
    written: string;
    outcome: "added" | "removed" | "refused";
    error?: string;
  };
};

function ReplacedNote({ replaced }: { replaced: Replaced }) {
  const { count, fix } = replaced;
  if (!fix) return <span>Replaced {count} in this transcript.</span>;
  if (fix.outcome === "added")
    return (
      <span>
        Replaced {count}. Added “{fix.heard} → {fix.written}” to your vocabulary.
      </span>
    );
  if (fix.outcome === "removed")
    return <span>Removed from your vocabulary. This transcript keeps “{fix.written}”.</span>;
  return (
    <span>
      Replaced {count}. {fix.error}
    </span>
  );
}

export default function Editor({
  state,
  setState,
  audioSrc,
  audioProblem = null,
  onFindRecording,
  onShowRecording,
  onPlaybackFailed,
  diarized = false,
  onUndo,
  onRedo,
  canUndo = false,
  canRedo = false,
  openFind = null,
  onFindOpened,
  onAddFix,
  onRemoveFix,
  onOpenVocabulary,
}: EditorProps) {
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const [activeIdx, setActiveIdx] = useState(-1);
  const [cur, setCur] = useState(0);
  const [dur, setDur] = useState(0);
  const [speed, setSpeed] = useState(1);
  const [playing, setPlaying] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  // The grid's one Tab stop, and whether focus is in the grid.
  const [tabStop, setTabStop] = useState<GridCell>({ row: 0, col: diarized ? 2 : 1 });
  const [gridFocused, setGridFocused] = useState(false);
  // What the screen reader is told after an edit (a polite live region).
  const [announcement, setAnnouncement] = useState("");
  // Changes not yet said, each with the state it was made from.
  const unsaid = useRef<{ text: string; from: EditorState }[]>([]);
  const announceTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(announceTimer.current), []);
  // An undo back to the state a change was made from takes back the change, so
  // it (and any made after it) isn't news any more.
  useEffect(() => {
    const i = unsaid.current.findIndex((c) => c.from === state);
    if (i >= 0) unsaid.current.splice(i);
  }, [state]);
  const grid = useRef<HTMLDivElement | null>(null);
  // A cell to focus once the next render is on screen (after an edit changes
  // the rows), or `kept` if that is still there.
  const focusWanted = useRef<(GridCell & { kept?: HTMLElement | null }) | null>(null);
  // With speaker labels: the row whose speaker menu is open, and the row
  // showing the rename box.
  const [menuRow, setMenuRow] = useState<number | null>(null);
  const [renamingRow, setRenamingRow] = useState<number | null>(null);
  const [findOpen, setFindOpen] = useState(false);
  const [findText, setFindText] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [findCase, setFindCase] = useState(false);
  const [findWhole, setFindWhole] = useState(false);
  const [alsoFix, setAlsoFix] = useState(false);
  const [replaced, setReplaced] = useState<Replaced | null>(null);
  const alsoFixBox = useRef<HTMLInputElement | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const exportButton = useRef<HTMLButtonElement | null>(null);
  const exportMenu = useRef<HTMLDivElement | null>(null);
  const [follow, setFollow] = useState(true);
  // The source the player gave up on, and why. Tied to the source so a new one
  // (after "Find the file…") gets a fresh try.
  const [failure, setFailure] = useState<{ src: string; reason: string } | null>(null);
  // A word was clicked while playback is unavailable.
  const [wordNote, setWordNote] = useState(false);

  const problem: PlaybackProblem | null = audioProblem
    ? knownProblem(audioProblem)
    : audioSrc && failure?.src === audioSrc
      ? { title: "Folio couldn't play this file", detail: failure.reason, action: "show" }
      : null;
  const unavailable = problem !== null;

  useEffect(() => {
    if (!unavailable) setWordNote(false);
  }, [unavailable]);

  // A known problem takes over from the player's own failure, so once it is
  // fixed the recording gets a fresh try, even at the same path.
  useEffect(() => {
    if (audioProblem) setFailure(null);
  }, [audioProblem]);

  function fail(src: string, code: number | undefined): void {
    setFailure({ src, reason: failureReason(code) });
    onPlaybackFailed?.();
  }

  // Everyone the speaker menu offers, renamed or not.
  const speakers = useMemo(
    () => Array.from(new Set([...Object.keys(state.renameMap), ...state.sentences.map(speakerOf)])),
    [state],
  );
  const starts = useMemo(() => flatWords(state).map((w) => w.start), [state]);
  // Each sentence's first word, as an index into `starts`.
  const sentenceStarts = useMemo(() => {
    const out = new Map<string, number>();
    let n = 0;
    for (const s of state.sentences) {
      out.set(s.id, n);
      n += s.words.length;
    }
    return out;
  }, [state]);

  // The grid's rows: paragraphs, or with speaker labels one sentence each.
  // Columns: time, text, Join; or time, speaker, text.
  const rows = useMemo(
    () => (diarized ? state.sentences.map((s) => [s]) : groupParagraphs(state.sentences)),
    [diarized, state],
  );
  const noun = diarized ? "sentence" : "paragraph";
  const rowStarts = rows.map((r) => sentenceStarts.get(r[0]!.id) ?? 0);
  const lastRow = rows.length - 1;
  /** Whether each row starts a turn: a new speaker, or recording picked up again. */
  const turnStarts = useMemo(
    () =>
      rows.map(
        (run, row) =>
          row === 0 ||
          run[0]!.resumedAt !== undefined ||
          speakerOf(rows[row - 1]![0]!) !== speakerOf(run[0]!),
      ),
    [rows],
  );
  const textCol = diarized ? 2 : 1;
  /** Whether a paragraph can be joined with the next: not across where recording was picked up again. */
  const canJoin = (row: number): boolean =>
    row < lastRow && rows[row + 1]![0]!.resumedAt === undefined;
  const maxCol = (row: number): number => (diarized || canJoin(row) ? 2 : 1);

  /** The nearest cell there is: rows can go, and not every paragraph has a Join. */
  function clampCell({ row, col }: GridCell): GridCell {
    const r = Math.max(0, Math.min(row, lastRow));
    return { row: r, col: Math.max(0, Math.min(col, maxCol(r))) };
  }

  /** A cell's focus target, if it is on screen. */
  function cellEl({ row, col }: GridCell): HTMLElement | null {
    return grid.current?.querySelector<HTMLElement>(`[data-cell="${row}:${col}"]`) ?? null;
  }

  // While focus is outside the grid and the recording plays, the Tab stop is
  // the text being played, so Tab lands there. The same search that finds the
  // word at a time finds the row at a word.
  const stop: GridCell =
    playing && !gridFocused && activeIdx >= 0
      ? { row: activeWordIndex(rowStarts, activeIdx), col: textCol }
      : clampCell(tabStop);

  // Opened from a search: Find holds the words, and the first row with them
  // takes focus, which brings it on screen.
  useEffect(() => {
    if (!openFind) return;
    setFindOpen(true);
    setFindText(openFind);
    const words = openFind.toLowerCase();
    const row = rows.findIndex((r) =>
      r.some((s) => sentenceText(s).toLowerCase().includes(words)),
    );
    if (row >= 0) {
      setTabStop({ row, col: textCol });
      focusWanted.current = { row, col: textCol };
    }
    onFindOpened?.();
    // Only a new request: not every edit to the transcript.
  }, [openFind]);

  // Focus a cell an edit asked for, once its row is on screen.
  useEffect(() => {
    const want = focusWanted.current;
    if (want === null || lastRow < 0) return;
    focusWanted.current = null;
    const cell = want.kept?.isConnected ? want.kept : cellEl(clampCell(want));
    if (cell !== document.activeElement) cell?.focus();
  });

  // Live counts without building the replaced state; the real replace runs on
  // "Replace all". It never empties a sentence, so it can replace fewer than are found.
  const findOpts = useMemo(
    () => ({ caseSensitive: findCase, wholeWord: findWhole }),
    [findCase, findWhole],
  );
  const findCount = useMemo(
    () => countMatches(state, findText, findOpts),
    [state, findText, findOpts],
  );
  const replaceCount = useMemo(
    () => countReplacements(state, findText, replaceText, findOpts),
    [state, findText, replaceText, findOpts],
  );
  const heard = findText.trim();
  const written = replaceText.trim();
  const filled = heard !== "" && written !== "";
  // A vocabulary fix matches whole words and ignores capitals, so it's only
  // saved from a search that matches the same way.
  const canAddFix = filled && findWhole && !findCase;
  // Whenever the pair can't be saved, the box is unticked for real, so it
  // never ticks itself again for the next pair.
  if (alsoFix && !canAddFix) setAlsoFix(false);
  const alsoFixHint = !filled
    ? "Adds the pair to your vocabulary, so new transcripts get it right. They match whole words and ignore capitals."
    : !canAddFix
      ? `New transcripts match whole words and ignore capitals, so to save this pair, ${[
          !findWhole && "turn on Whole word",
          findCase && "turn off Match case",
        ]
          .filter(Boolean)
          .join(" and ")}.`
      : alsoFix
        ? `From now on, Folio will write “${written}” wherever it hears “${heard}” as a whole word, in any capitals. Transcripts you already have don’t change.`
        : `Adds “${heard} → ${written}” to your vocabulary, so new transcripts get it right. They match whole words and ignore capitals.`;

  // Replace all; with the box ticked, the pair is also saved as a vocabulary
  // fix. The box is unticked after every Replace all too, so it never carries
  // on to the next pair unseen.
  async function replaceEverywhere() {
    const { state: next, count } = replaceAll(state, findText, replaceText, findOpts);
    setState(next);
    const saving = alsoFix && onAddFix;
    setAlsoFix(false);
    if (!saving) {
      setReplaced({ count });
      return;
    }
    try {
      await onAddFix(heard, written);
      setReplaced({ count, fix: { heard, written, outcome: "added" } });
    } catch (e) {
      setReplaced({ count, fix: { heard, written, outcome: "refused", error: String(e) } });
    }
  }

  async function takeBackFix() {
    const fix = replaced?.fix;
    if (!fix || !onRemoveFix) return;
    try {
      await onRemoveFix(fix.heard);
      setReplaced({ ...replaced, fix: { ...fix, outcome: "removed" } });
    } catch (e) {
      setReplaced({ ...replaced, fix: { ...fix, outcome: "refused", error: String(e) } });
    }
    alsoFixBox.current?.focus();
  }

  // rAF playback-highlight loop; the highlight is frozen while a sentence is being edited.
  useEffect(() => {
    let raf = 0;
    const loop = () => {
      const a = audioRef.current;
      if (a) {
        const t = a.currentTime;
        setCur(t);
        if (editingId === null) {
          const idx = activeWordIndex(starts, t);
          setActiveIdx((prev) => (prev === idx ? prev : idx));
        }
      }
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  }, [starts, editingId]);

  // Auto-follow: block:"nearest" only — smooth scroll lags at high playback speed.
  useEffect(() => {
    if (playing && follow && activeIdx >= 0) {
      document
        .querySelector(`[data-flat-index="${activeIdx}"]`)
        ?.scrollIntoView({ block: "nearest" });
    }
  }, [activeIdx, playing, follow]);

  // Global shortcuts: Cmd/Ctrl-Z undo, Cmd/Ctrl-Shift-Z or Ctrl-Y redo, Space
  // play/pause. Ignored while editing or when a text field is focused (native
  // editing wins); Space is also ignored on a focused BUTTON so keyboard
  // activation still works.
  useEffect(() => {
    function isTextTarget(el: Element | null, includeButton: boolean): boolean {
      if (!el) return false;
      const tag = el.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
      if (includeButton && tag === "BUTTON") return true;
      if ((el as HTMLElement).isContentEditable) return true;
      return false;
    }
    function onKeyDown(e: KeyboardEvent): void {
      if (editingId !== null) return;
      const active = document.activeElement;
      const meta = e.metaKey || e.ctrlKey;
      const key = e.key.toLowerCase();

      if (meta && key === "z" && !e.shiftKey) {
        if (isTextTarget(active, false)) return; // native text undo wins
        if (canUndo) {
          e.preventDefault();
          stepHistory(onUndo);
        }
        return;
      }
      if ((meta && key === "z" && e.shiftKey) || (e.ctrlKey && key === "y")) {
        if (isTextTarget(active, false)) return; // native text redo wins
        if (canRedo) {
          e.preventDefault();
          stepHistory(onRedo);
        }
        return;
      }
      if (e.key === " ") {
        if (isTextTarget(active, true)) return;
        e.preventDefault();
        togglePlay();
      }
    }
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [editingId, menuRow, canUndo, canRedo, onUndo, onRedo, unavailable, audioSrc]);

  useEffect(() => {
    if (!exportOpen) return;
    menuItems(exportMenu.current)[0]?.focus();
    function onPointerDown(e: PointerEvent): void {
      if (!(e.target as Element | null)?.closest(".export-menu")) setExportOpen(false);
    }
    function onKeyDown(e: KeyboardEvent): void {
      if (e.key === "Escape") setExportOpen(false);
    }
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [exportOpen]);

  /** Closes Export's menu, its focus going back to Export. */
  function closeExport(): void {
    setExportOpen(false);
    exportButton.current?.focus();
  }

  // Clamped to [0, duration]; duration is NaN until metadata loads.
  function seek(t: number): void {
    const a = audioRef.current;
    if (!a) return;
    const end = Number.isFinite(a.duration) ? a.duration : Infinity;
    a.currentTime = Math.max(0, Math.min(t, end));
  }

  function skip(seconds: number): void {
    const a = audioRef.current;
    if (a) seek(a.currentTime + seconds);
  }

  function togglePlay(): void {
    const a = audioRef.current;
    if (!a || unavailable) return;
    if (!a.paused) {
      a.pause();
      return;
    }
    Promise.resolve(a.play()).catch((error: unknown) => {
      // Paused again before it started: not a failure.
      if (error instanceof DOMException && error.name === "AbortError") return;
      const unsupported = error instanceof DOMException && error.name === "NotSupportedError";
      if (audioSrc) fail(audioSrc, unsupported ? 4 : undefined);
    });
  }

  function applySpeed(s: number): void {
    setSpeed(s);
    const a = audioRef.current;
    if (a) a.playbackRate = s;
  }

  /** Play from `t`, whether or not the recording was playing. */
  function playFrom(t: number): void {
    if (unavailable) {
      setWordNote(true);
      return;
    }
    seek(t);
    if (audioRef.current?.paused) togglePlay();
  }

  /** Tell the screen reader about a change that moves focus, once focus has moved. */
  function announce(text: string): void {
    unsaid.current.push({ text, from: state });
    sayUnsaidLater();
  }

  /** Say every change not yet said, once the last focus move has been read. */
  function sayUnsaidLater(): void {
    window.clearTimeout(announceTimer.current);
    announceTimer.current = window.setTimeout(() => {
      const texts = unsaid.current.map((c) => c.text);
      unsaid.current = [];
      if (texts.length > 0) announceNow(texts.join(". "));
    }, ANNOUNCE_AFTER_FOCUS_MS);
  }

  /** Tell the screen reader now: for news that leaves focus where it is. */
  function announceNow(text: string): void {
    // The same words twice running are still a change, so they are read again.
    setAnnouncement((prev) => (prev === text ? `${text}\u00a0` : text));
  }

  /**
   * Undo or redo. Rows can come and go, so an open speaker menu closes (its row
   * may now be another sentence), and focus stays in the grid: on its cell, or,
   * if that row went back into the one before it, on that row.
   */
  function stepHistory(step: (() => void) | undefined): void {
    const active = document.activeElement as HTMLElement | null;
    const at = active?.closest(".speaker-menu") ? `${menuRow}:1` : active?.dataset.cell;
    if (at) {
      const cell = parseCell(at);
      focusWanted.current = { ...cell, row: cell.row - 1, kept: cellEl(cell) };
    }
    setMenuRow(null);
    step?.();
  }

  /** A cell's focus target: in the grid's Tab order only if it holds the Tab stop. */
  function cellProps(row: number, col: number) {
    return {
      tabIndex: row === stop.row && col === stop.col ? 0 : -1,
      "data-cell": `${row}:${col}`,
    };
  }

  // Arrow keys, Home and End move between cells; Enter acts on the cell; Space
  // plays or pauses on every cell, a speaker's button included. Cmd with an
  // arrow goes all the way, as on a Mac, like Home and End (Ctrl with them).
  function onGridKeyDown(e: ReactKeyboardEvent<HTMLDivElement>): void {
    const at = (e.target as HTMLElement).dataset.cell;
    if (!at) return; // a key in an editor or a menu is theirs
    const { row, col } = parseCell(at);
    const mod = e.metaKey || e.ctrlKey;
    let r = row;
    let c = col;
    switch (e.key) {
      case "ArrowDown":
        r = e.metaKey ? lastRow : row + 1;
        break;
      case "ArrowUp":
        r = e.metaKey ? 0 : row - 1;
        break;
      case "ArrowRight":
        c = e.metaKey ? maxCol(row) : col + 1;
        break;
      case "ArrowLeft":
        c = e.metaKey ? 0 : col - 1;
        break;
      case "Home":
        if (mod) r = 0;
        else c = 0;
        break;
      case "End":
        if (mod) r = lastRow;
        else c = maxCol(row);
        break;
      case "Enter":
        e.preventDefault();
        activate(row, col);
        return;
      case " ":
        e.preventDefault();
        e.stopPropagation(); // the global shortcut would toggle it back
        togglePlay();
        return;
      default:
        return;
    }
    e.preventDefault();
    cellEl(clampCell({ row: r, col: c }))?.focus();
  }

  function activate(row: number, col: number): void {
    if (col === 0) {
      const first = rows[row]?.[0]?.words[0];
      if (first) playFrom(first.start);
    } else if (col === textCol) {
      startEdit(row);
    } else if (diarized) {
      setMenuRow(row);
    } else {
      joinWithNext(row);
    }
  }

  function startEdit(row: number): void {
    setEditingId(rows[row]![0]!.id);
  }

  /** Keep a row's edited text. `byKey`: Enter or Save, so focus goes back to the row. */
  function saveEdit(row: number, text: string, byKey: boolean): void {
    const run = rows[row]!;
    setEditingId(null);
    if (byKey) focusWanted.current = { row, col: textCol };
    const typed = tokenize(text);
    if (typed.join(" ") === rowWords(run).join(" ")) return;
    setState(editParagraph(state, run.map((s) => s.id), text));
    const name = diarized ? "Sentence" : "Paragraph";
    announce(`${name} ${row + 1} ${typed.length > 0 ? "updated" : "removed"}`);
  }

  function cancelEdit(row: number): void {
    setEditingId(null);
    focusWanted.current = { row, col: textCol };
  }

  /** Keep a row's edited text and split it before word `wordIndex`, as one undo step. */
  function splitEdit(row: number, text: string, wordIndex: number): void {
    const run = rows[row]!;
    const old = rowWords(run);
    const typed = tokenize(text);
    let base = state;
    let id = run[0]!.id;
    let at = wordIndex;
    if (typed.length === old.length && typed.every((word, i) => word === old[i])) {
      // Only split: an edit would make the row one sentence said by one person.
      let i = 0;
      while (at >= run[i]!.words.length) at -= run[i++]!.words.length;
      id = run[i]!.id;
    } else {
      base = editParagraph(state, run.map((s) => s.id), text);
    }
    setState(diarized ? splitSentence(base, id, at) : splitParagraph(base, id, at));
    setEditingId(null);
    focusWanted.current = { row: row + 1, col: textCol };
    announce(`Split into ${noun}s ${row + 1} and ${row + 2}`);
  }

  function joinWithNext(row: number): void {
    const ids = [...rows[row]!, ...rows[row + 1]!].map((s) => s.id);
    setState(joinSentences(state, ids));
    focusWanted.current = { row, col: 1 };
    announce(`Joined paragraphs ${row + 1} and ${row + 2}`);
  }

  /** Shift-click: start a new paragraph at a word. */
  function splitAt(row: number, sent: EditorSentence, wordIndex: number): void {
    if (wordIndex === 0 && rows[row]![0] === sent) return; // already starts the paragraph
    setState(splitParagraph(state, sent.id, wordIndex));
    announce(`Split into paragraphs ${row + 1} and ${row + 2}`);
  }

  /** Give sentence `row` to `speaker`, from the speaker menu. */
  function chooseSpeaker(row: number, speaker: string): void {
    const sent = rows[row]![0]!;
    setMenuRow(null);
    focusWanted.current = { row, col: 1 };
    // Its words can be labelled with more than one speaker; the menu shows the first.
    if (sent.words.every((w) => w.speaker === speaker)) return;
    setState(reassignSentenceSpeaker(state, sent.id, speaker));
    announce(`Sentence ${row + 1} is now ${displayName(state, speaker)}`);
  }

  // Empty input renames back to the positional id.
  function commitRename(row: number, value: string, byKey: boolean): void {
    const speaker = speakerOf(rows[row]![0]!);
    const name = value.trim() || speaker;
    setRenamingRow(null);
    if (byKey) focusWanted.current = { row, col: 1 };
    if (name === displayName(state, speaker)) return;
    setState(renameSpeaker(state, speaker, name));
    announce(`Renamed to ${name}`);
  }

  function cancelRename(row: number): void {
    setRenamingRow(null);
    focusWanted.current = { row, col: 1 };
  }

  function renderWords(
    sent: EditorSentence,
    onSplitBefore?: (wordIndex: number) => void,
  ): JSX.Element[] {
    // Each word's index in `starts`, so the playing word lights up.
    const first = sentenceStarts.get(sent.id) ?? 0;
    return sent.words.map((w, wi) => {
      const myIdx = first + wi;
      const active = myIdx === activeIdx;
      const played = activeIdx >= 0 && myIdx < activeIdx;
      return (
        <span
          key={wi}
          className={`w${active ? " active" : played ? " played" : ""}`}
          data-testid="word"
          data-flat-index={myIdx}
          onClick={(ev) => {
            ev.stopPropagation();
            // Shift-click starts a new paragraph at this word (paragraph mode
            // only); plain click seeks.
            if (onSplitBefore && ev.shiftKey) {
              onSplitBefore(wi);
              return;
            }
            if (unavailable) setWordNote(true);
            else seek(w.start);
          }}
        >
          {w.text}{" "}
        </span>
      );
    });
  }

  /**
   * The editor for a row's text, in place of its words. Its cursor starts before
   * the word being played, if that is in the row.
   */
  function renderEditor(row: number): JSX.Element {
    const id = rows[row]![0]!.id;
    const words = rowWords(rows[row]!);
    const wordNow = activeIdx - rowStarts[row]!;
    return (
      <CellEditor
        key={id}
        testId={`edit-${id}`}
        label={`Edit ${noun} ${row + 1}`}
        initial={words.join(" ")}
        caret={
          wordNow > 0 && wordNow < words.length ? words.slice(0, wordNow).join(" ").length + 1 : 0
        }
        rows={diarized ? 2 : 4}
        onSave={(text, byKey) => saveEdit(row, text, byKey)}
        onSplit={(text, wordIndex) => splitEdit(row, text, wordIndex)}
        onCannotSplit={() => announceNow("Put the cursor between two words to split")}
        onCancel={() => cancelEdit(row)}
      />
    );
  }

  /** With speaker labels: who said the row's sentence, and the menu to change it. */
  function renderSpeakerCell(row: number, turnEnd: boolean): JSX.Element {
    const speaker = speakerOf(rows[row]![0]!);
    const name = displayName(state, speaker);
    const colour = speakerColour(speaker);
    // The name shows as a chip where a turn starts, and where recording was
    // picked up again. A rail in the speaker's colour runs down the turn's
    // later sentences, whose names show when their row is pointed at or focused.
    const turnStart = turnStarts[row]!;
    const chipClass = colour ? "spk" : "spk spk-unknown";
    return (
      <div role="gridcell" className="grid-cell grid-speaker">
        {!(turnStart && turnEnd) && (
          <span
            aria-hidden="true"
            className={turnStart ? "spk-rail spk-rail-start" : turnEnd ? "spk-rail spk-rail-end" : "spk-rail"}
            style={colour ? { borderColor: colour } : undefined}
          />
        )}
        <div className="spk-anchor">
          {renamingRow === row ? (
            <SpeakerRenameInput
              initial={name}
              onCommit={(value, byKey) => commitRename(row, value, byKey)}
              onCancel={() => cancelRename(row)}
            />
          ) : (
            <button
              type="button"
              className={turnStart ? chipClass : "spk-cont"}
              data-testid="speaker-chip"
              aria-haspopup="menu"
              aria-expanded={menuRow === row}
              style={colour ? (turnStart ? { background: colour } : { color: colour }) : undefined}
              {...cellProps(row, 1)}
              onClick={(ev) => {
                ev.stopPropagation();
                setMenuRow((open) => (open === row ? null : row));
              }}
            >
              {name}
            </button>
          )}
          {menuRow === row && (
            <SpeakerMenu
              current={speaker}
              speakers={speakers}
              nameOf={(id) => displayName(state, id)}
              onRename={() => {
                setMenuRow(null);
                setRenamingRow(row);
              }}
              onChoose={(id) => chooseSpeaker(row, id)}
              onClose={(refocus) => {
                setMenuRow(null);
                if (refocus) focusWanted.current = { row, col: 1 };
              }}
            />
          )}
        </div>
      </div>
    );
  }

  /** Without speaker labels: Join, empty in the last row. */
  function renderJoinCell(row: number): JSX.Element {
    if (!canJoin(row)) return <div role="gridcell" className="grid-cell" />;
    return (
      <div
        role="gridcell"
        className="grid-cell grid-join"
        data-testid={`join-${rows[row]![0]!.id}`}
        {...cellProps(row, 2)}
        onClick={(ev) => {
          ev.stopPropagation();
          joinWithNext(row);
        }}
      >
        {/* Named by its text, not aria-label: VoiceOver calls a cell whose
            text is all hidden "blank". */}
        <span className="join-chip" aria-hidden="true">
          Join with next
        </span>
        <span className="sr-only">Join with the next paragraph</span>
      </div>
    );
  }

  // The play and skip controls, switched off when nothing can play.
  const playButton = (
    <button
      type="button"
      className="transport-play"
      data-testid="play"
      aria-label={unavailable ? "Play (unavailable)" : playing ? "Pause" : "Play"}
      disabled={unavailable}
      onClick={togglePlay}
    >
      <PlayIcon playing={!unavailable && playing} />
    </button>
  );
  const skipButtons = (
    <>
      <Button
        variant="ghost"
        onClick={() => skip(-5)}
        aria-label="Back 5 seconds"
        disabled={unavailable}
      >
        −5 s
      </Button>
      <Button
        variant="ghost"
        onClick={() => skip(5)}
        aria-label="Forward 5 seconds"
        disabled={unavailable}
      >
        +5 s
      </Button>
    </>
  );

  return (
    <div className="editor">
      {audioSrc && !audioProblem && (
        <audio
          ref={audioRef}
          src={audioSrc}
          preload="metadata"
          data-testid="audio"
          // Fired when metadata loads and whenever the length becomes known.
          onDurationChange={(e) => {
            const d = e.currentTarget.duration;
            setDur(Number.isFinite(d) ? d : 0);
          }}
          onError={(e) => fail(audioSrc, e.currentTarget.error?.code)}
          onPlay={() => setPlaying(true)}
          onPause={() => setPlaying(false)}
        />
      )}

      <Toolbar sticky style={{ justifyContent: "flex-end", padding: "8px 0" }}>
        <ToolbarGroup>
          <Button size="sm" data-testid="undo" onClick={() => stepHistory(onUndo)} disabled={!canUndo}>
            Undo
          </Button>
          <Button size="sm" data-testid="redo" onClick={() => stepHistory(onRedo)} disabled={!canRedo}>
            Redo
          </Button>
        </ToolbarGroup>
        <ToolbarGroup>
          <Button
            size="sm"
            variant={findOpen ? "primary" : "ghost"}
            data-testid="toggle-find"
            onClick={() => setFindOpen((v) => !v)}
            aria-pressed={findOpen}
          >
            Find &amp; replace
          </Button>
        </ToolbarGroup>
        <ToolbarGroup divider={false}>
          <div className="export-menu">
            <Button
              size="sm"
              variant="primary"
              data-testid="export-menu"
              aria-haspopup="menu"
              aria-expanded={exportOpen}
              ref={exportButton}
              onClick={() => setExportOpen((open) => !open)}
              onKeyDown={(e) => {
                // Enter and Space open it as a click does; ↓ too.
                if (e.key === "ArrowDown" && !exportOpen) {
                  e.preventDefault();
                  setExportOpen(true);
                }
              }}
            >
              Export
            </Button>
            {exportOpen && (
              <div
                ref={exportMenu}
                className="export-menu-popover"
                role="menu"
                aria-label="Export"
                onKeyDown={(e) => menuKeyDown(e, closeExport)}
              >
                <button
                  role="menuitem"
                  tabIndex={-1}
                  data-testid="export-docx"
                  onClick={() => {
                    closeExport();
                    void saveDocx(state, { diarized });
                  }}
                >
                  Word document (.docx)
                </button>
                <button
                  role="menuitem"
                  tabIndex={-1}
                  data-testid="export-text"
                  onClick={() => {
                    closeExport();
                    download(
                      exportTextWithDisclaimer(state, diarized),
                      "transcript_edited.txt",
                      "text/plain",
                    );
                  }}
                >
                  Plain text (.txt)
                </button>
                <button
                  role="menuitem"
                  tabIndex={-1}
                  data-testid="export-json"
                  onClick={() => {
                    closeExport();
                    download(
                      JSON.stringify(exportJSONWithDisclaimer(state, diarized), null, 2),
                      "transcript_edited.json",
                      "application/json",
                    );
                  }}
                >
                  Transcript data (.json)
                </button>
              </div>
            )}
          </div>
        </ToolbarGroup>
      </Toolbar>

      {findOpen && (
        <div
          className="find-replace"
          role="search"
          aria-label="Find and replace"
        >
          <label className="find-field">
            Find
            <input
              data-testid="find-input"
              value={findText}
              onChange={(e) => {
                setFindText(e.target.value);
                setReplaced(null);
              }}
            />
          </label>
          <label className="find-field">
            Replace with
            <input
              data-testid="replace-input"
              value={replaceText}
              onChange={(e) => {
                setReplaceText(e.target.value);
                setReplaced(null);
              }}
            />
          </label>
          <label className="find-option">
            <input
              type="checkbox"
              data-testid="find-case"
              checked={findCase}
              onChange={(e) => setFindCase(e.target.checked)}
            />
            Match case
          </label>
          <label className="find-option">
            <input
              type="checkbox"
              data-testid="find-whole"
              checked={findWhole}
              onChange={(e) => setFindWhole(e.target.checked)}
            />
            Whole word
          </label>
          <p className="find-count find-option" role="status" data-testid="find-count">
            {findText === ""
              ? "Type to find"
              : findCount === 1
                ? "1 match"
                : `${findCount} matches`}
          </p>
          <Button
            size="sm"
            variant="primary"
            data-testid="replace-all"
            disabled={findText === "" || replaceCount === 0}
            onClick={() => void replaceEverywhere()}
          >
            Replace all
          </Button>
          <div className="find-more">
            {onAddFix && (
              <div className="find-future">
                <label className="find-future-label">
                  <input
                    ref={alsoFixBox}
                    type="checkbox"
                    data-testid="also-fix"
                    checked={alsoFix}
                    disabled={!canAddFix}
                    aria-describedby="find-future-hint"
                    onChange={(e) => setAlsoFix(e.target.checked)}
                  />
                  Also fix in future transcripts
                </label>
                <span id="find-future-hint" className="find-future-hint">
                  {alsoFixHint}
                </span>
              </div>
            )}
            {/* Always there, so what it says is announced when it appears. */}
            <div aria-live="polite" data-testid="find-done">
              {replaced && (
                <div
                  className={
                    replaced.fix?.outcome === "refused" ? "find-done find-done--bad" : "find-done"
                  }
                >
                  <ReplacedNote replaced={replaced} />
                  {replaced.fix?.outcome === "added" && onRemoveFix && (
                    <button
                      type="button"
                      className="find-done-action"
                      onClick={() => void takeBackFix()}
                    >
                      Remove from vocabulary
                    </button>
                  )}
                  {replaced.fix?.outcome === "added" && onOpenVocabulary && (
                    <button type="button" className="find-done-action" onClick={onOpenVocabulary}>
                      Open vocabulary
                    </button>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      <div className="draft-guidance">
        <Banner variant="info" role="note" aria-label="machine-generated draft disclaimer">
          {draftDisclaimer(diarized)}
        </Banner>
        <div className="correction-hint">
          <strong>Quick correction</strong>
          <span>
            <kbd>↑</kbd> <kbd>↓</kbd> {noun}s · <kbd>←</kbd> <kbd>→</kbd>{" "}
            {diarized ? "time, speaker, text" : "time, text, Join"}
          </span>
          <span>
            <kbd>Enter</kbd>{" "}
            {diarized ? "plays, opens the speaker menu or edits" : "plays, edits or joins"} ·{" "}
            <kbd>Space</kbd> plays or pauses
          </span>
          <span className="correction-hint-mouse">
            {diarized
              ? "With a mouse: click a word to replay it, double-click a sentence to edit it, click a name to change the speaker."
              : "With a mouse: click a word to replay it, double-click a paragraph to edit it."}
          </span>
        </div>
      </div>

      <p className="sr-only" aria-live="polite" data-testid="editor-announcer">
        {announcement}
      </p>

      {/* Empty-space clicks toggle play; word, chip, button and editor handlers
          stopPropagation. */}
      <div
        className="doc"
        onClick={togglePlay}
        style={{ margin: "16px auto 28px" }}
      >
        {unavailable && wordNote && (
          <div className="playback-note" role="status">
            Playback isn't available for this transcript. The text is still yours to read, edit
            and export.
          </div>
        )}
        <div
          ref={grid}
          role="grid"
          aria-label={`Transcript, ${rows.length} ${rows.length === 1 ? noun : `${noun}s`}`}
          aria-rowcount={rows.length}
          aria-colcount={3}
          onKeyDown={onGridKeyDown}
          onFocus={(e) => {
            setGridFocused(true);
            // Whatever moved focus, what is still unsaid waits for it to be read.
            if (unsaid.current.length > 0) sayUnsaidLater();
            // An open editor's focus counts as its cell's.
            const at = e.target.closest<HTMLElement>("[data-cell]")?.dataset.cell;
            if (at) setTabStop(parseCell(at));
          }}
          onBlur={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setGridFocused(false);
          }}
        >
          {rows.map((run, row) => {
            // Edit state is keyed on the first sentence's id — the id the
            // collapsed sentence keeps.
            const id = run[0]!.id;
            const start = run[0]!.words[0]?.start ?? 0;
            // The line where recording was picked up again, above what was said
            // next. Arrow keys pass over it; the text below is described by it.
            const line = joinLabel(run[0]!);
            const turnEnd = row === lastRow || turnStarts[row + 1]!;
            return (
              <Fragment key={id}>
              {line && (
                <div role="row">
                  <div role="gridcell" aria-colspan={3} id={`line-${id}`} className="join-line">
                    {line}
                  </div>
                </div>
              )}
              <div
                role="row"
                className={diarized ? `grid-row speaker-row${turnEnd ? "" : " in-turn"}` : "grid-row"}
                aria-rowindex={row + 1}
              >
                {/* Named by its text, not aria-label: VoiceOver reads both, so the
                    time twice. */}
                <div
                  role="gridcell"
                  className="grid-cell grid-time tabular"
                  {...cellProps(row, 0)}
                  onClick={(ev) => {
                    ev.stopPropagation();
                    playFrom(start);
                  }}
                >
                  {mmss(start)}
                  <span className="sr-only">, play from here</span>
                </div>
                {diarized && renderSpeakerCell(row, turnEnd)}
                <div
                  role="gridcell"
                  className="grid-cell paragraph"
                  data-testid={diarized ? `sentence-${id}` : "paragraph"}
                  aria-describedby={line ? `line-${id}` : undefined}
                  {...cellProps(row, textCol)}
                  onDoubleClick={() => startEdit(row)}
                >
                  {editingId === id
                    ? renderEditor(row)
                    : diarized
                      ? renderWords(run[0]!)
                      : run.map((sent) => (
                          <span key={sent.id} data-testid={`sentence-${sent.id}`}>
                            {renderWords(sent, (wi) => splitAt(row, sent, wi))}
                          </span>
                        ))}
                </div>
                {!diarized && renderJoinCell(row)}
              </div>
              </Fragment>
            );
          })}
        </div>
      </div>

      {problem ? (
        <div
          className="transport-bar transport-problem"
          role="status"
          aria-label="Transcript playback"
        >
          {playButton}
          <div className="transport-message">
            <strong>{problem.title}</strong>
            <span>{problem.detail}</span>
            <span className="transport-message-aside">
              You can still read, edit and export the transcript.
            </span>
          </div>
          {problem.action === "find" && onFindRecording && (
            <Button onClick={onFindRecording}>Find the file…</Button>
          )}
          {problem.action === "show" && onShowRecording && (
            <Button onClick={onShowRecording}>Show in folder</Button>
          )}
          <div className="transport-controls">
            {skipButtons}
            <select aria-label="Playback speed" disabled value={1}>
              <option value={1}>1×</option>
            </select>
          </div>
        </div>
      ) : (
        <div className="transport-bar" role="group" aria-label="Transcript playback">
          <input
            className="transport-progress"
            type="range"
            min={0}
            max={dur || 0}
            step={0.1}
            value={Math.min(cur, dur || 0)}
            onChange={(event) => seek(Number(event.target.value))}
            aria-label="Playback position"
            aria-valuetext={`${mmss(cur)} of ${mmss(Number.isFinite(dur) ? dur : 0)}`}
            disabled={!audioSrc || dur === 0}
          />
          <div className="transport-row">
            {playButton}
            <div className="transport-clock">
              <span className="tabular transport-time">
                {mmss(cur)} / {mmss(dur)}
              </span>
              <span className="transport-hint">Click any word to hear it</span>
            </div>
            <div className="transport-controls">
              {skipButtons}
              <label className="transport-speed">
                Speed
                <select
                  aria-label="Playback speed"
                  value={speed}
                  onChange={(event) => applySpeed(Number(event.target.value))}
                >
                  {SPEEDS.map((option) => (
                    <option key={option} value={option}>
                      {option}×
                    </option>
                  ))}
                </select>
              </label>
              <Button
                variant="ghost"
                data-testid="toggle-follow"
                style={follow ? { background: "var(--accent-soft)", color: "var(--ink)" } : undefined}
                onClick={() => setFollow((value) => !value)}
                aria-pressed={follow}
              >
                Follow along
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/**
 * Runs only the first action given to it. Closing a box that has focus can fire
 * a blur, so this keeps Esc from turning into a save, and a save to one history
 * entry.
 */
function useOnce(): (act: () => void) => void {
  const done = useRef(false);
  return (act) => {
    if (done.current) return;
    done.current = true;
    act();
  };
}

/**
 * Inline editor for a paragraph or a sentence. Enter or Save keeps the text,
 * Shift+Enter or "Split at cursor" splits it before the word at the cursor, Esc
 * or Cancel drops the change. Leaving it keeps the text, as it always has.
 */
function CellEditor({
  testId,
  label,
  initial,
  caret,
  rows,
  onSave,
  onSplit,
  onCannotSplit,
  onCancel,
}: {
  testId: string;
  label: string;
  initial: string;
  /** Where the cursor starts, as a character offset. */
  caret: number;
  rows: number;
  /** `byKey`: Enter or Save, rather than leaving the editor. */
  onSave: (text: string, byKey: boolean) => void;
  /** Keep `text` and split it before its word `wordIndex`. */
  onSplit: (text: string, wordIndex: number) => void;
  /** The cursor is before the first word or after the last. */
  onCannotSplit: () => void;
  onCancel: () => void;
}) {
  const [text, setText] = useState(initial);
  const box = useRef<HTMLTextAreaElement | null>(null);
  const keysId = useId();
  const finish = useOnce();
  useEffect(() => {
    box.current?.focus();
    box.current?.setSelectionRange(caret, caret);
  }, []); // only when it opens

  function split(): void {
    let pos = box.current?.selectionStart ?? 0;
    // Inside a word, split before it.
    while (pos > 0 && /\S/.test(text.charAt(pos - 1)) && /\S/.test(text.charAt(pos))) pos--;
    const wordIndex = tokenize(text.slice(0, pos)).length;
    if (wordIndex === 0 || wordIndex >= tokenize(text).length) {
      onCannotSplit();
      return;
    }
    finish(() => onSplit(text, wordIndex));
  }

  // Pressing a button mustn't blur the box: that would save before Split or
  // Cancel could act.
  const keepFocus = (e: { preventDefault: () => void }): void => e.preventDefault();

  return (
    <div
      className="cell-editor"
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          finish(onCancel);
        }
      }}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
          finish(() => onSave(text, false));
        }
      }}
    >
      <textarea
        ref={box}
        className="cell-editor-box"
        data-testid={testId}
        aria-label={label}
        aria-describedby={keysId}
        value={text}
        rows={rows}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
          e.preventDefault();
          if (e.shiftKey) split();
          else finish(() => onSave(text, true));
        }}
      />
      <span id={keysId} className="sr-only">
        Enter saves, Shift Enter splits at the cursor, Escape cancels.
      </span>
      <div className="cell-editor-actions">
        <Button
          size="sm"
          variant="primary"
          aria-keyshortcuts="Enter"
          onMouseDown={keepFocus}
          onClick={() => finish(() => onSave(text, true))}
        >
          Save<span aria-hidden="true"> · Enter</span>
        </Button>
        <Button
          size="sm"
          aria-keyshortcuts="Shift+Enter"
          onMouseDown={keepFocus}
          onClick={split}
        >
          Split at cursor<span aria-hidden="true"> · Shift Enter</span>
        </Button>
        <Button
          size="sm"
          variant="ghost"
          aria-keyshortcuts="Escape"
          onMouseDown={keepFocus}
          onClick={() => finish(onCancel)}
        >
          Cancel<span aria-hidden="true"> · Esc</span>
        </Button>
      </div>
    </div>
  );
}

/**
 * The menu a speaker button opens: rename the speaker everywhere, or say who
 * said this one sentence. Focus starts on the first speaker; ↑ ↓ Home End move,
 * Enter or Space chooses (the items are buttons). Esc or Tab closes it back to
 * the speaker button; a click elsewhere closes it.
 */
function SpeakerMenu({
  current,
  speakers,
  nameOf,
  onRename,
  onChoose,
  onClose,
}: {
  /** Who said the sentence now (positional id). */
  current: string;
  speakers: string[];
  nameOf: (id: string) => string;
  onRename: () => void;
  onChoose: (id: string) => void;
  /** `refocus`: put focus back on the speaker button (Esc). */
  onClose: (refocus: boolean) => void;
}) {
  const menu = useRef<HTMLDivElement | null>(null);
  const groupId = useId();

  useEffect(() => {
    menuItems(menu.current)[1]?.focus();
    // A click outside the menu and its button closes it.
    function onPointerDown(e: PointerEvent): void {
      const cell = menu.current?.parentElement;
      if (cell && !cell.contains(e.target as Node | null)) onClose(false);
    }
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, []); // only when it opens: closing needs nothing from later renders

  return (
    <div
      ref={menu}
      role="menu"
      aria-label="Speaker for this sentence"
      className="speaker-menu"
      onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => menuKeyDown(e, () => onClose(true))}
    >
      <button type="button" role="menuitem" tabIndex={-1} onClick={onRename}>
        Rename {nameOf(current)}…
      </button>
      <div role="separator" className="speaker-menu-separator" />
      <div role="group" aria-labelledby={groupId}>
        <div id={groupId} className="speaker-menu-label">
          Who said this sentence
        </div>
        {speakers.map((id) => (
          <button
            key={id}
            type="button"
            role="menuitemradio"
            aria-checked={id === current}
            tabIndex={-1}
            onClick={() => onChoose(id)}
          >
            <span className="speaker-menu-check" aria-hidden="true">
              {id === current ? "✓" : ""}
            </span>
            {nameOf(id)}
          </button>
        ))}
      </div>
    </div>
  );
}

/**
 * Inline speaker-rename box, in place of the speaker button. Enter or leaving
 * it renames, Esc cancels. Click stopPropagation keeps the background
 * play-toggle out of the way.
 */
function SpeakerRenameInput({
  initial,
  onCommit,
  onCancel,
}: {
  initial: string;
  /** `byKey`: Enter, rather than leaving the box. */
  onCommit: (value: string, byKey: boolean) => void;
  onCancel: () => void;
}) {
  const [value, setValue] = useState(initial);
  const ref = useRef<HTMLInputElement | null>(null);
  const finish = useOnce();
  useEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  const commit = (byKey: boolean): void => finish(() => onCommit(value, byKey));
  return (
    <input
      ref={ref}
      className="speaker-rename"
      data-testid="speaker-rename-input"
      aria-label={`Rename ${initial}`}
      value={value}
      onClick={(e) => e.stopPropagation()}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => commit(false)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.nativeEvent.isComposing) {
          e.preventDefault();
          commit(true);
        } else if (e.key === "Escape") {
          e.preventDefault();
          finish(onCancel);
        }
      }}
    />
  );
}
