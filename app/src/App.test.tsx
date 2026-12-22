import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { Transcript } from "@core/types";
import { loadTranscript } from "@core/editor";

const invokeMock = vi.fn();
const openMock = vi.fn();
const listenMock = vi.fn();
// What the page tells the backend.
const emitMock = vi.fn((..._args: unknown[]) => Promise.resolve());
let deleteTranscriptReport: { deleted: string[]; failed: unknown[] };
let pickRecording: () => Promise<unknown>;
let saveSession: () => Promise<unknown>;
let transcribe: () => Promise<unknown>;
let sessions: unknown[];
let startRecording: () => Promise<unknown>;
let discardRecording: () => Promise<unknown>;
let stopRecording: () => Promise<unknown>;
let interrupted: unknown[];
let recoverRecording: () => Promise<unknown>;
let openInterrupted: () => Promise<unknown>;
let loadSession: () => Promise<unknown>;
let deleteInterrupted: () => Promise<unknown>;
let saveNotes: () => Promise<unknown>;
let forgetNotes: () => Promise<unknown>;
let modelPacks: unknown[];
let deviceProfile: () => Promise<unknown>;
let recordingDuration: () => Promise<unknown>;
let encryptionStatus: { state: string; detail: string };
let microphones: unknown;
// Event handlers registered through `listen`, so tests can emit backend events.
let handlers: Record<string, (event: { payload: unknown }) => void>;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: unknown[]) => listenMock(...args),
  emit: (...args: unknown[]) => emitMock(...args),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openMock(...args),
}));
// The title bar (Windows only) controls the window; jsdom has none.
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    minimize: () => Promise.resolve(),
    toggleMaximize: () => Promise.resolve(),
    close: () => Promise.resolve(),
    isMaximized: () => Promise.resolve(false),
    onResized: () => Promise.resolve(() => {}),
  }),
}));

import App from "./App";

const SAVE_FAILED =
  "Local save failed. Your edits are still on screen, and Folio tries again after your next edit.";

const transcript: Transcript = {
  segments: [
    {
      start: 0,
      end: 2,
      text: "The local transcript is ready.",
      words: [
        { word: "The", start: 0, end: 0.2 },
        { word: "local", start: 0.2, end: 0.5 },
        { word: "transcript", start: 0.5, end: 1 },
        { word: "is", start: 1, end: 1.2 },
        { word: "ready.", start: 1.2, end: 2 },
      ],
    },
  ],
};

const ESSENTIALS = {
  tier: "essentials",
  reason: "7.7 GB of memory, under the 12 GB of the next group.",
  ramGb: 7.7,
  cpu: "Intel(R) Core(TM) i5-8265U CPU @ 1.60GHz",
  cores: 4,
  npu: null,
  minutesPerHour: 15,
  measured: false,
  microphone: { name: "Microphone Array (Realtek(R) Audio)", processing: "bypassable" },
};
const STANDARD = {
  tier: "standard",
  reason: "15.6 GB of memory.",
  ramGb: 15.6,
  cpu: "Intel(R) Core(TM) Ultra 5 225U",
  cores: 12,
  npu: "Intel(R) AI Boost",
  minutesPerHour: 6,
  measured: false,
  microphone: { name: "Microphone Array (Realtek(R) Audio)", processing: "bypassable" },
};

const BUILT_IN_MIC = { id: "coreaudio:BuiltInMicrophoneDevice", name: "MacBook Pro Microphone" };
const JABRA = { id: "coreaudio:00-11-22:input", name: "Jabra Speak 510" };

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  listenMock.mockReset();
  emitMock.mockClear();
  openMock.mockResolvedValue("/recordings/interview.wav");
  handlers = {};
  listenMock.mockImplementation((name: string, handler: (event: { payload: unknown }) => void) => {
    handlers[name] = handler;
    return Promise.resolve(() => {
      if (handlers[name] === handler) delete handlers[name];
    });
  });
  discardRecording = () => Promise.resolve();
  stopRecording = () => Promise.resolve({ transcript, speakersLabelled: false, note: null });
  startRecording = () =>
    Promise.resolve({ audioPath: "/library/recordings/Recording 2026-11-10 14-03-22.wav" });
  deleteTranscriptReport = { deleted: ["/recordings/interview.wav"], failed: [] };
  pickRecording = () => Promise.resolve(["/recordings/interview.wav"]);
  saveSession = () => Promise.resolve();
  transcribe = () => Promise.resolve({ transcript, speakersLabelled: false, note: null });
  sessions = [];
  interrupted = [];
  recoverRecording = () => Promise.resolve({ notes: "Client agreed to mediation." });
  openInterrupted = () =>
    Promise.resolve({ transcript, speakersLabelled: false, note: null, joins: [], recordedSec: 1443 });
  loadSession = () => Promise.resolve({ session: SECOND_SESSION, audioAvailable: true });
  deleteInterrupted = () => Promise.resolve();
  saveNotes = () => Promise.resolve();
  forgetNotes = () => Promise.resolve();
  deviceProfile = () => Promise.resolve(STANDARD);
  recordingDuration = () => Promise.resolve(2892);
  encryptionStatus = { state: "encrypted", detail: "test volume" };
  microphones = { defaultName: "MacBook Pro Microphone", connected: [BUILT_IN_MIC, JABRA], chosen: null };
  modelPacks = [
    {
      dir: "asr-small-en",
      id: "asr-whisper-small.en",
      version: "1.0.0",
      engine: "sherpa-onnx",
      task: "asr",
      attribution: "OpenAI Whisper",
      verified: true,
      reason: null,
    },
  ];
  invokeMock.mockImplementation((command: string) => {
    switch (command) {
      case "volume_encryption_status":
        return Promise.resolve(encryptionStatus);
      case "list_model_packs":
        return Promise.resolve(modelPacks);
      case "debug_asr_model_override":
        return Promise.resolve(null);
      case "list_sessions":
        return Promise.resolve(sessions);
      case "load_session":
        return loadSession();
      case "pick_recordings":
        return pickRecording();
      case "transcribe":
        return transcribe();
      case "save_session":
        return saveSession();
      case "delete_transcript":
        return Promise.resolve(deleteTranscriptReport);
      case "delete_session":
        return Promise.resolve();
      case "prepare_speech_model":
        return Promise.resolve();
      case "start_recording":
        return startRecording();
      case "pause_recording":
      case "resume_recording":
        return Promise.resolve();
      case "discard_recording":
        return discardRecording();
      case "stop_recording":
        return stopRecording();
      case "save_recording_notes":
        return saveNotes();
      case "forget_recording_notes":
        return forgetNotes();
      case "list_interrupted_recordings":
        return Promise.resolve(interrupted);
      case "recover_recording":
        return recoverRecording();
      case "open_interrupted_recording":
        return openInterrupted();
      case "delete_interrupted_recording":
        return deleteInterrupted();
      case "quit_app":
      case "quit_now":
        return Promise.resolve();
      case "device_profile":
        return deviceProfile();
      case "recording_duration":
        return recordingDuration();
      case "list_microphones":
        return Promise.resolve(microphones);
      case "sweep_old_recordings":
        return Promise.resolve(0);
      case "get_recording_cleanup":
        return Promise.resolve(null);
      case "set_microphone":
        return Promise.resolve();
      default:
        throw new Error(`unexpected command ${command}`);
    }
  });
});

async function importAndCreate(): Promise<void> {
  await screen.findByText("Import your first recording");
  fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
  fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
  fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));
  await screen.findByTestId("paragraph");
}

const SECOND_SESSION = {
  id: "second",
  createdAt: "2026-11-01T09:00:00Z",
  updatedAt: "2026-11-01T09:00:00Z",
  audioPath: "/recordings/second.wav",
  audioFilename: "second.wav",
  diarized: false,
  segments: 1,
  editorState: loadTranscript({
    segments: [
      {
        start: 0,
        end: 1,
        text: "Second recording.",
        words: [
          { word: "Second", start: 0, end: 0.5 },
          { word: "recording.", start: 0.5, end: 1 },
        ],
      },
    ],
  }),
};

function savedTexts(): string[] {
  return invokeMock.mock.calls
    .filter(([command]) => command === "save_session")
    .map(([, args]) =>
      (args as { session: { editorState: { sentences: { words: { text: string }[] }[] } } })
        .session.editorState.sentences.flatMap((s) => s.words.map((w) => w.text))
        .join(" "),
    );
}

function savedNotes(): (string | undefined)[] {
  return invokeMock.mock.calls
    .filter(([command]) => command === "save_session")
    .map(([, args]) => (args as { session: { notes?: string } }).session.notes);
}

function correctTo(text: string): void {
  fireEvent.doubleClick(screen.getByTestId("paragraph"));
  const editor = screen.getByTestId("edit-sent-0");
  fireEvent.change(editor, { target: { value: text } });
  fireEvent.blur(editor);
}

async function startRecordingFromSidebar(): Promise<void> {
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Start recording" }));
  await screen.findByText("Recording");
}

function emit(name: string, payload: unknown = null): void {
  act(() => handlers[name]!({ payload }));
}

afterEach(() => {
  vi.useRealTimers();
});

