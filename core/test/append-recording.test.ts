import { describe, it, expect } from "vitest";
import {
  appendRecording,
  editSentence,
  loadTranscript,
  renameSpeaker,
  splitSentence,
} from "../src/editor.js";
import type { EditorState } from "../src/editor.js";
import type { Transcript } from "../src/types.js";

/** Back-to-back words from `start`, 0.5 s each, all said by `speaker`. */
function said(text: string, start: number, speaker: string): Transcript {
  const words = text.split(" ").map((word, i) => ({
    word,
    start: start + i / 2,
    end: start + (i + 1) / 2,
    speaker,
  }));
  return { segments: [{ start, end: words.at(-1)!.end, text, words }] };
}

function texts(state: EditorState): string[] {
  return state.sentences.map((s) => s.words.map((w) => w.text).join(" "));
}

const before = said("Thank you. That is everything.", 0, "SPEAKER_00");
const after = said("One more thing. The window is broken.", 10, "SPEAKER_01");
const RESUMED = "2026-12-17T10:30:00Z";

describe("appendRecording", () => {
  it("puts the new sentences after the old ones, with their own times", () => {
    const state = appendRecording(loadTranscript(before), after, RESUMED);

    expect(texts(state)).toEqual([
      "Thank you.",
      "That is everything.",
      "One more thing.",
      "The window is broken.",
    ]);
    expect(state.sentences[2]!.words[0]!.start).toBe(10);
  });

  it("keeps speaker names and earlier corrections", () => {
    const named = renameSpeaker(loadTranscript(before), "SPEAKER_00", "Sam Taylor");
    const corrected = editSentence(named, "sent-1", "That is all.");

    const state = appendRecording(corrected, after, RESUMED);

    expect(state.renameMap).toEqual({ SPEAKER_00: "Sam Taylor" });
    expect(texts(state)[1]).toBe("That is all.");
  });

  it("marks only the first new sentence with when recording was picked up again", () => {
    const state = appendRecording(loadTranscript(before), after, RESUMED);

    expect(state.sentences.map((s) => s.resumedAt)).toEqual([
      undefined,
      undefined,
      "2026-12-17T10:30:00Z",
      undefined,
    ]);
  });

  it("gives the new sentences ids of their own, even after a split", () => {
    const split = splitSentence(loadTranscript(before), "sent-1", 1);

    const state = appendRecording(split, after, RESUMED);

    expect(state.sentences.map((s) => s.id)).toEqual([
      "sent-0",
      "sent-1",
      "sent-1-b",
      "sent-2",
      "sent-3",
    ]);
  });
});
