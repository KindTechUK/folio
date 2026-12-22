import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import Editor from "./Editor";
import { loadTranscript } from "@core/editor";
import type { EditorState } from "@core/editor";
import type { Transcript } from "@core/types";
import { canUndo, initHistory, pushHistory, undo } from "./history";

// Two speakers, two turns. SPEAKER_00 says one sentence, SPEAKER_01 another.
const FIXTURE: Transcript = {
  segments: [
    {
      start: 0,
      end: 2,
      text: "The witness arrived.",
      speaker: "SPEAKER_00",
      words: [
        { word: "The", start: 0, end: 0.5, speaker: "SPEAKER_00" },
        { word: "witness", start: 0.5, end: 1.2, speaker: "SPEAKER_00" },
        { word: "arrived.", start: 1.2, end: 2, speaker: "SPEAKER_00" },
      ],
    },
    {
      start: 2,
      end: 4,
      text: "I object loudly.",
      speaker: "SPEAKER_01",
      words: [
        { word: "I", start: 2, end: 2.3, speaker: "SPEAKER_01" },
        { word: "object", start: 2.3, end: 3.1, speaker: "SPEAKER_01" },
        { word: "loudly.", start: 3.1, end: 4, speaker: "SPEAKER_01" },
      ],
    },
  ],
};

// SPEAKER_00 says two sentences in one turn, then SPEAKER_01 answers.
const TURN: Transcript = {
  segments: [
    {
      start: 0,
      end: 3,
      text: "The witness arrived. She sat down.",
      speaker: "SPEAKER_00",
      words: [
        { word: "The", start: 0, end: 0.4, speaker: "SPEAKER_00" },
        { word: "witness", start: 0.4, end: 1, speaker: "SPEAKER_00" },
        { word: "arrived.", start: 1, end: 1.6, speaker: "SPEAKER_00" },
        { word: "She", start: 1.6, end: 2, speaker: "SPEAKER_00" },
        { word: "sat", start: 2, end: 2.4, speaker: "SPEAKER_00" },
        { word: "down.", start: 2.4, end: 3, speaker: "SPEAKER_00" },
      ],
    },
    {
      start: 3,
      end: 4,
      text: "I object.",
      speaker: "SPEAKER_01",
      words: [
        { word: "I", start: 3, end: 3.3, speaker: "SPEAKER_01" },
        { word: "object.", start: 3.3, end: 4, speaker: "SPEAKER_01" },
      ],
    },
  ],
};

// Three paragraphs, a second's pause between each. The middle one holds two sentences.
const w = (word: string, start: number, end: number) => ({ word, start, end });
const PARAS: Transcript = {
  segments: [
    {
      start: 0,
      end: 1.6,
      text: "The witness arrived late.",
      words: [w("The", 0, 0.3), w("witness", 0.3, 0.8), w("arrived", 0.8, 1.2), w("late.", 1.2, 1.6)],
    },
    {
      start: 2.6,
      end: 6,
      text: "She paid the deposit in March. So the next step is a letter.",
      words: [
        w("She", 2.6, 2.9), w("paid", 2.9, 3.2), w("the", 3.2, 3.4), w("deposit", 3.4, 3.9),
        w("in", 3.9, 4), w("March.", 4, 4.5), w("So", 4.5, 4.7), w("the", 4.7, 4.8),
        w("next", 4.8, 5), w("step", 5, 5.3), w("is", 5.3, 5.4), w("a", 5.4, 5.5),
        w("letter.", 5.5, 6),
      ],
    },
    {
      start: 7,
      end: 8.2,
      text: "We will write today.",
      words: [w("We", 7, 7.2), w("will", 7.2, 7.4), w("write", 7.4, 7.7), w("today.", 7.7, 8.2)],
    },
  ],
};

// Twelve one-word sentences with no pause between them: two paragraphs of six.
const NO_PAUSES: Transcript = {
  segments: [
    {
      start: 0,
      end: 12,
      text: "One. Two. Three. Four. Five. Six. Seven. Eight. Nine. Ten. Eleven. Twelve.",
      words: [
        w("One.", 0, 1), w("Two.", 1, 2), w("Three.", 2, 3), w("Four.", 3, 4),
        w("Five.", 4, 5), w("Six.", 5, 6), w("Seven.", 6, 7), w("Eight.", 7, 8),
        w("Nine.", 8, 9), w("Ten.", 9, 10), w("Eleven.", 10, 11), w("Twelve.", 11, 12),
      ],
    },
  ],
};

// One sentence, as the engine can label it: SPEAKER_01 answers before the full stop.
const said = (word: string, start: number, speaker: string) => ({
  word,
  start,
  end: start + 1,
  speaker,
});
const TWO_VOICES: Transcript = {
  segments: [
    {
      start: 0,
      end: 4,
      text: "You signed yes did.",
      speaker: "SPEAKER_00",
      words: [
        said("You", 0, "SPEAKER_00"),
        said("signed", 1, "SPEAKER_00"),
        said("yes", 2, "SPEAKER_01"),
        said("did.", 3, "SPEAKER_01"),
      ],
    },
  ],
};