describe("App import flow", () => {
  it("opens a recording, transcribes it with the installed model, and renders the editor", async () => {
    render(<App />);
    await screen.findByText("Import your first recording");

    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    const choose = await screen.findByRole("button", { name: "Choose recordings…" });
    fireEvent.click(choose);
    fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));

    expect(await screen.findByTestId("paragraph")).toHaveTextContent(
      "The local transcript is ready.",
    );
    expect(invokeMock).toHaveBeenCalledWith("pick_recordings");
    expect(openMock).not.toHaveBeenCalled();
    expect(invokeMock).toHaveBeenCalledWith("transcribe", {
      path: "/recordings/interview.wav",
      diarize: false,
      numSpeakers: undefined,
      model: "small.en",
    });
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "save_session",
        expect.objectContaining({ session: expect.any(Object) }),
      ),
    );
  });

  it("deletes transcript audio by backend-owned session id, not a renderer path", async () => {
    render(<App />);
    await importAndCreate();
    const saveCall = invokeMock.mock.calls.find(([command]) => command === "save_session");
    const sessionId = saveCall?.[1]?.session?.id;
    expect(sessionId).toEqual(expect.any(String));

    fireEvent.click(screen.getByTestId("delete-transcript"));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("delete_transcript", { id: sessionId }),
    );
    expect(invokeMock).not.toHaveBeenCalledWith(
      "delete_transcript",
      expect.objectContaining({ paths: expect.anything() }),
    );
    expect(invokeMock).not.toHaveBeenCalledWith("delete_session", expect.anything());
  });

  it("keeps the transcript when source-audio deletion reports a failure", async () => {
    deleteTranscriptReport = {
      deleted: [],
      failed: [{ path: "/recordings/interview.wav", error: "locked" }],
    };

    render(<App />);
    await importAndCreate();
    fireEvent.click(screen.getByTestId("delete-transcript"));

    expect(await screen.findByText(/source audio could not be deleted/i)).toBeInTheDocument();
    expect(screen.getByTestId("paragraph")).toHaveTextContent("The local transcript is ready.");
    expect(invokeMock).not.toHaveBeenCalledWith("delete_session", expect.anything());
  });

  it("reports backend picker errors instead of leaving an unhandled rejection", async () => {
    pickRecording = () => Promise.reject(new Error("registry unavailable"));

    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));

    expect(await screen.findByText(/registry unavailable/i)).toBeInTheDocument();
  });

  it("waits for Create transcript before transcribing the chosen recording", async () => {
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));

    expect(await screen.findByText("interview.wav")).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("transcribe", expect.anything());

    fireEvent.click(screen.getByRole("button", { name: "Create transcript" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "transcribe",
        expect.objectContaining({ path: "/recordings/interview.wav" }),
      ),
    );
  });

  it("titles the draft with the recording name and shows it was saved locally", async () => {
    render(<App />);
    await importAndCreate();

    expect(screen.getByRole("heading", { name: "interview" })).toBeInTheDocument();
    expect(await screen.findByText("Saved locally")).toBeInTheDocument();
  });

  it("shows a failed local save in the header", async () => {
    saveSession = () => Promise.reject(new Error("disk full"));

    render(<App />);
    await importAndCreate();

    await waitFor(() => expect(screen.getByTestId("save-error")).toHaveTextContent(SAVE_FAILED));
  });

  it("announces a failed local save to screen readers", async () => {
    saveSession = () => Promise.reject(new Error("disk full"));

    render(<App />);
    await importAndCreate();

    expect(await screen.findByText(SAVE_FAILED, { selector: '[role="status"]' })).toBeInTheDocument();
  });

  it("announces a failed save again when the retry after the next edit also fails", async () => {
    saveSession = () => Promise.reject(new Error("disk full"));

    render(<App />);
    await importAndCreate();
    const region = await screen.findByText(SAVE_FAILED, { selector: '[role="status"]' });
    // A screen reader announces a live region when its text changes.
    const announced: string[] = [];
    new MutationObserver(() => announced.push(region.textContent ?? "")).observe(region, {
      childList: true,
      characterData: true,
      subtree: true,
    });

    fireEvent.doubleClick(screen.getByTestId("paragraph"));
    const editor = screen.getByTestId("edit-sent-0");
    fireEvent.change(editor, { target: { value: "The corrected transcript." } });
    fireEvent.blur(editor);

    await waitFor(() => expect(announced).toContain(SAVE_FAILED));
  });

  it("shows no encryption notice where the check is unsupported", async () => {
    encryptionStatus = {
      state: "unsupported",
      detail: "encryption status check is only available on Windows",
    };

    render(<App />);
    // Let the launch checks answer before looking for the notice.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    // The backend finds the library's drive itself, so the check takes no path.
    expect(invokeMock).toHaveBeenCalledWith("volume_encryption_status");
    expect(screen.queryByTestId("encryption-warning")).not.toBeInTheDocument();
  });

  it("shows the encryption notice when the volume is not encrypted", async () => {
    encryptionStatus = { state: "unencrypted", detail: "C: is not BitLocker-encrypted" };

    render(<App />);

    expect(await screen.findByTestId("encryption-warning")).toHaveTextContent(
      "This volume is not confirmed BitLocker-encrypted.",
    );
  });

  it("saves a fresh correction before Import another clears it", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    invokeMock.mockClear();

    fireEvent.doubleClick(screen.getByTestId("paragraph"));
    const editor = screen.getByTestId("edit-sent-0");
    fireEvent.change(editor, { target: { value: "The corrected transcript." } });
    fireEvent.blur(editor);
    fireEvent.click(screen.getByRole("button", { name: "Import another" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "save_session",
        expect.objectContaining({
          session: expect.objectContaining({
            editorState: expect.objectContaining({
              sentences: [
                expect.objectContaining({
                  words: expect.arrayContaining([
                    expect.objectContaining({ text: "corrected" }),
                  ]),
                }),
              ],
            }),
          }),
        }),
      ),
    );
  });

  it("shows when an edit was saved, in 24-hour time", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 11, 18, 9, 41));
    render(<App />);
    await importAndCreate();
    await waitFor(() =>
      expect(screen.getByTestId("save-status")).toHaveTextContent("Saved locally · 09:41"),
    );

    // Later, so the time shown can only come from the edit's save.
    vi.setSystemTime(new Date(2026, 11, 18, 16, 7));
    correctTo("The corrected transcript.");

    await waitFor(
      () => expect(screen.getByTestId("save-status")).toHaveTextContent("Saved locally · 16:07"),
      { timeout: 3000 },
    );
  });

  it("shows an edit as not yet saved until the save completes", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");

    fireEvent.doubleClick(screen.getByTestId("paragraph"));
    const editor = screen.getByTestId("edit-sent-0");
    fireEvent.change(editor, { target: { value: "The corrected transcript." } });
    fireEvent.blur(editor);

    expect(screen.getByTestId("save-status")).toHaveTextContent("Saving locally…");
  });

  it("keeps the running transcription when Import recording is clicked again", async () => {
    transcribe = () => new Promise(() => {});

    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));
    await screen.findByTestId("transcribe-progress");

    fireEvent.click(screen.getByRole("button", { name: /Import recording/ }));

    expect(screen.getByTestId("transcribe-progress")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Choose recordings…" })).not.toBeInTheDocument();
  });

  it("rewrites the on-screen text when an undo lands during a slow save", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("A corrected draft.");
    await waitFor(() => expect(finishSave).toHaveLength(1), { timeout: 2000 });
    fireEvent.click(screen.getByTestId("undo"));
    saveSession = () => Promise.resolve();
    finishSave[0]!();

    await waitFor(
      () => expect(savedTexts().at(-1)).toBe("The local transcript is ready."),
      { timeout: 2000 },
    );
  });

  it("saves a correction made while Import another waits on a slow save", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("First correction.");
    fireEvent.click(screen.getByRole("button", { name: "Import another" }));
    await waitFor(() => expect(finishSave).toHaveLength(1));
    correctTo("Second correction.");
    saveSession = () => Promise.resolve();
    finishSave[0]!();

    await waitFor(() => expect(savedTexts()).toContain("Second correction."));
  });

  it("never writes another transcript's text under the one being left", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const firstId = invokeMock.mock.calls.find(([c]) => c === "save_session")?.[1]?.session?.id;
    sessions = [{ ...SECOND_SESSION, audioAvailable: true }];
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("First correction.");
    fireEvent.click(screen.getByRole("button", { name: "Import another" }));
    await waitFor(() => expect(finishSave).toHaveLength(1));
    fireEvent.click(screen.getByTestId("undo"));
    fireEvent.click(screen.getByRole("button", { name: /Transcripts/ }));
    fireEvent.click(await screen.findByTestId("open-second"));
    // Opening waits for the first transcript's write to finish.
    saveSession = () => Promise.resolve();
    finishSave[0]!();
    await waitFor(() =>
      expect(screen.getByTestId("paragraph")).toHaveTextContent("Second recording."),
    );
    correctTo("Edited second.");

    await waitFor(() => expect(savedTexts()).toContain("Edited second."), { timeout: 2000 });
    expect(screen.getByTestId("paragraph")).toHaveTextContent("Edited second.");
    const wrong = invokeMock.mock.calls.filter(
      ([c, args]) =>
        c === "save_session" &&
        (args as { session: { id: string } }).session.id === firstId &&
        JSON.stringify(args).includes("second"),
    );
    expect(wrong).toEqual([]);
  });

  it("keeps an undo made while an autosave is still writing, when leaving", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("A corrected draft.");
    await waitFor(() => expect(finishSave).toHaveLength(1), { timeout: 2000 });
    fireEvent.click(screen.getByTestId("undo"));
    fireEvent.click(screen.getByRole("button", { name: "Import another" }));
    saveSession = () => Promise.resolve();
    finishSave[0]!();

    await screen.findByRole("button", { name: "Choose recordings…" });
    expect(savedTexts().at(-1)).toBe("The local transcript is ready.");
  });

  it("does not write a transcript back after deleting it", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("First correction.");
    await waitFor(() => expect(finishSave).toHaveLength(1), { timeout: 2000 });
    correctTo("Second correction.");
    await new Promise((resolve) => setTimeout(resolve, 900));
    fireEvent.click(screen.getByTestId("delete-transcript"));
    saveSession = () => Promise.resolve();
    finishSave[0]!();

    await screen.findByText("Import your first recording");
    const commands = invokeMock.mock.calls.map(([command]) => command);
    expect(commands.lastIndexOf("save_session")).toBeLessThan(commands.indexOf("delete_transcript"));
  });

  it("shows an undo during a running save as not yet saved", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("A corrected draft.");
    await waitFor(() => expect(finishSave).toHaveLength(1), { timeout: 2000 });
    fireEvent.click(screen.getByTestId("undo"));

    expect(screen.getByTestId("save-status")).toHaveTextContent("Saving locally…");
  });

  it("waits for saves queued during Import another before leaving", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    const finishSave: (() => void)[] = [];
    saveSession = () => new Promise((resolve) => finishSave.push(() => resolve(undefined)));

    correctTo("First correction.");
    await waitFor(() => expect(finishSave).toHaveLength(1), { timeout: 2000 });
    fireEvent.click(screen.getByRole("button", { name: "Import another" }));
    correctTo("Second correction.");
    await new Promise((resolve) => setTimeout(resolve, 900));
    fireEvent.click(screen.getByTestId("undo"));
    saveSession = () => Promise.resolve();
    finishSave[0]!();

    await screen.findByRole("button", { name: "Choose recordings…" });
    expect(savedTexts().at(-1)).toBe("First correction.");
  });
});

describe("Importing several recordings", () => {
  const CHOSEN = [
    "/recordings/test-speech.m4a",
    "/recordings/test-speech.mp3",
    "/recordings/test-teams-style.mp4",
  ];

  function transcribedPaths(): string[] {
    return invokeMock.mock.calls
      .filter(([command]) => command === "transcribe")
      .map(([, args]) => (args as { path: string }).path);
  }

  function savedAudioPaths(): string[] {
    return invokeMock.mock.calls
      .filter(([command]) => command === "save_session")
      .map(([, args]) => (args as { session: { audioPath: string } }).session.audioPath);
  }

  async function chooseThreeAndTranscribe(): Promise<void> {
    pickRecording = () => Promise.resolve(CHOSEN);
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByRole("button", { name: "Transcribe 3 recordings" }));
  }

  it("transcribes them one after another and saves each, opening none in the editor", async () => {
    const finish: (() => void)[] = [];
    let running = 0;
    let mostAtOnce = 0;
    transcribe = () => {
      running += 1;
      mostAtOnce = Math.max(mostAtOnce, running);
      return new Promise((resolve) =>
        finish.push(() => {
          running -= 1;
          resolve({ transcript, speakersLabelled: false, note: null });
        }),
      );
    };
    await chooseThreeAndTranscribe();

    await waitFor(() => expect(transcribedPaths()).toEqual([CHOSEN[0]]));
    await act(async () => finish[0]!());
    await waitFor(() => expect(transcribedPaths()).toEqual([CHOSEN[0], CHOSEN[1]]));
    await act(async () => finish[1]!());
    await waitFor(() => expect(transcribedPaths()).toEqual(CHOSEN));
    await act(async () => finish[2]!());

    await waitFor(() => expect(savedAudioPaths()).toEqual(CHOSEN));
    expect(mostAtOnce).toBe(1);
    expect(screen.queryByTestId("paragraph")).not.toBeInTheDocument();
  });

  it("says why one couldn't be transcribed, offers Try again, and runs the next", async () => {
    let calls = 0;
    transcribe = () => {
      calls += 1;
      return calls === 2
        ? Promise.reject("the file stops partway through. It may be damaged or still downloading.")
        : Promise.resolve({ transcript, speakersLabelled: false, note: null });
    };
    await chooseThreeAndTranscribe();

    const failed = (await screen.findAllByTestId("queue-row"))[1]!;
    expect(
      await within(failed).findByText(
        "Couldn't transcribe: the file stops partway through. It may be damaged or still downloading.",
      ),
    ).toBeInTheDocument();
    expect(within(failed).getByRole("button", { name: "Try again" })).toBeInTheDocument();
    await waitFor(() => expect(savedAudioPaths()).toEqual([CHOSEN[0], CHOSEN[2]]));
  });

  it("says why their transcripts have no speakers, and again on opening one", async () => {
    const NO_PACK =
      "The speaker-detection pack isn't installed, so this transcript has no speakers. Add it on the Models page.";
    transcribe = () =>
      Promise.resolve({ transcript, speakersLabelled: false, note: NO_PACK, speakerPackMissing: true });
    pickRecording = () => Promise.resolve(CHOSEN);
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByTestId("label-speakers"));
    fireEvent.click(await screen.findByRole("button", { name: "Transcribe 3 recordings" }));

    expect(
      await screen.findByText(
        "The speaker-detection pack isn't installed, so these 3 transcripts have no speakers. Add it on the Models page.",
      ),
    ).toBeInTheDocument();
    const rows = screen.getAllByTestId("queue-row");
    for (const row of rows) expect(within(row).getByText("No speakers")).toBeInTheDocument();

    fireEvent.click(within(rows[0]!).getByRole("button", { name: "Open" }));

    expect(await screen.findByText(NO_PACK)).toBeInTheDocument();
  });

  it("stops after the current recording, leaving the rest not started", async () => {
    const finish: (() => void)[] = [];
    transcribe = () =>
      new Promise((resolve) =>
        finish.push(() => resolve({ transcript, speakersLabelled: false, note: null })),
      );
    await chooseThreeAndTranscribe();
    await waitFor(() => expect(finish).toHaveLength(1));

    fireEvent.click(screen.getByRole("button", { name: "Stop after this one" }));
    await act(async () => finish[0]!());

    const rows = screen.getAllByTestId("queue-row");
    await waitFor(() => expect(within(rows[1]!).getByText("Not started")).toBeInTheDocument());
    expect(within(rows[2]!).getByText("Not started")).toBeInTheDocument();
    expect(savedAudioPaths()).toEqual([CHOSEN[0]]);
    expect(transcribedPaths()).toEqual([CHOSEN[0]]);
  });

  it("still stops after the current recording when a failed one is tried again", async () => {
    const finish: (() => void)[] = [];
    let calls = 0;
    transcribe = () => {
      calls += 1;
      if (calls === 1) return Promise.reject("the file stops partway through.");
      return new Promise((resolve) =>
        finish.push(() => resolve({ transcript, speakersLabelled: false, note: null })),
      );
    };
    await chooseThreeAndTranscribe();
    await waitFor(() => expect(finish).toHaveLength(1));

    fireEvent.click(screen.getByRole("button", { name: "Stop after this one" }));
    const rows = screen.getAllByTestId("queue-row");
    fireEvent.click(within(rows[0]!).getByRole("button", { name: "Try again" }));
    await act(async () => finish[0]!());

    await waitFor(() => expect(within(rows[2]!).getByText("Not started")).toBeInTheDocument());
    expect(transcribedPaths()).toEqual([CHOSEN[0], CHOSEN[1]]);
  });
});

describe("speaker count", () => {
  // Tauri commands take camelCase argument names by default; a snake_case key
  // is silently dropped and the backend falls back to automatic detection.
  it("reaches the transcribe command under Tauri's argument name", async () => {
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByTestId("label-speakers"));
    fireEvent.click(screen.getByRole("button", { name: "More speakers" }));
    fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("transcribe", expect.anything()),
    );
    expect(invokeMock).toHaveBeenCalledWith(
      "transcribe",
      expect.objectContaining({ diarize: true, numSpeakers: 2 }),
    );
  });

  it("opens an import without speakers, and says why, when speakers can't be labelled", async () => {
    transcribe = () =>
      Promise.resolve({
        transcript,
        speakersLabelled: false,
        note: "The speaker-detection pack isn't installed, so this transcript has no speakers. Add it on the Models page.",
      });
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByTestId("label-speakers"));
    fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));

    expect(
      await screen.findByText(
        "The speaker-detection pack isn't installed, so this transcript has no speakers. Add it on the Models page.",
      ),
    ).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("transcribe", expect.objectContaining({ diarize: true }));
    expect(screen.getByTestId("paragraph")).toHaveTextContent("The local transcript is ready.");
    await waitFor(() => expect(savedNotes()).toHaveLength(1));
    const saved = invokeMock.mock.calls.find(([command]) => command === "save_session")!;
    expect((saved[1] as { session: { diarized: boolean } }).session.diarized).toBe(false);
  });
});