/** The words shown in each paragraph, as text. */
function paragraphTexts(): string[] {
  return screen.getAllByTestId("paragraph").map((p) =>
    within(p)
      .getAllByTestId("word")
      .map((el) => el.textContent ?? "")
      .join("")
      .trim(),
  );
}

/** Test harness owning EditorState and its undo, exposing it via a ref-like callback. */
function Harness({
  onState,
  diarized = true,
  transcript = FIXTURE,
  audioSrc,
  onAddFix,
}: {
  onState: (s: EditorState) => void;
  diarized?: boolean;
  transcript?: Transcript;
  audioSrc?: string;
  onAddFix?: (heard: string, written: string) => Promise<void>;
}) {
  const [history, setHistory] = useState(() => initHistory(loadTranscript(transcript)));
  const state = history.present;
  onState(state);
  return (
    <Editor
      state={state}
      diarized={diarized}
      audioSrc={audioSrc}
      setState={(s) => {
        onState(s);
        setHistory((h) => pushHistory(h, s));
      }}
      onUndo={() => setHistory(undo)}
      canUndo={canUndo(history)}
      onAddFix={onAddFix}
    />
  );
}

/** Make the player's position readable and settable, as jsdom has no playback. */
function stubPosition(audio: HTMLAudioElement, start: number): { position: number } {
  const at = { position: start };
  Object.defineProperty(audio, "currentTime", {
    configurable: true,
    get: () => at.position,
    set: (v: number) => {
      at.position = v;
    },
  });
  return at;
}