describe("Record", () => {
  it("shows each utterance as it is transcribed, in order", async () => {
    await startRecordingFromSidebar();
    expect(invokeMock).toHaveBeenCalledWith("start_recording", { model: "small.en" });

    emit("record-utterance", { start: 0.4, end: 3.1, text: "Thanks for coming in.", words: [] });
    emit("record-utterance", { start: 4.0, end: 6.2, text: "Happy to help.", words: [] });

    const live = screen.getByTestId("live-transcript");
    expect(live).toHaveTextContent(/Thanks for coming in\..*Happy to help\./);
  });

  it("keeps Start in place, saying Folio is getting ready, until recording has started", async () => {
    startRecording = () => new Promise(() => {});
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Start recording" }));

    const start = await screen.findByRole("button", { name: "Starting…" });
    expect(start).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByText("Opening the microphone…")).toHaveAttribute("role", "status");
    expect(screen.queryByTestId("recording-elapsed")).not.toBeInTheDocument();
  });

  it("moves focus to the recording status once recording has started", async () => {
    await startRecordingFromSidebar();

    await waitFor(() => expect(screen.getByText("Recording")).toHaveFocus());
  });

  it("asks for the speech model to be got ready as soon as the Record page opens", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));

    await screen.findByRole("button", { name: "Start recording" });
    expect(invokeMock).toHaveBeenCalledWith("prepare_speech_model", { model: "small.en" });
  });

  it("says live text is on its way until the speech model has loaded", async () => {
    await startRecordingFromSidebar();
    const live = screen.getByTestId("live-transcript");
    expect(live).toHaveTextContent(
      "Live text starts in a moment, once the speech model has loaded. Everything said from now on is already being recorded.",
    );

    emit("record-live-ready", null);

    expect(live).toHaveTextContent("Text appears here a few seconds after someone speaks.");
    expect(live).not.toHaveTextContent("Live text starts in a moment");
  });

  it("stops saying live text is on its way when the speech model can't be loaded", async () => {
    await startRecordingFromSidebar();
    const live = screen.getByTestId("live-transcript");

    emit("record-live-failed", null);

    expect(live).toHaveTextContent("Live text isn't available for this recording.");
    expect(live).not.toHaveTextContent("Live text starts in a moment");
  });

  it("says the screen can lock when Folio keeps the computer awake", async () => {
    startRecording = () =>
      Promise.resolve({
        audioPath: "/library/recordings/Recording 2026-11-10 14-03-22.wav",
        keepsAwake: true,
      });
    await startRecordingFromSidebar();

    expect(
      screen.getByText(
        "The screen can lock while Folio records. If the computer goes to sleep, recording pauses until it wakes.",
      ),
    ).toBeInTheDocument();
  });

  it("says nothing about the screen locking when Folio can't keep the computer awake", async () => {
    startRecording = () =>
      Promise.resolve({
        audioPath: "/library/recordings/Recording 2026-11-10 14-03-22.wav",
        keepsAwake: false,
      });
    await startRecordingFromSidebar();

    expect(screen.queryByText(/The screen can lock/)).not.toBeInTheDocument();
  });

  it("says when the computer slept through part of the recording", async () => {
    await startRecordingFromSidebar();

    emit("record-slept", { from: "14:05", to: "14:20" });

    expect(
      screen.getByText(
        "This computer was asleep from 14:05 to 14:20, so that part wasn't recorded. Recording resumed when it woke.",
      ),
    ).toBeInTheDocument();
  });

  it("pauses and resumes the recording", async () => {
    await startRecordingFromSidebar();

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    expect(await screen.findByRole("button", { name: "Resume" })).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("pause_recording");

    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    expect(await screen.findByRole("button", { name: "Pause" })).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("resume_recording");
  });

  it("stops with the chosen speaker count and opens the saved transcript", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));
    fireEvent.click(await screen.findByTestId("label-speakers"));
    fireEvent.click(screen.getByRole("button", { name: "More speakers" }));
    fireEvent.click(await screen.findByRole("button", { name: "Start recording" }));
    await screen.findByText("Recording");

    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));

    expect(
      await screen.findByRole("heading", { name: "Recording 2026-11-10 14-03-22" }),
    ).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("stop_recording", { diarize: true, numSpeakers: 2 });
    await waitFor(() => expect(savedTexts()).toHaveLength(1));
    const saved = invokeMock.mock.calls.find(([command]) => command === "save_session")!;
    expect((saved[1] as { session: { audioPath: string } }).session.audioPath).toBe(
      "/library/recordings/Recording 2026-11-10 14-03-22.wav",
    );
  });

  it("keeps the recording page while recording", async () => {
    await startRecordingFromSidebar();
    const listings = () => invokeMock.mock.calls.filter(([c]) => c === "list_sessions").length;
    const before = listings();

    fireEvent.click(screen.getByRole("button", { name: /Transcripts/ }));

    expect(
      await screen.findByText("Stop or discard the recording before leaving this page."),
    ).toBeInTheDocument();
    expect(screen.getByText("Recording")).toBeInTheDocument();
    expect(listings()).toBe(before);
  });

  it("discards the recording only after confirmation", async () => {
    await startRecordingFromSidebar();

    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(invokeMock).not.toHaveBeenCalledWith("discard_recording");
    fireEvent.click(screen.getByRole("button", { name: "Delete recording" }));

    expect(await screen.findByRole("button", { name: "Start recording" })).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("discard_recording");
  });

  it("offers the system default first, then each microphone, and saves the one chosen", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));

    const list = await screen.findByRole("combobox", { name: "Microphone" });
    expect(within(list).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "System default (MacBook Pro Microphone)",
      "MacBook Pro Microphone",
      "Jabra Speak 510",
    ]);
    fireEvent.change(list, { target: { value: "coreaudio:00-11-22:input" } });

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_microphone", {
        microphone: { id: "coreaudio:00-11-22:input", name: "Jabra Speak 510" },
      }),
    );
    expect(list).toHaveDisplayValue("Jabra Speak 510");
  });

  it("says when the chosen microphone isn't connected", async () => {
    microphones = { defaultName: "MacBook Pro Microphone", connected: [BUILT_IN_MIC], chosen: JABRA };
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));

    const list = await screen.findByRole("combobox", { name: "Microphone" });
    expect(list).toHaveDisplayValue("Jabra Speak 510 (not connected)");
    expect(
      screen.getByText(
        "Jabra Speak 510 isn't connected. Folio will record with the system default, MacBook Pro Microphone. Plug it in to use it again; Folio keeps your choice.",
      ),
    ).toBeInTheDocument();
  });

  it("shows why recording could not start", async () => {
    startRecording = () => Promise.reject("No microphone found. Connect one and try again.");
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Start recording" }));

    expect(
      await screen.findByText("No microphone found. Connect one and try again."),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start recording" })).toBeInTheDocument();
    expect(screen.queryByText("Recording")).not.toBeInTheDocument();
  });

  it("keeps a transcript whose correction could not be saved instead of opening Record", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");
    saveSession = () => Promise.reject(new Error("disk full"));
    correctTo("Unsaved correction.");

    fireEvent.click(screen.getByRole("button", { name: /^Record/ }));

    await waitFor(() => expect(screen.getByTestId("save-error")).toHaveTextContent(SAVE_FAILED));
    expect(screen.getByRole("heading", { name: "interview" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Start recording" })).not.toBeInTheDocument();
  });

  it("does not start recording while an import is still transcribing", async () => {
    transcribe = () => new Promise(() => {});
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));
    await screen.findByTestId("transcribe-progress");

    fireEvent.click(screen.getByRole("button", { name: /^Record/ }));

    expect(await screen.findByRole("button", { name: "Start recording" })).toBeDisabled();
  });

  it("asks the backend to discard a recording only once", async () => {
    discardRecording = () => new Promise(() => {});
    await startRecordingFromSidebar();

    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete recording" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete recording" }));

    expect(
      invokeMock.mock.calls.filter(([command]) => command === "discard_recording"),
    ).toHaveLength(1);
  });

  it("puts the focus on Keep recording when Discard asks, and back on Discard after", async () => {
    await startRecordingFromSidebar();

    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(screen.getByRole("button", { name: "Keep recording" })).toHaveFocus();

    fireEvent.click(screen.getByRole("button", { name: "Keep recording" }));
    expect(screen.getByRole("button", { name: "Discard" })).toHaveFocus();
  });

  it("warns while the microphone delivers no sound, and clears when it does", async () => {
    await startRecordingFromSidebar();

    emit("record-warnings", { silent: true, narrowband: false });
    expect(screen.getByText(/receiving no sound from the microphone/)).toBeInTheDocument();

    emit("record-warnings", { silent: false, narrowband: false });
    expect(screen.queryByText(/receiving no sound from the microphone/)).not.toBeInTheDocument();
  });

  it("shows that the microphone is reconnecting", async () => {
    await startRecordingFromSidebar();

    emit("record-status", { message: "Microphone disconnected — reconnecting…", transient: false });

    expect(screen.getByText("Microphone disconnected — reconnecting…")).toBeInTheDocument();
  });

  it("says when live text is falling behind", async () => {
    await startRecordingFromSidebar();

    emit("record-level", { level: 0.2, speaking: false, elapsedS: 60, backlogS: 40 });
    expect(screen.getByText(/Live text is catching up \(about 40 s behind\)/)).toBeInTheDocument();

    emit("record-level", { level: 0.2, speaking: false, elapsedS: 61, backlogS: 2 });
    expect(screen.queryByText(/Live text is catching up/)).not.toBeInTheDocument();
  });

  it("reads out what was said, not that Folio is listening", async () => {
    await startRecordingFromSidebar();

    emit("record-level", { level: 0.5, speaking: true, elapsedS: 3, backlogS: 0 });

    expect(screen.getByText("Listening…")).toHaveAttribute("aria-hidden", "true");
  });

  it("says once, not every second, that live text is catching up", async () => {
    await startRecordingFromSidebar();
    const told = () =>
      Array.from(document.querySelectorAll('[role="status"], [role="alert"], [aria-live]'))
        .map((region) => region.textContent)
        .join(" | ");

    emit("record-level", { level: 0.2, speaking: false, elapsedS: 60, backlogS: 40 });
    const first = told();
    expect(first).toContain("Live text is catching up. The recording itself is safe.");

    emit("record-level", { level: 0.2, speaking: false, elapsedS: 65, backlogS: 45 });
    expect(told()).toBe(first);
    expect(screen.getByText(/about 45 s behind/)).toBeInTheDocument();
  });

  it("shows which microphone is recording, and follows a switch", async () => {
    await startRecordingFromSidebar();

    emit("record-device", "MacBook Pro Microphone");
    expect(screen.getByTestId("recording-device")).toHaveTextContent("MacBook Pro Microphone");

    emit("record-device", "WH-1000XM5");
    expect(screen.getByTestId("recording-device")).toHaveTextContent("WH-1000XM5");
  });

  it("labels speakers when turned on during a recording, with the number set", async () => {
    await startRecordingFromSidebar();
    expect(screen.getByTestId("speaker-summary")).toHaveTextContent("Speakers won't be labelled.");

    fireEvent.click(screen.getByTestId("label-speakers"));
    fireEvent.click(screen.getByRole("button", { name: "More speakers" }));
    fireEvent.click(screen.getByRole("button", { name: "More speakers" }));
    expect(screen.getByTestId("speaker-summary")).toHaveTextContent(
      "Speakers will be labelled when you stop, assuming 3 people.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));

    await screen.findByRole("heading", { name: "Recording 2026-11-10 14-03-22" });
    expect(invokeMock).toHaveBeenCalledWith("stop_recording", { diarize: true, numSpeakers: 3 });
  });

  it("keeps notes written during a recording with the transcript", async () => {
    await startRecordingFromSidebar();

    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Your notes" }), {
      target: { value: "Client agreed to mediation." },
    });
    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));

    await screen.findByRole("heading", { name: "Recording 2026-11-10 14-03-22" });
    await waitFor(() => expect(savedNotes()).toEqual(["Client agreed to mediation."]));
    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    expect(screen.getByRole("textbox", { name: "Your notes" })).toHaveValue(
      "Client agreed to mediation.",
    );
  });

  it("keeps notes typed while the recording is finishing", async () => {
    let finishStop: (value: unknown) => void = () => {};
    stopRecording = () => new Promise((resolve) => (finishStop = resolve));
    await startRecordingFromSidebar();
    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    const box = screen.getByRole("textbox", { name: "Your notes" });
    fireEvent.change(box, { target: { value: "First point." } });

    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("stop_recording", expect.anything()),
    );
    fireEvent.change(box, { target: { value: "First point. Second point." } });
    await act(async () => finishStop({ transcript, speakersLabelled: false, note: null }));

    await waitFor(() => expect(savedNotes()).toEqual(["First point. Second point."]));
  });

  it("backs up notes at Stop and while the recording is finishing", async () => {
    stopRecording = () => new Promise(() => {});
    await startRecordingFromSidebar();
    const audioPath = "/library/recordings/Recording 2026-11-10 14-03-22.wav";
    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    const box = screen.getByRole("textbox", { name: "Your notes" });
    fireEvent.change(box, { target: { value: "First point." } });

    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("save_recording_notes", {
        audioPath,
        text: "First point.",
      }),
    );

    fireEvent.change(box, { target: { value: "First point. Second point." } });
    await waitFor(
      () =>
        expect(invokeMock).toHaveBeenCalledWith("save_recording_notes", {
          audioPath,
          text: "First point. Second point.",
        }),
      { timeout: 3000 },
    );
  });

  it("backs up notes typed while the recording is finishing when no transcript can be made", async () => {
    let failStop: (reason: unknown) => void = () => {};
    stopRecording = () => new Promise((_, reject) => (failStop = reject));
    await startRecordingFromSidebar();
    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    const box = screen.getByRole("textbox", { name: "Your notes" });
    fireEvent.change(box, { target: { value: "First point." } });

    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("stop_recording", expect.anything()),
    );
    fireEvent.change(box, { target: { value: "First point. Second point." } });
    await act(async () =>
      failStop(
        "No transcript was made because the speech model couldn't be loaded (missing file). The recording is kept, and Folio offers to transcribe it the next time it opens.",
      ),
    );

    expect(invokeMock).toHaveBeenCalledWith("save_recording_notes", {
      audioPath: "/library/recordings/Recording 2026-11-10 14-03-22.wav",
      text: "First point. Second point.",
    });
  });

  it("keeps the recording's notes file until the transcript holding the notes is saved", async () => {
    saveSession = () => Promise.reject(new Error("disk full"));
    await startRecordingFromSidebar();
    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Your notes" }), {
      target: { value: "Client agreed to mediation." },
    });
    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));

    await waitFor(() => expect(screen.getByTestId("save-error")).toHaveTextContent(SAVE_FAILED));
    expect(invokeMock).not.toHaveBeenCalledWith("forget_recording_notes", expect.anything());

    saveSession = () => Promise.resolve();
    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Your notes" }), {
      target: { value: "Client agreed to mediation. Costs to follow." },
    });

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("forget_recording_notes", {
        audioPath: "/library/recordings/Recording 2026-11-10 14-03-22.wav",
      }),
    );
  });

  it("opens the transcript without speakers, and says why, when labelling fails", async () => {
    stopRecording = () =>
      Promise.resolve({
        transcript,
        speakersLabelled: false,
        note: "Speakers couldn't be labelled, so this transcript has none. (no speaker model)",
      });
    await startRecordingFromSidebar();
    fireEvent.click(screen.getByTestId("label-speakers"));

    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));

    expect(
      await screen.findByText(
        "Speakers couldn't be labelled, so this transcript has none. (no speaker model)",
      ),
    ).toBeInTheDocument();
    expect(screen.getByTestId("paragraph")).toBeInTheDocument();
    await waitFor(() => expect(savedNotes()).toHaveLength(1));
    const saved = invokeMock.mock.calls.find(([command]) => command === "save_session")!;
    expect((saved[1] as { session: { diarized: boolean } }).session.diarized).toBe(false);
  });
});

describe("Your notes", () => {
  it("saves notes edited on an open transcript", async () => {
    render(<App />);
    await importAndCreate();
    await screen.findByText("Saved locally");

    fireEvent.click(screen.getByRole("tab", { name: "Your notes" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Your notes" }), {
      target: { value: "Follow up on the tenancy dates." },
    });

    await waitFor(() => expect(savedNotes()).toContain("Follow up on the tenancy dates."));
  });
});

describe("Transcript and Your notes", () => {
  it("are one Tab stop, moved along with the arrow keys", async () => {
    render(<App />);
    await importAndCreate();
    const transcriptTab = screen.getByRole("tab", { name: "Transcript" });
    const notesTab = screen.getByRole("tab", { name: "Your notes" });
    expect(transcriptTab).toHaveAttribute("tabindex", "0");
    expect(notesTab).toHaveAttribute("tabindex", "-1");

    transcriptTab.focus();
    fireEvent.keyDown(transcriptTab, { key: "ArrowRight" });
    expect(notesTab).toHaveFocus();
    expect(notesTab).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tabpanel", { name: "Your notes" })).toBeVisible();

    fireEvent.keyDown(notesTab, { key: "Home" });
    expect(transcriptTab).toHaveFocus();
    expect(transcriptTab).toHaveAttribute("aria-selected", "true");
  });
});

describe("Opening a transcript", () => {
  it("puts the focus on the title of a transcript opened from Transcripts", async () => {
    sessions = [{ ...SECOND_SESSION, audioAvailable: true }];
    render(<App />);

    fireEvent.click(await screen.findByTestId("open-second"));

    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "second" })).toHaveFocus(),
    );
  });

  it("keeps the transcript opened last when one opened before it loads later", async () => {
    const FIRST = {
      ...SECOND_SESSION,
      id: "first",
      audioPath: "/Volumes/USB/first.wav",
      audioFilename: "first.wav",
    };
    sessions = [
      { ...FIRST, audioAvailable: true, audioExists: true },
      { ...SECOND_SESSION, audioAvailable: true, audioExists: true },
    ];
    let finishFirst = () => {};
    const commands = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation((command: string, args?: unknown) => {
      if (command === "load_session" && (args as { id: string }).id === "first") {
        return new Promise((resolve) => {
          finishFirst = () => resolve({ session: FIRST, audioAvailable: true, audioExists: true });
        });
      }
      return commands(command, args);
    });
    render(<App />);

    fireEvent.click(await screen.findByTestId("open-first"));
    fireEvent.click(screen.getByTestId("open-second"));
    await waitFor(() =>
      expect(screen.getByTestId("audio")).toHaveAttribute("src", "asset:///recordings/second.wav"),
    );
    await act(async () => finishFirst());

    expect(screen.getByTestId("audio")).toHaveAttribute("src", "asset:///recordings/second.wav");
  });

  it("holds a search's words in Find for the transcript opened from it, not the next one", async () => {
    sessions = [{ ...SECOND_SESSION, audioAvailable: true, audioExists: true }];
    const commands = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation((command: string, args?: unknown) => {
      if (command === "search_sessions") {
        return Promise.resolve([
          {
            id: "second",
            count: 1,
            notesCount: 0,
            first: { at: 0, before: "", hit: "Second", after: " recording." },
          },
        ]);
      }
      return commands(command, args);
    });
    render(<App />);

    fireEvent.change(await screen.findByRole("searchbox", { name: "Search transcripts" }), {
      target: { value: "second" },
    });
    await screen.findByText("1 match");
    fireEvent.click(screen.getByTestId("open-second"));
    expect(await screen.findByTestId("find-input")).toHaveValue("second");

    fireEvent.click(screen.getByRole("button", { name: "Import another" }));
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByRole("button", { name: "Create transcript" }));

    await waitFor(() =>
      expect(screen.getByTestId("paragraph")).toHaveTextContent("The local transcript is ready."),
    );
    // Let the new transcript's editor run its effects before looking.
    await act(async () => {});
    expect(screen.queryByTestId("find-input")).not.toBeInTheDocument();
  });
});