describe("Editor (jsdom)", () => {
  let latest: EditorState;
  const capture = (s: EditorState) => {
    latest = s;
  };

  beforeEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("double-click a sentence, edit text, blur -> words and DOM change", () => {
    render(<Harness onState={capture} />);

    const sentence = screen.getByTestId("sentence-sent-0");
    fireEvent.doubleClick(sentence);

    const ta = screen.getByTestId("edit-sent-0") as HTMLTextAreaElement;
    fireEvent.change(ta, { target: { value: "the deponent showed up here." } });
    fireEvent.blur(ta);

    const edited = latest.sentences.find((s) => s.id === "sent-0")!;
    const text = edited.words.map((w) => w.text).join(" ");
    expect(text).toBe("the deponent showed up here.");
    expect(screen.getByTestId("sentence-sent-0")).toHaveTextContent("deponent");
  });

  it("renders the persistent draft disclaimer banner", () => {
    render(<Harness onState={capture} />);
    expect(
      screen.getByLabelText("machine-generated draft disclaimer"),
    ).toHaveTextContent("MACHINE-GENERATED DRAFT — automatically transcribed and diarized");
  });

  it("the disclaimer claims no speaker labels on a transcript without them", () => {
    render(<Harness onState={capture} diarized={false} />);
    expect(screen.getByLabelText("machine-generated draft disclaimer")).toHaveTextContent(
      "MACHINE-GENERATED DRAFT — automatically transcribed. Verify against the source audio " +
        "before relying on it. Wording may be inaccurate.",
    );
  });

  it("diarized=false renders paragraphs without speaker controls; diarized=true renders chips", () => {
    const { unmount } = render(<Harness onState={capture} diarized={false} />);

    // Paragraph blocks render, and there are NO speaker chips / reassign selects.
    expect(screen.getAllByTestId("paragraph").length).toBeGreaterThan(0);
    expect(screen.queryByTestId("speaker-chip")).toBeNull();
    expect(screen.queryByTestId("reassign-sent-0")).toBeNull();

    // Words still render (for karaoke + click-to-seek).
    expect(screen.getAllByTestId("word").length).toBeGreaterThan(0);
    unmount();

    render(<Harness onState={capture} diarized />);
    expect(screen.getAllByTestId("speaker-chip").length).toBeGreaterThan(0);
    expect(screen.queryByTestId("paragraph")).toBeNull();
  });

  it("paragraph mode: double-click a paragraph -> edit whole text -> commit collapses the run", () => {
    render(<Harness onState={capture} diarized={false} />);
    // FIXTURE's two sentences (no gap) group into one paragraph keyed on sent-0.

    const para = screen.getAllByTestId("paragraph")[0]!;
    // The whole paragraph is one editable surface seeded with its full text.
    expect(para).toHaveTextContent("The witness arrived.");
    expect(para).toHaveTextContent("I object loudly.");

    fireEvent.doubleClick(para);
    const ta = screen.getByTestId("edit-sent-0") as HTMLTextAreaElement;
    // Seeded with the joined paragraph text.
    expect(ta.value).toBe("The witness arrived. I object loudly.");
    fireEvent.change(ta, {
      target: { value: "the deponent calmly entered and then objected." },
    });
    fireEvent.blur(ta);

    // Whole run collapsed to one sentence (id = first sentence's id).
    const edited = latest.sentences.find((s) => s.id === "sent-0")!;
    expect(edited.words.map((w) => w.text).join(" ")).toBe(
      "the deponent calmly entered and then objected.",
    );
    // The second sentence is gone (collapsed into sent-0).
    expect(latest.sentences.find((s) => s.id === "sent-1")).toBeUndefined();

    // DOM reflects the edit.
    expect(screen.getAllByTestId("paragraph")[0]!).toHaveTextContent("deponent");
  });

  it("find & replace: open, count matches across sentences, replace all", () => {
    // "I" appears once; use a term present in >= 2 sentences. Build a fixture
    // where "the" appears in both sentences.
    const t: Transcript = {
      segments: [
        {
          start: 0,
          end: 2,
          text: "the witness arrived.",
          speaker: "SPEAKER_00",
          words: [
            { word: "the", start: 0, end: 0.5, speaker: "SPEAKER_00" },
            { word: "witness", start: 0.5, end: 1.2, speaker: "SPEAKER_00" },
            { word: "arrived.", start: 1.2, end: 2, speaker: "SPEAKER_00" },
          ],
        },
        {
          start: 2,
          end: 4,
          text: "the clerk left.",
          speaker: "SPEAKER_01",
          words: [
            { word: "the", start: 2, end: 2.3, speaker: "SPEAKER_01" },
            { word: "clerk", start: 2.3, end: 3.1, speaker: "SPEAKER_01" },
            { word: "left.", start: 3.1, end: 4, speaker: "SPEAKER_01" },
          ],
        },
      ],
    };
    render(<Harness onState={capture} diarized transcript={t} />);

    // Open the find & replace row.
    fireEvent.click(screen.getByTestId("toggle-find"));
    const find = screen.getByTestId("find-input");
    const replace = screen.getByTestId("replace-input");
    fireEvent.change(find, { target: { value: "the" } });
    fireEvent.change(replace, { target: { value: "a" } });

    // Live count reflects both sentences (case-insensitive by default).
    expect(screen.getByTestId("find-count")).toHaveTextContent("2 matches");

    fireEvent.click(screen.getByTestId("replace-all"));

    // Rendered words changed across both sentences; captured state reflects it.
    const joined = latest.sentences
      .map((s) => s.words.map((w) => w.text).join(" "))
      .join(" | ");
    expect(joined).toBe("a witness arrived. | a clerk left.");
    expect(latest.sentences.every((s) => s.words[0]!.text === "a")).toBe(true);
  });

  it("opened from a search: Find holds the words and the row with them takes focus", async () => {
    render(
      <Editor
        state={loadTranscript(FIXTURE)}
        setState={() => {}}
        diarized
        openFind="OBJECT"
      />,
    );

    expect(screen.getByTestId("find-input")).toHaveValue("OBJECT");
    expect(screen.getByTestId("find-count")).toHaveTextContent("1 match");
    // The second sentence's text cell (row 1, column 2: time, speaker, text).
    await waitFor(() => expect(document.activeElement).toHaveAttribute("data-cell", "1:2"));
  });

  it("Find counts a match that is a whole sentence, which Replace all can't empty", () => {
    const words = [{ word: "Yes.", start: 0, end: 0.5 }];
    render(
      <Editor
        state={loadTranscript({ segments: [{ start: 0, end: 0.5, text: "Yes.", words }] })}
        setState={() => {}}
        openFind="Yes."
      />,
    );

    expect(screen.getByTestId("find-count")).toHaveTextContent("1 match");
    expect(screen.getByTestId("replace-all")).toBeDisabled();
  });

  it("undo button: disabled when canUndo=false, calls onUndo when enabled", () => {
    const onUndo = vi.fn();
    function H({ can }: { can: boolean }) {
      const [state, setState] = useState<EditorState>(() =>
        loadTranscript(FIXTURE),
      );
      return (
        <Editor
          state={state}
          diarized
          setState={setState}
          onUndo={onUndo}
          canUndo={can}
        />
      );
    }
    const { rerender } = render(<H can={false} />);
    expect(screen.getByTestId("undo")).toBeDisabled();

    rerender(<H can={true} />);
    fireEvent.click(screen.getByTestId("undo"));
    expect(onUndo).toHaveBeenCalled();
  });

  it.each([
    ["sentence", true, "sentence-sent-0"],
    ["paragraph", false, "paragraph"],
  ])("clicking inside an open %s editor does not toggle playback", (_, diarized, target) => {
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
    const { container } = render(
      <Harness onState={capture} diarized={diarized as boolean} audioSrc="clip.wav" />,
    );

    fireEvent.doubleClick(screen.getAllByTestId(target as string)[0]!);
    fireEvent.click(screen.getByTestId("edit-sent-0"));
    expect(play).not.toHaveBeenCalled();

    fireEvent.click(container.querySelector(".doc")!);
    expect(play).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["Word document (.docx)", "transcript_edited.docx"],
    ["Plain text (.txt)", "transcript_edited.txt"],
    ["Transcript data (.json)", "transcript_edited.json"],
  ])("Export menu: %s saves %s and closes the menu", async (label, fileName) => {
    vi.stubGlobal("URL", Object.assign(Object.create(URL), {
      createObjectURL: () => "blob:export",
      revokeObjectURL: () => {},
    }));
    const saved: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement,
    ) {
      saved.push(this.download);
    });
    render(<Harness onState={capture} />);

    fireEvent.click(screen.getByRole("button", { name: "Export" }));
    fireEvent.click(screen.getByRole("menuitem", { name: label }));

    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    await waitFor(() => expect(saved).toEqual([fileName]));
  });

  it("−5s / +5s move playback by five seconds and never before the start", () => {
    render(<Harness onState={capture} audioSrc="clip.wav" />);
    const audio = screen.getByTestId("audio") as HTMLAudioElement;
    const at = stubPosition(audio, 3);

    fireEvent.click(screen.getByRole("button", { name: "Forward 5 seconds" }));
    expect(at.position).toBe(8);

    at.position = 2;
    fireEvent.click(screen.getByRole("button", { name: "Back 5 seconds" }));
    expect(at.position).toBe(0);
  });

  it("says when the audio fails to load, and turns playback off", () => {
    render(<Harness onState={capture} diarized={false} audioSrc="clip.wav" />);

    fireEvent.error(screen.getByTestId("audio"));

    expect(screen.getByRole("status", { name: "Transcript playback" })).toHaveTextContent(
      "Folio couldn't play this file",
    );
    expect(screen.getByRole("button", { name: "Play (unavailable)" })).toBeDisabled();
    fireEvent.click(screen.getAllByTestId("word")[1]!);
    expect(
      screen.getByText(/Playback isn't available for this transcript/),
    ).toBeInTheDocument();
  });

  it("find & replace: the match count is a status that says 1 match or N matches", () => {
    const t: Transcript = {
      segments: [
        {
          start: 0,
          end: 3,
          text: "The witness saw the clerk.",
          words: [
            { word: "The", start: 0, end: 0.4 },
            { word: "witness", start: 0.4, end: 1 },
            { word: "saw", start: 1, end: 1.5 },
            { word: "the", start: 1.5, end: 2 },
            { word: "clerk.", start: 2, end: 3 },
          ],
        },
      ],
    };
    render(<Harness onState={capture} diarized={false} transcript={t} />);
    fireEvent.click(screen.getByTestId("toggle-find"));
    const find = screen.getByRole("textbox", { name: "Find" });

    fireEvent.change(find, { target: { value: "witness" } });
    expect(screen.getByRole("status")).toHaveTextContent("1 match");

    fireEvent.change(find, { target: { value: "the" } });
    expect(screen.getByRole("status")).toHaveTextContent("2 matches");
  });

  it("find & replace: “Also fix in future transcripts” saves the pair with Replace all, then unticks", async () => {
    const t: Transcript = {
      segments: [
        {
          start: 0,
          end: 3,
          text: "Thanks, Ms Ocafor. Ocafor signed.",
          words: [
            { word: "Thanks,", start: 0, end: 0.5 },
            { word: "Ms", start: 0.5, end: 0.8 },
            { word: "Ocafor.", start: 0.8, end: 1.5 },
            { word: "Ocafor", start: 1.5, end: 2.2 },
            { word: "signed.", start: 2.2, end: 3 },
          ],
        },
      ],
    };
    const onAddFix = vi.fn().mockResolvedValue(undefined);
    render(<Harness onState={capture} diarized={false} transcript={t} onAddFix={onAddFix} />);
    fireEvent.click(screen.getByTestId("toggle-find"));
    const box = screen.getByRole("checkbox", { name: "Also fix in future transcripts" });
    expect(box).not.toBeChecked();
    expect(box).toBeDisabled();

    fireEvent.change(screen.getByRole("textbox", { name: "Find" }), {
      target: { value: "Ocafor" },
    });
    expect(box).toBeDisabled();
    fireEvent.change(screen.getByRole("textbox", { name: "Replace with" }), {
      target: { value: "Okafor" },
    });
    expect(box).toBeDisabled();
    fireEvent.click(screen.getByRole("checkbox", { name: "Whole word" }));
    expect(box).toBeEnabled();
    expect(box).not.toBeChecked();

    fireEvent.click(box);
    fireEvent.click(screen.getByTestId("replace-all"));

    expect(onAddFix).toHaveBeenCalledTimes(1);
    expect(onAddFix).toHaveBeenCalledWith("Ocafor", "Okafor");
    expect(
      await screen.findByText("Replaced 2. Added “Ocafor → Okafor” to your vocabulary."),
    ).toBeInTheDocument();
    expect(box).not.toBeChecked();
  });

  it("find & replace: a fix written with a full stop is reported without a second one", async () => {
    render(<Harness onState={capture} diarized={false} onAddFix={vi.fn().mockResolvedValue(undefined)} />);
    fireEvent.click(screen.getByTestId("toggle-find"));
    fireEvent.change(screen.getByRole("textbox", { name: "Find" }), { target: { value: "witness" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Replace with" }), {
      target: { value: "Witness." },
    });
    fireEvent.click(screen.getByRole("checkbox", { name: "Whole word" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Also fix in future transcripts" }));
    fireEvent.click(screen.getByTestId("replace-all"));

    expect(
      await screen.findByText("Replaced 1. Added “witness → Witness.” to your vocabulary."),
    ).toBeInTheDocument();
  });

  it("find & replace: clearing a field unticks “Also fix in future transcripts” for good", async () => {
    const onAddFix = vi.fn().mockResolvedValue(undefined);
    render(<Harness onState={capture} diarized={false} onAddFix={onAddFix} />);
    fireEvent.click(screen.getByTestId("toggle-find"));
    const find = screen.getByRole("textbox", { name: "Find" });
    const replace = screen.getByRole("textbox", { name: "Replace with" });
    const box = screen.getByRole("checkbox", { name: "Also fix in future transcripts" });
    fireEvent.change(find, { target: { value: "witness" } });
    fireEvent.change(replace, { target: { value: "Witness" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "Whole word" }));
    fireEvent.click(box);
    expect(box).toBeChecked();

    fireEvent.change(replace, { target: { value: "" } });
    expect(box).not.toBeChecked();
    fireEvent.change(replace, { target: { value: "witnesses" } });
    expect(box).not.toBeChecked();

    fireEvent.click(screen.getByTestId("replace-all"));
    expect(await screen.findByText("Replaced 1 in this transcript.")).toBeInTheDocument();
    expect(onAddFix).not.toHaveBeenCalled();
  });

  it("find & replace: “Also fix in future transcripts” needs Whole word on and Match case off, as new transcripts match that way", () => {
    render(<Harness onState={capture} diarized={false} onAddFix={vi.fn().mockResolvedValue(undefined)} />);
    fireEvent.click(screen.getByTestId("toggle-find"));
    fireEvent.change(screen.getByRole("textbox", { name: "Find" }), { target: { value: "witness" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Replace with" }), {
      target: { value: "Witness" },
    });
    const box = screen.getByRole("checkbox", { name: "Also fix in future transcripts" });
    const whole = screen.getByRole("checkbox", { name: "Whole word" });
    const matchCase = screen.getByRole("checkbox", { name: "Match case" });
    expect(box).toBeDisabled();
    expect(box).toHaveAccessibleDescription(
      "New transcripts match whole words and ignore capitals, so to save this pair, turn on Whole word.",
    );

    fireEvent.click(whole);
    expect(box).toBeEnabled();
    expect(box).toHaveAccessibleDescription(
      "Adds “witness → Witness” to your vocabulary, so new transcripts get it right. They match whole words and ignore capitals.",
    );

    fireEvent.click(box);
    fireEvent.click(matchCase);
    expect(box).toBeDisabled();
    expect(box).not.toBeChecked();
    expect(box).toHaveAccessibleDescription(
      "New transcripts match whole words and ignore capitals, so to save this pair, turn off Match case.",
    );

    fireEvent.click(matchCase);
    expect(box).toBeEnabled();
    expect(box).not.toBeChecked();
  });

  it("the playback slider says its position as minutes and seconds", async () => {
    render(<Harness onState={capture} audioSrc="clip.wav" />);
    const audio = screen.getByTestId("audio") as HTMLAudioElement;
    Object.defineProperty(audio, "duration", { configurable: true, get: () => 60 });
    Object.defineProperty(audio, "currentTime", {
      configurable: true,
      get: () => 5,
      set: () => {},
    });

    // What a browser fires once it knows the length, in this order.
    fireEvent.durationChange(audio);
    fireEvent.loadedMetadata(audio);

    await waitFor(() =>
      expect(screen.getByRole("slider", { name: "Playback position" })).toHaveAttribute(
        "aria-valuetext",
        "0:05 of 1:00",
      ),
    );
  });

  // NOTE: rAF karaoke highlight, audio play/pause, Space play/pause, click-to-
  // pause, and the Follow auto-scroll are NOT jsdom-testable (no real <audio> /
  // layout / scroll). They are verified manually via `npm run tauri dev`. Undo/
  // redo stack correctness is covered by history.test.ts.
});

/** What the editor last told the screen reader. */
function announced(): string {
  return screen.getByTestId("editor-announcer").textContent ?? "";
}

/** Let a second pass, as an announcement waits for the focus move (fake timers). */
function aSecondLater(): void {
  act(() => {
    vi.advanceTimersByTime(1000);
  });
}

afterEach(() => {
  vi.useRealTimers();
});

/** Press a key on whatever has focus. */
function press(
  key: string,
  init: { shiftKey?: boolean; ctrlKey?: boolean; metaKey?: boolean } = {},
): void {
  fireEvent.keyDown(document.activeElement!, { key, ...init });
}

/** In the open editor named `label`, put the cursor before `text` and press Shift+Enter. */
function splitBefore(label: string, text: string): void {
  const box = screen.getByRole("textbox", { name: label }) as HTMLTextAreaElement;
  const at = box.value.indexOf(text);
  box.setSelectionRange(at, at);
  fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
}

/** Press Enter on the Join cell of paragraph row `row` (counted from 0). */
function joinRow(row: number): void {
  const rows = within(screen.getByRole("grid")).getAllByRole("row");
  within(rows[row]!).getByRole("gridcell", { name: "Join with the next paragraph" }).focus();
  press("Enter");
}

describe("Editor paragraphs", () => {
  const capture = () => {};

  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it("Shift-clicking a word in the middle of a paragraph starts a new paragraph there", () => {
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    expect(paragraphTexts()).toEqual([
      "The witness arrived late.",
      "She paid the deposit in March. So the next step is a letter.",
      "We will write today.",
    ]);

    const deposit = within(screen.getAllByTestId("paragraph")[1]!).getByText("deposit");
    fireEvent.click(deposit, { shiftKey: true });

    expect(paragraphTexts()).toEqual([
      "The witness arrived late.",
      "She paid the",
      "deposit in March. So the next step is a letter.",
      "We will write today.",
    ]);
  });

  it("the transcript is one Tab stop; arrows, Home and End move between its cells", () => {
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    const grid = screen.getByRole("grid", { name: "Transcript, 3 paragraphs" });
    const tabStops = () =>
      Array.from(grid.querySelectorAll<HTMLElement>("*")).filter((el) => el.tabIndex >= 0);
    expect(tabStops()).toHaveLength(1);
    expect(tabStops()[0]).toBe(screen.getAllByTestId("paragraph")[0]);

    tabStops()[0]!.focus();
    press("ArrowDown");
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[1]);
    expect(tabStops()).toEqual([document.activeElement]);

    const rows = within(grid).getAllByRole("row");
    press("ArrowRight");
    expect(document.activeElement).toBe(
      within(rows[1]!).getByRole("gridcell", { name: "Join with the next paragraph" }),
    );
    press("Home");
    expect(document.activeElement).toBe(
      within(rows[1]!).getByRole("gridcell", { name: "0:02, play from here" }),
    );
    press("End", { ctrlKey: true });
    expect(document.activeElement).toBe(
      within(rows[2]!).getByRole("gridcell", { name: "0:07, play from here" }),
    );
  });

  it("Cmd+← and Cmd+→ go to the first and last cell in a row, as on a Mac", () => {
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    const rows = within(screen.getByRole("grid")).getAllByRole("row");
    within(rows[1]!).getByRole("gridcell", { name: "0:02, play from here" }).focus();

    press("ArrowRight", { metaKey: true });
    expect(document.activeElement).toBe(
      within(rows[1]!).getByRole("gridcell", { name: "Join with the next paragraph" }),
    );
    press("ArrowLeft", { metaKey: true });
    expect(document.activeElement).toBe(
      within(rows[1]!).getByRole("gridcell", { name: "0:02, play from here" }),
    );
  });

  it("Cmd+↓ and Cmd+↑ go to the last and first paragraph, as on a Mac", () => {
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    screen.getAllByTestId("paragraph")[0]!.focus();

    press("ArrowDown", { metaKey: true });
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[2]);
    press("ArrowUp", { metaKey: true });
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[0]);
  });

  it("Enter on a paragraph's text edits it; Enter saves, returns focus and says so", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    screen.getAllByTestId("paragraph")[1]!.focus();
    press("Enter");

    const box = screen.getByRole("textbox", { name: "Edit paragraph 2" }) as HTMLTextAreaElement;
    expect(box.value).toBe("She paid the deposit in March. So the next step is a letter.");
    fireEvent.change(box, {
      target: { value: "She paid the deposit in April. So the next step is a letter." },
    });
    fireEvent.keyDown(box, { key: "Enter" });

    expect(paragraphTexts()).toEqual([
      "The witness arrived late.",
      "She paid the deposit in April. So the next step is a letter.",
      "We will write today.",
    ]);
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[1]);
    aSecondLater();
    expect(announced()).toBe("Paragraph 2 updated");
  });

  it("Esc closes the editor without changing anything and returns focus to the text", () => {
    const setState = vi.fn();
    render(<Editor state={loadTranscript(PARAS)} setState={setState} />);
    screen.getAllByTestId("paragraph")[1]!.focus();
    press("Enter");

    const box = screen.getByRole("textbox", { name: "Edit paragraph 2" });
    fireEvent.change(box, { target: { value: "Something else entirely." } });
    fireEvent.keyDown(box, { key: "Escape" });

    expect(screen.queryByRole("textbox", { name: "Edit paragraph 2" })).toBeNull();
    expect(setState).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[1]);
  });

  it("Shift+Enter splits the paragraph before the word at the cursor", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    screen.getAllByTestId("paragraph")[1]!.focus();
    press("Enter");

    splitBefore("Edit paragraph 2", "So the");

    expect(paragraphTexts()).toEqual([
      "The witness arrived late.",
      "She paid the deposit in March.",
      "So the next step is a letter.",
      "We will write today.",
    ]);
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[2]);
    // Not yet: VoiceOver would drop it, reading the newly focused paragraph instead.
    expect(announced()).toBe("");
    aSecondLater();
    expect(announced()).toBe("Split into paragraphs 2 and 3");
  });

  it("waits again if focus moves before it has spoken", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);

    joinRow(1);
    act(() => {
      vi.advanceTimersByTime(600);
    });
    press("ArrowUp");
    act(() => {
      vi.advanceTimersByTime(600);
    });

    expect(announced()).toBe("");
    aSecondLater();
    expect(announced()).toBe("Joined paragraphs 2 and 3");
  });

  it("says every change made before it could speak, not only the last", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);

    joinRow(1);
    joinRow(0);

    aSecondLater();
    expect(announced()).toBe("Joined paragraphs 2 and 3. Joined paragraphs 1 and 2");
  });

  it("doesn't say a change undone before it could, but still says the one before it", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);

    joinRow(1);
    joinRow(0);
    press("z", { ctrlKey: true });

    expect(paragraphTexts()).toHaveLength(2);
    aSecondLater();
    expect(announced()).toBe("Joined paragraphs 2 and 3");
  });

  it("splitting a paragraph without changing its words keeps its sentences", () => {
    render(<Harness onState={capture} diarized={false} transcript={NO_PAUSES} />);
    screen.getAllByTestId("paragraph")[0]!.focus();
    press("Enter");

    splitBefore("Edit paragraph 1", "Four.");

    // As Shift-clicking "Four." does: six sentences at most in a paragraph.
    expect(paragraphTexts()).toEqual([
      "One. Two. Three.",
      "Four. Five. Six. Seven. Eight. Nine.",
      "Ten. Eleven. Twelve.",
    ]);
  });

  it("undoing a split puts focus on the paragraph that was split", () => {
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    screen.getAllByTestId("paragraph")[1]!.focus();
    press("Enter");
    splitBefore("Edit paragraph 2", "So the");
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[2]);

    press("z", { ctrlKey: true });

    expect(screen.getAllByTestId("paragraph")).toHaveLength(3);
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[1]);
  });

  it("Shift+Enter with the cursor before the first word splits nothing and says why", () => {
    const setState = vi.fn();
    render(<Editor state={loadTranscript(PARAS)} setState={setState} />);
    screen.getAllByTestId("paragraph")[1]!.focus();
    press("Enter");

    const box = screen.getByRole("textbox", { name: "Edit paragraph 2" }) as HTMLTextAreaElement;
    box.setSelectionRange(0, 0);
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });

    expect(setState).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "Edit paragraph 2" })).toBe(box);
    expect(announced()).toBe("Put the cursor between two words to split");
  });

  it("Enter on Join joins a paragraph with the next and keeps focus on its text", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} diarized={false} transcript={PARAS} />);
    joinRow(0);

    expect(paragraphTexts()).toEqual([
      "The witness arrived late. She paid the deposit in March. So the next step is a letter.",
      "We will write today.",
    ]);
    aSecondLater();
    expect(announced()).toBe("Joined paragraphs 1 and 2");
    expect(document.activeElement).toBe(screen.getAllByTestId("paragraph")[0]);
  });

  it("Enter on a paragraph's time plays from its first word", () => {
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    render(<Harness onState={capture} diarized={false} transcript={PARAS} audioSrc="clip.wav" />);
    const audio = screen.getByTestId("audio") as HTMLAudioElement;
    const at = stubPosition(audio, 0);

    const rows = within(screen.getByRole("grid")).getAllByRole("row");
    within(rows[1]!).getByRole("gridcell", { name: "0:02, play from here" }).focus();
    press("Enter");

    expect(at.position).toBe(2.6);
    expect(play).toHaveBeenCalledTimes(1);
  });
});