describe("Playing the recording", () => {
  it("says a recording is missing, finds it again, and plays the file found", async () => {
    sessions = [{ ...SECOND_SESSION, audioAvailable: false, audioExists: false }];
    const commands = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation((command: string, args?: unknown) => {
      if (command === "load_session") {
        return Promise.resolve({ session: SECOND_SESSION, audioAvailable: false, audioExists: false });
      }
      if (command === "relink_recording") return Promise.resolve("/Users/sam/Moved/second.wav");
      return commands(command, args);
    });
    render(<App />);

    fireEvent.click(await screen.findByTestId("open-second"));
    const player = await screen.findByRole("status", { name: "Transcript playback" });
    expect(player).toHaveTextContent("Can't play this recording");
    expect(player).toHaveTextContent("/recordings/second.wav");

    fireEvent.click(within(player).getByRole("button", { name: "Find the file…" }));

    await waitFor(() =>
      expect(screen.getByTestId("audio")).toHaveAttribute("src", "asset:///Users/sam/Moved/second.wav"),
    );
    expect(invokeMock).toHaveBeenCalledWith("relink_recording", { id: "second" });
    expect(screen.queryByText("Can't play this recording")).not.toBeInTheDocument();
  });

  it("saves the latest correction before asking for the recording", async () => {
    sessions = [{ ...SECOND_SESSION, audioAvailable: false, audioExists: false }];
    const commands = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation((command: string, args?: unknown) => {
      if (command === "load_session") {
        return Promise.resolve({ session: SECOND_SESSION, audioAvailable: false, audioExists: false });
      }
      if (command === "relink_recording") return Promise.resolve(null);
      return commands(command, args);
    });
    render(<App />);
    fireEvent.click(await screen.findByTestId("open-second"));
    await screen.findByTestId("paragraph");

    correctTo("Corrected before the picker.");
    fireEvent.click(screen.getByRole("button", { name: "Find the file…" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("relink_recording", { id: "second" }),
    );
    const order = invokeMock.mock.calls.map(([command]) => command);
    expect(order).toContain("save_session");
    expect(order.indexOf("save_session")).toBeLessThan(order.indexOf("relink_recording"));
    expect(savedTexts()[0]).toBe("Corrected before the picker.");
  });

  it("offers to find a recording that disappears while its transcript is open", async () => {
    sessions = [{ ...SECOND_SESSION, audioAvailable: true, audioExists: true }];
    let onDisk = true;
    const commands = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation((command: string, args?: unknown) => {
      if (command === "load_session") {
        return Promise.resolve({
          session: SECOND_SESSION,
          audioAvailable: onDisk,
          audioExists: onDisk,
        });
      }
      if (command === "relink_recording") return Promise.resolve("/recordings/second.wav");
      return commands(command, args);
    });
    render(<App />);
    fireEvent.click(await screen.findByTestId("open-second"));
    const audio = await screen.findByTestId("audio");

    onDisk = false;
    fireEvent.error(audio);

    const find = await screen.findByRole("button", { name: "Find the file…" });
    expect(screen.getByRole("status", { name: "Transcript playback" })).toHaveTextContent(
      "It isn't at /recordings/second.wav any more.",
    );

    // The drive is back: the same file is found where it was, and plays.
    fireEvent.click(find);
    await waitFor(() =>
      expect(screen.getByTestId("audio")).toHaveAttribute("src", "asset:///recordings/second.wav"),
    );
    expect(screen.getByRole("button", { name: "Play" })).toBeEnabled();
  });
});

describe("Recordings without a transcript", () => {
  const LEFT = {
    audioPath: "/library/recordings/Recording 2026-11-12 14-03-22.wav",
    name: "Recording 2026-11-12 14-03-22",
    durationSec: 2520,
    hasNotes: true,
  };

  it("offers at launch to recover one, with its notes, into a saved transcript", async () => {
    interrupted = [LEFT];
    render(<App />);

    const notice = await screen.findByTestId("interrupted-recording");
    expect(notice).toHaveTextContent("Recording 2026-11-12 14-03-22 (42 min, with notes)");
    fireEvent.click(screen.getByRole("button", { name: "Recover transcript" }));

    expect(
      await screen.findByText(
        "Recovered from a recording that had no transcript. The last moment of audio may be missing.",
      ),
    ).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("transcribe", expect.objectContaining({ path: LEFT.audioPath }));
    await waitFor(() => expect(savedNotes()).toEqual(["Client agreed to mediation."]));
    const saved = invokeMock.mock.calls.find(([command]) => command === "save_session")!;
    expect((saved[1] as { session: { audioPath: string } }).session.audioPath).toBe(LEFT.audioPath);
    expect(screen.queryByTestId("interrupted-recording")).not.toBeInTheDocument();
  });

  it("recovers one without speakers, and says why, when speakers can't be labelled", async () => {
    transcribe = () =>
      Promise.resolve({
        transcript,
        speakersLabelled: false,
        note: "The speaker-detection pack isn't installed, so this transcript has no speakers. Add it on the Models page.",
      });
    interrupted = [LEFT];
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    fireEvent.click(await screen.findByTestId("label-speakers"));

    fireEvent.click(screen.getByRole("button", { name: "Recover transcript" }));

    expect(
      await screen.findByText(
        "Recovered from a recording that had no transcript. The last moment of audio may be missing. The speaker-detection pack isn't installed, so this transcript has no speakers. Add it on the Models page.",
      ),
    ).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith(
      "transcribe",
      expect.objectContaining({ path: LEFT.audioPath, diarize: true }),
    );
    expect(screen.getByTestId("paragraph")).toHaveTextContent("The local transcript is ready.");
    await waitFor(() => expect(savedNotes()).toEqual(["Client agreed to mediation."]));
    const saved = invokeMock.mock.calls.find(([command]) => command === "save_session")!;
    expect((saved[1] as { session: { diarized: boolean } }).session.diarized).toBe(false);
    expect(screen.queryByTestId("interrupted-recording")).not.toBeInTheDocument();
  });

  it("starts only one recovery at a time", async () => {
    let prepared!: (value: unknown) => void;
    recoverRecording = () => new Promise((resolve) => (prepared = resolve));
    interrupted = [LEFT, { ...LEFT, audioPath: "/library/recordings/Recording 2.wav", name: "Recording 2" }];
    render(<App />);

    fireEvent.click((await screen.findAllByRole("button", { name: "Recover transcript" }))[0]!);
    await waitFor(() =>
      expect(invokeMock.mock.calls.filter(([c]) => c === "recover_recording")).toHaveLength(1),
    );
    fireEvent.click(screen.getAllByRole("button", { name: "Recover transcript" })[1]!);
    prepared({ notes: "" });

    await screen.findByTestId("paragraph");
    expect(invokeMock.mock.calls.filter(([c]) => c === "recover_recording")).toHaveLength(1);
  });

  it("offers no other transcription while a recovery is being prepared", async () => {
    recoverRecording = () => new Promise(() => {});
    interrupted = [LEFT];
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
    await screen.findByRole("button", { name: "Create transcript" });

    fireEvent.click(screen.getByRole("button", { name: "Recover transcript" }));

    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Create transcript" })).not.toBeInTheDocument(),
    );
  });

  it("offers nothing else for a recording while it is being deleted", async () => {
    deleteInterrupted = () => new Promise(() => {});
    interrupted = [LEFT];
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Delete" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Recover transcript" })).toBeDisabled(),
    );
  });

  it("says, in the notice, why a recording could not be recovered or deleted", async () => {
    modelPacks = [];
    deleteInterrupted = () => Promise.reject(new Error("permission denied"));
    interrupted = [LEFT];
    render(<App />);
    const notice = await screen.findByTestId("interrupted-recording");

    fireEvent.click(screen.getByRole("button", { name: "Recover transcript" }));
    expect(
      await within(notice).findByText(/install a verified transcription model/),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
    expect(await within(notice).findByText(/permission denied/)).toBeInTheDocument();
  });

  it("puts the focus on Keep when Delete asks, and back on Delete after Keep", async () => {
    interrupted = [LEFT];
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Delete" }));
    expect(screen.getByRole("button", { name: "Keep" })).toHaveFocus();

    fireEvent.click(screen.getByRole("button", { name: "Keep" }));
    expect(screen.getByRole("button", { name: "Delete" })).toHaveFocus();
  });

  it("puts the focus on the next notice when one is deleted", async () => {
    interrupted = [
      LEFT,
      {
        ...LEFT,
        audioPath: "/library/recordings/Recording 2026-11-13 09-30-12.wav",
        name: "Recording 2026-11-13 09-30-12",
      },
    ];
    render(<App />);
    const [first, second] = await screen.findAllByTestId("interrupted-recording");

    fireEvent.click(within(first!).getByRole("button", { name: "Delete" }));
    fireEvent.click(within(first!).getByRole("button", { name: "Delete permanently" }));

    await waitFor(() => expect(screen.getAllByTestId("interrupted-recording")).toHaveLength(1));
    expect(within(second!).getByRole("button", { name: "Recover transcript" })).toHaveFocus();
  });

  it("deletes one only after confirmation", async () => {
    interrupted = [LEFT];
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Delete" }));
    expect(invokeMock).not.toHaveBeenCalledWith("delete_interrupted_recording", expect.anything());
    fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("delete_interrupted_recording", {
        audioPath: LEFT.audioPath,
      }),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("interrupted-recording")).not.toBeInTheDocument(),
    );
  });
});

/** One segment of back-to-back words from `start`, 0.5 s each. */
function segment(start: number, text: string) {
  const words = text.split(" ").map((word, i) => ({
    word,
    start: start + i / 2,
    end: start + (i + 1) / 2,
  }));
  return { start, end: words.at(-1)!.end, text, words };
}

function called(command: string): unknown[][] {
  return invokeMock.mock.calls.filter(([name]) => name === command);
}

describe("Quitting while recording", () => {
  async function quitWhileRecording(): Promise<void> {
    await startRecordingFromSidebar();
    emit("record-level", { level: 0.2, speaking: true, elapsedS: 1443, backlogS: 0 });
    emit("quit-requested");
  }

  it("asks first, with the focus on Keep recording", async () => {
    await quitWhileRecording();

    const dialog = screen.getByRole("alertdialog", { name: "Stop recording and quit?" });
    expect(dialog).toHaveTextContent(
      "Folio is recording (24:03). If you stop now, Folio finishes the transcript and saves it to Transcripts before it closes.",
    );
    expect(within(dialog).getByRole("button", { name: "Keep recording" })).toHaveFocus();
  });

  it("carries on recording when asked to keep recording", async () => {
    await quitWhileRecording();

    fireEvent.click(screen.getByRole("button", { name: "Keep recording" }));

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(screen.getByText("Recording")).toBeInTheDocument();
    expect(called("stop_recording")).toHaveLength(0);
  });

  it("stops, saves the transcript, then closes", async () => {
    await quitWhileRecording();

    fireEvent.click(screen.getByRole("button", { name: "Stop, save and quit" }));

    await waitFor(() => expect(called("quit_app")).toHaveLength(1));
    const order = invokeMock.mock.calls
      .map(([command]) => command)
      .filter((c) => ["stop_recording", "save_session", "quit_app", "quit_now"].includes(c));
    expect(order).toEqual(["stop_recording", "save_session", "quit_app"]);
  });

  it("closes only once the text kept beside the recording is deleted", async () => {
    let deleted!: () => void;
    forgetNotes = () => new Promise<void>((resolve) => (deleted = resolve));
    await quitWhileRecording();

    fireEvent.click(screen.getByRole("button", { name: "Stop, save and quit" }));

    await waitFor(() => expect(called("forget_recording_notes")).toHaveLength(1));
    expect(called("quit_app")).toHaveLength(0);
    await act(async () => deleted());
    await waitFor(() => expect(called("quit_app")).toHaveLength(1));
  });

  it("can close at once instead, while the transcript is being saved", async () => {
    stopRecording = () => new Promise(() => {});
    await quitWhileRecording();
    fireEvent.click(screen.getByRole("button", { name: "Stop, save and quit" }));

    const dialog = await screen.findByRole("alertdialog", { name: "Saving the transcript…" });
    expect(dialog).toHaveTextContent(
      "Adding the last few seconds of speech. Folio closes when it's saved.",
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "Quit now, finish next time" }));

    expect(called("quit_now")).toHaveLength(1);
    expect(called("quit_app")).toHaveLength(0);
  });
});

describe("Recording without opening Folio", () => {
  it("opens Record and starts when asked to from the tray", async () => {
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });

    emit("tray-command", "start");

    expect(await screen.findByText("Recording")).toBeInTheDocument();
    expect(called("start_recording")).toHaveLength(1);
  });

  it("stops and saves the transcript when asked to from the tray", async () => {
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });
    emit("tray-command", "start");
    await screen.findByText("Recording");

    emit("tray-command", "stop");

    await waitFor(() => expect(called("save_session")).toHaveLength(1));
    const order = invokeMock.mock.calls
      .map(([command]) => command)
      .filter((c) => ["start_recording", "stop_recording", "save_session"].includes(c));
    expect(order).toEqual(["start_recording", "stop_recording", "save_session"]);
  });

  it("tells the backend once it listens, so a Start chosen before then isn't lost", async () => {
    let listening = false;
    emitMock.mockImplementation((name) => {
      if (name === "page-ready") listening = "tray-command" in handlers;
      return Promise.resolve();
    });
    render(<App />);

    await waitFor(() => expect(emitMock).toHaveBeenCalledWith("page-ready"));
    expect(listening).toBe(true);
  });

  it("doesn't start when Stop is asked for before the recording could begin", async () => {
    // Opened at login: the speech model is still being looked for.
    const commands = invokeMock.getMockImplementation()!;
    let modelsListed = () => {};
    invokeMock.mockImplementation((command: string, args?: unknown) =>
      command === "list_model_packs"
        ? new Promise((resolve) => {
            modelsListed = () => resolve(modelPacks);
          })
        : commands(command, args),
    );
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });

    emit("tray-command", "start");
    emit("tray-command", "stop");
    await act(async () => modelsListed());
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));

    expect(called("start_recording")).toHaveLength(0);
  });

  it("says when it can't start a recording asked for from elsewhere", async () => {
    modelPacks = [];
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });

    emit("tray-command", "start");

    await waitFor(() => expect(emitMock).toHaveBeenCalledWith("start-declined"));
    expect(called("start_recording")).toHaveLength(0);
  });

  it("opens the file picker when Import recordings… is chosen in the taskbar or the Dock", async () => {
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });

    emit("tray-command", "import");

    await waitFor(() => expect(called("pick_recordings")).toHaveLength(1));
    expect(screen.getByRole("heading", { name: "Choose recordings to transcribe" })).toBeInTheDocument();
  });

  it("doesn't start later when Import recordings… comes after Start, before Folio could act on either", async () => {
    // Opened by the first: the speech model is still being looked for.
    const commands = invokeMock.getMockImplementation()!;
    let modelsListed = () => {};
    invokeMock.mockImplementation((command: string, args?: unknown) =>
      command === "list_model_packs"
        ? new Promise((resolve) => {
            modelsListed = () => resolve(modelPacks);
          })
        : commands(command, args),
    );
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });

    emit("tray-command", "start");
    emit("tray-command", "import");
    await act(async () => modelsListed());
    await waitFor(() => expect(called("pick_recordings")).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: /^Record/ }));

    expect(await screen.findByRole("button", { name: "Start recording" })).toBeInTheDocument();
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(called("start_recording")).toHaveLength(0);
  });

  it("opens the transcript a notification is about", async () => {
    sessions = [{ ...SECOND_SESSION, audioAvailable: true, audioExists: true }];
    render(<App />);
    await screen.findByRole("heading", { name: "Transcripts", level: 1 });

    emit("open-transcript", "second");

    await waitFor(() =>
      expect(screen.getByTestId("audio")).toHaveAttribute("src", "asset:///recordings/second.wav"),
    );
    expect(called("load_session")).toEqual([["load_session", { id: "second" }]]);
  });
});

/** A recording Folio closed during, with its transcript saved as it was made. */
const CLOSED_DURING = {
  audioPath: "/library/recordings/Recording 2026-12-17 14-02-33.wav",
  name: "Recording 2026-12-17 14-02-33",
  durationSec: 1443,
  hasNotes: true,
  savedThroughSec: 1443,
  lastSegments: [
    segment(1390, "I sent an email on the twentieth. I can forward it to you."),
    segment(1432, "That would help. I'll add it to the file today."),
  ],
  sessionId: null,
};

describe("A recording Folio closed during", () => {
  it("opens its transcript without transcribing it again", async () => {
    interrupted = [CLOSED_DURING];
    render(<App />);

    const notice = await screen.findByTestId("interrupted-recording");
    expect(notice).toHaveTextContent(
      "Recording 17 Dec 14:02 stopped at 24:03 when Folio closed. Its transcript and your notes are saved up to there.",
    );
    fireEvent.click(within(notice).getByRole("button", { name: "Open transcript" }));

    expect(
      await screen.findByText(
        "Folio closed during this recording, at 24:03. Everything said before then is here.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByTestId("paragraph")).toHaveTextContent("The local transcript is ready.");
    expect(invokeMock).toHaveBeenCalledWith(
      "open_interrupted_recording",
      expect.objectContaining({ audioPath: CLOSED_DURING.audioPath }),
    );
    expect(called("transcribe")).toHaveLength(0);
  });

  it("says how far the transcript was saved when that is well before the end", async () => {
    interrupted = [{ ...CLOSED_DURING, savedThroughSec: 730 }];
    render(<App />);

    expect(await screen.findByTestId("interrupted-recording")).toHaveTextContent(
      "Recording 17 Dec 14:02 stopped at 24:03 when Folio closed. Its transcript is saved up to 12:10. When you open it, Folio transcribes the rest from the recording. Your notes are saved too.",
    );
  });

  it("discards only once notes still being saved are, so they can't come back", async () => {
    let saved!: () => void;
    saveNotes = () => new Promise<void>((resolve) => (saved = resolve));
    await startRecordingFromSidebar();
    const box = screen.getByRole("textbox", { name: "Your notes", hidden: true });
    fireEvent.change(box, { target: { value: "Wrong client." } });
    await waitFor(() => expect(called("save_recording_notes")).toHaveLength(1), { timeout: 3000 });

    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete recording" }));

    expect(called("discard_recording")).toHaveLength(0);
    await act(async () => saved());
    await waitFor(() => expect(called("discard_recording")).toHaveLength(1));
  });

  it("offers to recover the transcript when none was saved", async () => {
    interrupted = [{ ...CLOSED_DURING, savedThroughSec: null, lastSegments: [] }];
    render(<App />);

    expect(await screen.findByRole("button", { name: "Recover transcript" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open transcript" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Continue recording" })).not.toBeInTheDocument();
  });

  it("carries on recording into one transcript, with a line where Folio closed", async () => {
    interrupted = [CLOSED_DURING];
    startRecording = () =>
      Promise.resolve({ audioPath: CLOSED_DURING.audioPath, keepsAwake: true, resumedAtSec: 1443 });
    stopRecording = () =>
      Promise.resolve({
        transcript: {
          segments: [
            segment(1432, "I'll add it to the file today."),
            segment(1449, "Sorry about that, the laptop restarted."),
          ],
        },
        speakersLabelled: false,
        note: null,
        joins: [{ atSec: 1443, resumedAt: "2026-12-17T15:10:00" }],
        recordedSec: 1481,
      });
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Continue recording" }));
    expect(
      await screen.findByRole("heading", { name: "Continue Recording 17 Dec 14:02" }),
    ).toBeInTheDocument();
    expect(screen.getByText("Where it stopped").parentElement).toHaveTextContent(
      /23:52That would help\.23:53I'll add it to the file today\./,
    );
    expect(called("start_recording")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: "Continue recording" }));
    await screen.findByText("Recording");
    expect(called("start_recording")).toEqual([
      ["start_recording", { model: "small.en", continueFrom: CLOSED_DURING.audioPath }],
    ]);
    fireEvent.click(screen.getByRole("button", { name: "Stop and create transcript" }));

    const line = await screen.findByText(
      "Folio closed at 24:03 · recording continued 17 Dec, 15:10",
    );
    const [before, after] = screen.getAllByTestId("paragraph");
    expect(before).toHaveTextContent("I'll add it to the file today.");
    expect(after).toHaveTextContent("Sorry about that, the laptop restarted.");
    expect(line.compareDocumentPosition(before!)).toBe(Node.DOCUMENT_POSITION_PRECEDING);
    expect(line.compareDocumentPosition(after!)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    await waitFor(() =>
      expect(savedTexts()).toEqual([
        "I'll add it to the file today. Sorry about that, the laptop restarted.",
      ]),
    );
    expect(savedNotes()).toEqual(["Client agreed to mediation."]);
  });
});

describe("Record more", () => {
  const OWN = {
    ...SECOND_SESSION,
    audioPath: "/library/recordings/Recording 2026-12-17 09-57-00.wav",
    audioFilename: "Recording 2026-12-17 09-57-00.wav",
  };

  /** What recording for 52 s more gives. */
  const ADDED = {
    transcript: { segments: [segment(1934, "Actually, one more thing.")] },
    speakersLabelled: false,
    note: null,
    joins: [{ atSec: 1930, resumedAt: "2026-12-17T10:30:00" }],
    recordedSec: 52,
  };

  async function openSaved(session: unknown, ownRecording: boolean): Promise<void> {
    sessions = [{ ...SECOND_SESSION, audioAvailable: true, audioExists: true }];
    loadSession = () =>
      Promise.resolve({ session, audioAvailable: true, audioExists: true, ownRecording });
    render(<App />);
    fireEvent.click(await screen.findByTestId("open-second"));
    await screen.findByTestId("paragraph");
  }

  async function startAdding(): Promise<void> {
    recordingDuration = () => Promise.resolve(1930);
    startRecording = () =>
      Promise.resolve({ audioPath: OWN.audioPath, keepsAwake: true, resumedAtSec: 1930 });
    await openSaved(OWN, true);
    fireEvent.click(screen.getByRole("button", { name: "Record more" }));
    await screen.findByText(
      "What you record now goes at the end of this transcript and its recording, from 32:10.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Start recording" }));
    await screen.findByText("Recording");
  }

  it("is offered on a recording Folio made, not on an imported one", async () => {
    await openSaved(OWN, true);
    expect(screen.getByRole("button", { name: "Record more" })).toBeInTheDocument();
  });

  it("isn't offered on an imported recording", async () => {
    await openSaved(SECOND_SESSION, false);
    expect(screen.queryByRole("button", { name: "Record more" })).not.toBeInTheDocument();
  });

  it("adds what was recorded to the end of the same transcript", async () => {
    stopRecording = () => Promise.resolve(ADDED);
    await startAdding();

    fireEvent.click(screen.getByRole("button", { name: "Stop and add to transcript" }));

    expect(
      await screen.findByText("Added 0:52 to the end of this transcript."),
    ).toBeInTheDocument();
    expect(screen.getByText("Recording continued · 17 Dec, 10:30")).toBeInTheDocument();
    await waitFor(() =>
      expect(savedTexts()).toEqual(["Second recording. Actually, one more thing."]),
    );
    expect((called("save_session")[0]![1] as { session: { id: string } }).session.id).toBe("second");
  });

  it("never puts an interrupted addition into another transcript opened meanwhile", async () => {
    const closedDuring = { ...OWN, id: "first" };
    sessions = [
      { ...closedDuring, audioAvailable: true, audioExists: true },
      { ...SECOND_SESSION, audioAvailable: true, audioExists: true },
    ];
    loadSession = () =>
      Promise.resolve({
        session: closedDuring,
        audioAvailable: true,
        audioExists: true,
        ownRecording: true,
        unsavedAddition: true,
      });
    let transcribed!: (added: unknown) => void;
    openInterrupted = () => new Promise((resolve) => (transcribed = resolve));
    render(<App />);
    fireEvent.click(await screen.findByTestId("open-first"));
    await waitFor(() => expect(called("open_interrupted_recording")).toHaveLength(1));

    loadSession = () => Promise.resolve({ session: SECOND_SESSION, audioAvailable: true });
    fireEvent.click(screen.getByRole("button", { name: /^Transcripts/ }));
    fireEvent.click(await screen.findByTestId("open-second"));
    await screen.findByTestId("paragraph");
    await act(async () => transcribed(ADDED));

    expect(screen.getByTestId("paragraph")).toHaveTextContent(/^Second recording\.$/);
    expect(called("save_session")).toHaveLength(0);
    expect(called("forget_recording_notes")).toHaveLength(0);
  });

  /** Open a transcript Folio closed while adding to. `transcribed` ends that part's transcription. */
  async function openClosedWhileAdding(
    session: unknown = OWN,
  ): Promise<{ transcribed: () => Promise<void> }> {
    let finish!: (added: unknown) => void;
    openInterrupted = () => new Promise((resolve) => (finish = resolve));
    sessions = [{ ...SECOND_SESSION, audioAvailable: true, audioExists: true }];
    loadSession = () =>
      Promise.resolve({
        session,
        audioAvailable: true,
        audioExists: true,
        ownRecording: true,
        unsavedAddition: true,
      });
    render(<App />);
    fireEvent.click(await screen.findByTestId("open-second"));
    await waitFor(() => expect(called("open_interrupted_recording")).toHaveLength(1));
    return { transcribed: () => act(async () => finish(ADDED)) };
  }

  function savedSessions(): { lastAddition?: string }[] {
    return called("save_session").map(([, args]) => (args as { session: object }).session);
  }

  it("saves which addition a transcript holds, so it is never added twice", async () => {
    stopRecording = () => Promise.resolve(ADDED);
    await startAdding();
    fireEvent.click(screen.getByRole("button", { name: "Stop and add to transcript" }));
    await waitFor(() => expect(savedSessions()).toHaveLength(1));
    expect(savedSessions()[0]!.lastAddition).toBe("2026-12-17T10:30:00");

    fireEvent.doubleClick(screen.getAllByTestId("paragraph")[0]!);
    const editor = screen.getByTestId("edit-sent-0");
    fireEvent.change(editor, { target: { value: "Second recording, corrected." } });
    fireEvent.blur(editor);

    await waitFor(() => expect(savedSessions()).toHaveLength(2), { timeout: 3000 });
    expect(savedSessions()[1]!.lastAddition).toBe("2026-12-17T10:30:00");
  });

  it("saves an interrupted addition without leaving the page opened meanwhile", async () => {
    const { transcribed } = await openClosedWhileAdding();
    fireEvent.click(screen.getByRole("button", { name: /^Transcripts/ }));

    await transcribed();

    await waitFor(() =>
      expect(savedTexts()).toEqual(["Second recording. Actually, one more thing."]),
    );
    expect(screen.getByTestId("open-second")).toBeInTheDocument();
  });

  it("goes back to an interrupted addition when its transcript is opened again", async () => {
    const { transcribed } = await openClosedWhileAdding();
    fireEvent.click(screen.getByRole("button", { name: /^Transcripts/ }));

    fireEvent.click(await screen.findByTestId("open-second"));
    await transcribed();

    expect(await screen.findByText("Added 0:52 to the end of this transcript.")).toBeInTheDocument();
    expect(called("open_interrupted_recording")).toHaveLength(1);
  });

  it("doesn't bring back a transcript removed while its interrupted addition was transcribed", async () => {
    const { transcribed } = await openClosedWhileAdding();
    fireEvent.click(screen.getByRole("button", { name: /^Transcripts/ }));
    fireEvent.click(await screen.findByTestId("delete-second"));
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(called("delete_session")).toHaveLength(1));

    await transcribed();

    expect(called("save_session")).toHaveLength(0);
    expect(called("forget_recording_notes")).toHaveLength(0);
  });

  it("keeps notes cleared while adding cleared, and takes the notice away", async () => {
    recoverRecording = () => Promise.resolve({ notes: "" });
    // On Windows the notice has the long form of the path the transcript has.
    const audioPath = "C:\\Users\\sam\\library\\recordings\\Recording 2026-12-17 09-57-00.wav";
    interrupted = [{ ...CLOSED_DURING, audioPath: `\\\\?\\${audioPath}`, sessionId: "second" }];
    const { transcribed } = await openClosedWhileAdding({
      ...OWN,
      audioPath,
      notes: "Ask about the lease.",
    });

    await transcribed();

    await waitFor(() => expect(savedNotes()).toEqual([""]));
    expect(screen.queryByTestId("interrupted-recording")).not.toBeInTheDocument();
  });

  it("leaves the transcript as it was when the new part is discarded", async () => {
    await startAdding();

    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(
      screen.getByText("Delete what you've just recorded? The transcript stays as it was."),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Delete new recording" }));

    expect(await screen.findByTestId("paragraph")).toHaveTextContent(/^Second recording\./);
    expect(called("discard_recording")).toHaveLength(1);
    expect(called("save_session")).toHaveLength(0);
  });
});