describe("Editor speaker labels", () => {
  let latest: EditorState;
  const capture = (s: EditorState) => {
    latest = s;
  };

  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it("gives speakers their colours in order: blue first, then ochre", () => {
    render(<Harness onState={capture} />);

    expect(screen.getByRole("button", { name: "SPEAKER_00" })).toHaveStyle({
      backgroundColor: "#2B5C9E",
    });
    expect(screen.getByRole("button", { name: "SPEAKER_01" })).toHaveStyle({
      backgroundColor: "#8A6300",
    });
  });

  it("names a turn's later sentence after its speaker, with no ditto mark", () => {
    render(<Harness onState={capture} transcript={TURN} />);

    expect(screen.getAllByRole("button", { name: "SPEAKER_00" })).toHaveLength(2);
    expect(screen.queryByText("″")).toBeNull();
  });

  it("the speaker menu gives one sentence to another speaker and says so", () => {
    vi.useFakeTimers();
    render(<Harness onState={capture} />);
    const rows = within(screen.getByRole("grid", { name: "Transcript, 2 sentences" })).getAllByRole(
      "row",
    );
    const speaker = within(rows[1]!).getByRole("button", { name: "SPEAKER_01" });
    expect(speaker).toHaveAttribute("aria-haspopup", "menu");

    speaker.focus();
    press("Enter");
    const menu = screen.getByRole("menu", { name: "Speaker for this sentence" });
    const first = within(menu).getByRole("menuitemradio", { name: "SPEAKER_00" });
    expect(document.activeElement).toBe(first);
    fireEvent.click(first);

    expect(latest.sentences.map((s) => s.words.map((w) => w.speaker))).toEqual([
      ["SPEAKER_00", "SPEAKER_00", "SPEAKER_00"],
      ["SPEAKER_00", "SPEAKER_00", "SPEAKER_00"],
    ]);
    expect(screen.queryByRole("menu")).toBeNull();
    aSecondLater();
    expect(announced()).toBe("Sentence 2 is now SPEAKER_00");
    expect(document.activeElement).toBe(
      within(rows[1]!).getByRole("button", { name: "SPEAKER_00" }),
    );
  });

  it("Esc closes the speaker menu without a change and returns focus to the speaker", () => {
    const setState = vi.fn();
    render(<Editor state={loadTranscript(FIXTURE)} setState={setState} diarized />);
    const speaker = screen.getByRole("button", { name: "SPEAKER_01" });
    speaker.focus();
    press("Enter");
    expect(screen.getByRole("menu", { name: "Speaker for this sentence" })).toBeInTheDocument();

    press("Escape");

    expect(screen.queryByRole("menu")).toBeNull();
    expect(setState).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(speaker);
  });

  it("splitting a sentence where the speaker changes keeps who said each half", () => {
    render(<Harness onState={capture} transcript={TWO_VOICES} />);
    screen.getByTestId("sentence-sent-0").focus();
    press("Enter");

    splitBefore("Edit sentence 1", "yes");

    expect(latest.sentences.map((s) => s.words.map((x) => [x.text, x.speaker]))).toEqual([
      [["You", "SPEAKER_00"], ["signed", "SPEAKER_00"]],
      [["yes", "SPEAKER_01"], ["did.", "SPEAKER_01"]],
    ]);
  });

  it("choosing a speaker gives them every word of a sentence two people were labelled in", () => {
    render(<Harness onState={capture} transcript={TWO_VOICES} />);
    screen.getByRole("button", { name: "SPEAKER_00" }).focus();
    press("Enter");
    // The sentence already shows SPEAKER_00, who was given its first words only.
    fireEvent.click(screen.getByRole("menuitemradio", { name: "SPEAKER_00" }));

    expect(latest.sentences.map((s) => s.words.map((x) => x.speaker))).toEqual([
      ["SPEAKER_00", "SPEAKER_00", "SPEAKER_00", "SPEAKER_00"],
    ]);
  });

  it("undo closes an open speaker menu, so it can't act on another sentence", () => {
    render(<Harness onState={capture} />);
    screen.getByTestId("sentence-sent-0").focus();
    press("Enter");
    splitBefore("Edit sentence 1", "arrived");
    // The menu of the sentence the split made, which undo takes away.
    press("ArrowLeft");
    press("Enter");
    expect(screen.getByRole("menu", { name: "Speaker for this sentence" })).toBeInTheDocument();

    press("z", { ctrlKey: true });

    expect(latest.sentences).toHaveLength(2);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "SPEAKER_00" }));
  });

  it("Space on a speaker plays, as on every other cell, and leaves the menu closed", async () => {
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    render(<Harness onState={capture} audioSrc="clip.wav" />);
    screen.getByRole("button", { name: "SPEAKER_01" }).focus();

    await userEvent.keyboard(" ");

    expect(play).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("Rename… in the speaker menu renames that speaker everywhere", () => {
    vi.useFakeTimers();
    // SPEAKER_00 speaks, then SPEAKER_01, then SPEAKER_00 again.
    const t: Transcript = {
      segments: [
        ...FIXTURE.segments,
        {
          start: 4,
          end: 5,
          text: "And again.",
          speaker: "SPEAKER_00",
          words: [
            { word: "And", start: 4, end: 4.4, speaker: "SPEAKER_00" },
            { word: "again.", start: 4.4, end: 5, speaker: "SPEAKER_00" },
          ],
        },
      ],
    };
    render(<Harness onState={capture} transcript={t} />);
    const rows = within(screen.getByRole("grid")).getAllByRole("row");
    within(rows[0]!).getByRole("button", { name: "SPEAKER_00" }).focus();
    press("Enter");
    fireEvent.click(screen.getByRole("menuitem", { name: "Rename SPEAKER_00…" }));

    const input = screen.getByRole("textbox", { name: "Rename SPEAKER_00" }) as HTMLInputElement;
    expect(input.value).toBe("SPEAKER_00");
    fireEvent.change(input, { target: { value: "Counsel" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(screen.getAllByRole("button", { name: "Counsel" })).toHaveLength(2);
    expect(screen.getAllByRole("button", { name: "SPEAKER_01" })).toHaveLength(1);
    aSecondLater();
    expect(announced()).toBe("Renamed to Counsel");
    expect(document.activeElement).toBe(within(rows[0]!).getByRole("button", { name: "Counsel" }));
  });
});

describe("Export", () => {
  it("opens on Word document, moves with the arrow keys, and closes back to Export", () => {
    render(<Editor state={loadTranscript(PARAS)} setState={() => {}} />);
    const exportButton = screen.getByRole("button", { name: "Export" });

    fireEvent.click(exportButton);
    expect(screen.getByRole("menuitem", { name: "Word document (.docx)" })).toHaveFocus();

    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(screen.getByRole("menuitem", { name: "Plain text (.txt)" })).toHaveFocus();

    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(exportButton).toHaveFocus();
  });
});