describe("This computer", () => {
  async function openModels(): Promise<void> {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Models & settings/ }));
  }

  it("says what an Essentials computer can do, with advice for the next laptop", async () => {
    deviceProfile = () => Promise.resolve(ESSENTIALS);
    await openModels();

    expect(
      await screen.findByText("Folio works well on this computer for transcribing and recording."),
    ).toBeInTheDocument();
    expect(screen.getByText("about 15 minutes")).toBeInTheDocument();
    expect(screen.getByText(/Ask for 16 GB of memory/)).toBeInTheDocument();
  });

  it("gives no laptop advice on a Standard computer", async () => {
    await openModels();

    expect(
      await screen.findByText("Folio runs everything it offers on this computer."),
    ).toBeInTheDocument();
    expect(screen.getByText("about 6 minutes")).toBeInTheDocument();
    expect(screen.queryByText(/Ask for 16 GB of memory/)).not.toBeInTheDocument();
  });

  it("shows the microphone that is the default when Models & settings opens", async () => {
    render(<App />);
    await screen.findByRole("button", { name: /^Models & settings/ });
    // A USB microphone is plugged in after launch.
    deviceProfile = () =>
      Promise.resolve({
        ...STANDARD,
        microphone: { name: "USB Conference Mic", processing: "always" },
      });
    fireEvent.click(screen.getByRole("button", { name: /^Models & settings/ }));

    expect(await screen.findByText("USB Conference Mic")).toBeInTheDocument();
  });

  it("says Windows can't skip a microphone's effects, not that they're on", async () => {
    deviceProfile = () =>
      Promise.resolve({
        ...STANDARD,
        microphone: { name: "Microphone (Conexant SmartAudio HD)", processing: "always" },
      });
    await openModels();

    expect(
      await screen.findByText(
        /Windows can't give Folio this microphone's sound without its effects, if it has any\./,
      ),
    ).toBeInTheDocument();
  });

  it("says the computer wasn't checked when the check fails", async () => {
    deviceProfile = () => Promise.reject(new Error("PowerShell blocked"));
    await openModels();

    expect(await screen.findByText("Not checked")).toBeInTheDocument();
    expect(screen.getByText(/couldn't check this computer/)).toBeInTheDocument();
  });

  it("hints on Record to close apps on Essentials only, until dismissed", async () => {
    deviceProfile = () => Promise.resolve(ESSENTIALS);
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));

    expect(await screen.findByText(/This computer has 8 GB of memory/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Got it" }));
    expect(screen.queryByText(/This computer has 8 GB of memory/)).not.toBeInTheDocument();
  });

  it("shows no hint on Record on a Standard computer", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /^Record/ }));

    await screen.findByRole("button", { name: "Start recording" });
    expect(screen.queryByText(/This computer has/)).not.toBeInTheDocument();
  });

  async function chooseOnImport(): Promise<void> {
    render(<App />);
    await screen.findByText("Import your first recording");
    fireEvent.click(screen.getAllByRole("button", { name: /Import recording/ })[0]!);
    fireEvent.click(await screen.findByRole("button", { name: "Choose recordings…" }));
  }

  it("estimates on Import how long the chosen recording takes on this computer", async () => {
    deviceProfile = () => Promise.resolve(ESSENTIALS);
    // 48 min 12 s at 15 minutes per hour of audio.
    recordingDuration = () => Promise.resolve(2892);
    await chooseOnImport();

    expect(await screen.findByTestId("import-estimate")).toHaveTextContent(
      "Ready to transcribe: about 12 minutes on this computer.",
    );
    expect(invokeMock).toHaveBeenCalledWith("recording_duration", {
      path: "/recordings/interview.wav",
    });
  });

  it("says on Import that it can't estimate when the computer wasn't checked", async () => {
    deviceProfile = () => Promise.reject(new Error("PowerShell blocked"));
    await chooseOnImport();

    expect(await screen.findByTestId("import-estimate")).toHaveTextContent(
      "Folio can't estimate the time on this computer.",
    );
  });
});
