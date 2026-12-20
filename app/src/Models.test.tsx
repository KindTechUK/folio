import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, render, screen, fireEvent, waitFor } from "@testing-library/react";
import type { PackStatus } from "./Models";

// Mock the Tauri IPC + dialog so the component can be exercised in jsdom. The
// backend's real verify/import logic is covered by the Rust `verify_pack_dir`
// tests against the shared fixtures; here we assert the UI renders the
// verified/rejected status the backend reports and gates import on it.
const invokeMock = vi.fn();
const openMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invokeMock(...a) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: (...a: unknown[]) => openMock(...a) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import Models, { selectAsrModel } from "./Models";

const verified: PackStatus = {
  dir: "whisper-small-en",
  id: "whisper-small-en",
  version: "1.2.0",
  engine: "sherpa-onnx",
  task: "asr",
  attribution: "OpenAI Whisper",
  verified: true,
  reason: null,
};
const rejected: PackStatus = {
  dir: "tampered-pack",
  id: "tampered-pack",
  version: "1.0.0",
  engine: "sherpa-onnx",
  task: "asr",
  attribution: "Someone",
  verified: false,
  reason: "weights hash mismatch (tampered or corrupt)",
};

/** A backend with no packs installed whose import adds `verified`. */
function importsVerified() {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "list_model_packs") return Promise.resolve([]);
    if (cmd === "import_model_pack") return Promise.resolve(verified);
    throw new Error(`unexpected command ${cmd}`);
  });
}

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
});

describe("Models view", () => {
  it("selects the engine model provided by a verified ASR pack", () => {
    expect(selectAsrModel([verified])).toBe("small.en");
    expect(selectAsrModel([{ ...verified, id: "asr-parakeet-v2" }])).toBe("parakeet");
    expect(selectAsrModel([{ ...verified, verified: false }])).toBeNull();
    expect(selectAsrModel([{ ...verified, task: "diarization" }])).toBeNull();
  });

  it("lists packs with verified ✓ and rejected ✗ + reason", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_model_packs") return Promise.resolve([verified, rejected]);
      throw new Error(`unexpected command ${cmd}`);
    });

    render(<Models />);

    expect(await screen.findByText(/✓ verified/)).toBeInTheDocument();
    expect(screen.getByText(/✗ rejected/)).toBeInTheDocument();
    expect(screen.getByText("whisper-small-en")).toBeInTheDocument();
    // the rejection reason is surfaced
    expect(
      screen.getByText("weights hash mismatch (tampered or corrupt)"),
    ).toBeInTheDocument();
  });

  it("shows 'no packs' when the dir is empty", async () => {
    invokeMock.mockResolvedValue([]);
    render(<Models />);
    expect(await screen.findByText(/No model packs installed/)).toBeInTheDocument();
  });

  it("says the speech model came with Folio when the full installer included it", async () => {
    const parakeet = { ...verified, dir: "asr-parakeet-tdt-0.6b-v2", id: "asr-parakeet-tdt-0.6b-v2" };
    invokeMock.mockResolvedValue([{ ...parakeet, included: true }]);

    render(<Models />);

    expect(await screen.findByText("Parakeet, English")).toBeInTheDocument();
    expect(
      screen.getByText("Came with Folio. Folio checked its signature, so it’s the genuine model."),
    ).toBeInTheDocument();
  });

  it("surfaces the rejection reason and does not list an unsigned import as verified", async () => {
    // initial list empty; the import is rejected (fail closed).
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_model_packs") return Promise.resolve([]);
      if (cmd === "import_model_pack")
        return Promise.resolve({
          ...rejected,
          dir: "unsigned-pack",
          id: "unsigned-pack",
          reason: "signature invalid (unsigned or untrusted pack)",
        } satisfies PackStatus);
      throw new Error(`unexpected command ${cmd}`);
    });
    openMock.mockResolvedValue("/some/picked/dir");

    render(<Models />);
    await screen.findByText(/No model packs installed/);

    fireEvent.click(await screen.findByRole("button", { name: "Choose the file…" }));

    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toMatch(
        /signature invalid \(unsigned or untrusted pack\)/,
      ),
    );
    expect(screen.queryByText(/✓ verified/)).not.toBeInTheDocument();
    // import_model_pack was called with the camelCase srcDir arg.
    expect(invokeMock).toHaveBeenCalledWith("import_model_pack", {
      srcDir: "/some/picked/dir",
    });
  });

  it("Choose the file… opens a picker filtered to .zip and imports the chosen file", async () => {
    importsVerified();
    openMock.mockResolvedValue("/Users/sam/Desktop/asr-parakeet-tdt-0.6b-v2.zip");

    render(<Models />);
    fireEvent.click(await screen.findByRole("button", { name: "Choose the file…" }));

    expect(await screen.findByText("Speech model added")).toBeInTheDocument();
    expect(openMock).toHaveBeenCalledWith({
      filters: [{ name: "Folio model pack", extensions: ["zip"] }],
    });
    expect(invokeMock).toHaveBeenCalledWith("import_model_pack", {
      srcDir: "/Users/sam/Desktop/asr-parakeet-tdt-0.6b-v2.zip",
    });
  });

  it("an import still running on coming back to Models & settings keeps its bar, then shows the result", async () => {
    let installed: PackStatus[] = [];
    let finish: (pack: PackStatus) => void = () => {};
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_model_packs") return Promise.resolve(installed);
      if (cmd === "import_model_pack") return new Promise<PackStatus>((resolve) => (finish = resolve));
      throw new Error(`unexpected command ${cmd}`);
    });
    openMock.mockResolvedValue("/Users/sam/Downloads/asr-parakeet-tdt-0.6b-v2.zip");

    const left = render(<Models />);
    fireEvent.click(await screen.findByRole("button", { name: "Choose the file…" }));
    await screen.findByRole("progressbar", { name: "Adding asr-parakeet-tdt-0.6b-v2.zip" });
    left.unmount();
    render(<Models />);

    expect(
      await screen.findByRole("progressbar", { name: "Adding asr-parakeet-tdt-0.6b-v2.zip" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Choose the file…" })).not.toBeInTheDocument();

    installed = [verified];
    finish(verified);

    expect(await screen.findByText("Speech model added")).toBeInTheDocument();
    expect(await screen.findByText(/✓ verified/)).toBeInTheDocument();
  });

  it("a speech pack chosen from Add speaker labels… shows as the speech model, not as speaker labels", async () => {
    importsVerified();
    openMock.mockResolvedValue("/Users/sam/Downloads/asr-parakeet-tdt-0.6b-v2.zip");

    render(<Models />);
    fireEvent.click(await screen.findByRole("button", { name: "Add speaker labels…" }));

    expect(await screen.findByText("Speech model added")).toBeInTheDocument();
    expect(screen.queryByText("✓ Added")).not.toBeInTheDocument();
  });

  it("disables adding another pack while one is being verified", async () => {
    let finish: (pack: PackStatus) => void = () => {};
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_model_packs") return Promise.resolve([]);
      if (cmd === "import_model_pack") return new Promise<PackStatus>((resolve) => (finish = resolve));
      throw new Error(`unexpected command ${cmd}`);
    });
    openMock.mockResolvedValue("/some/picked/dir");

    render(<Models />);
    await screen.findByText(/No model packs installed/);
    fireEvent.click(screen.getByRole("button", { name: "Choose the file…" }));

    expect(await screen.findByRole("button", { name: "Add speaker labels…" })).toBeDisabled();

    finish(verified);
    expect(await screen.findByText("Speech model added")).toBeInTheDocument();
  });
});

describe("Recording from anywhere", () => {
  const settings = {
    keepInTray: false,
    showInMenuBar: true,
    openAtLogin: false,
    shortcut: "Ctrl+Alt+R",
  };

  /** A Windows backend holding `settings`, refused `shortcutTaken` if given. */
  function holdsSettings(shortcutTaken: string | null = null) {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Edg/131.0.0.0",
    );
    let saved = { ...settings, shortcutTaken };
    invokeMock.mockImplementation((cmd: string, args?: { settings: typeof settings }) => {
      if (cmd === "list_model_packs") return Promise.resolve([]);
      if (cmd === "get_settings") return Promise.resolve(saved);
      if (cmd === "set_settings") {
        saved = { ...args!.settings, shortcutTaken: null };
        return Promise.resolve(saved);
      }
      if (cmd === "choose_shortcut") return Promise.resolve();
      throw new Error(`unexpected command ${cmd}`);
    });
  }

  afterEach(() => void vi.restoreAllMocks());

  it("saves each choice as it is made", async () => {
    holdsSettings();
    render(<Models />);

    const keep = await screen.findByRole("checkbox", {
      name: "Keep Folio in the tray when I close its window",
    });
    fireEvent.click(keep);
    await waitFor(() => expect(keep).toBeChecked());
    expect(invokeMock).toHaveBeenLastCalledWith("set_settings", {
      settings: { ...settings, keepInTray: true },
    });

    const login = screen.getByRole("checkbox", { name: "Start Folio when I sign in to Windows" });
    fireEvent.click(login);
    await waitFor(() => expect(login).toBeChecked());
    expect(invokeMock).toHaveBeenLastCalledWith("set_settings", {
      settings: { ...settings, keepInTray: true, openAtLogin: true },
    });
  });

  it("keeps both of two choices made in quick succession", async () => {
    holdsSettings();
    const commands = invokeMock.getMockImplementation()!;
    // The first save takes a while.
    const first: { finish?: () => void } = {};
    invokeMock.mockImplementation((cmd: string, args?: unknown) => {
      if (cmd !== "set_settings" || first.finish) return commands(cmd, args);
      return new Promise((resolve) => {
        first.finish = () => resolve(commands(cmd, args));
      });
    });
    render(<Models />);
    const keep = await screen.findByRole("checkbox", {
      name: "Keep Folio in the tray when I close its window",
    });
    const login = screen.getByRole("checkbox", { name: "Start Folio when I sign in to Windows" });

    fireEvent.click(keep);
    fireEvent.click(login);
    await waitFor(() => expect(first.finish).toBeDefined());
    first.finish!();

    await waitFor(() => {
      expect(keep).toBeChecked();
      expect(login).toBeChecked();
    });
    expect(invokeMock).toHaveBeenLastCalledWith("set_settings", {
      settings: { ...settings, keepInTray: true, openAtLogin: true },
    });
  });

  it("doesn't record when the current shortcut is pressed as the new one", async () => {
    holdsSettings();
    render(<Models />);

    fireEvent.click(await screen.findByRole("button", { name: "Change…" }));
    expect(invokeMock).toHaveBeenLastCalledWith("choose_shortcut", { choosing: true });

    fireEvent.keyDown(window, { code: "Escape", key: "Escape" });
    expect(invokeMock).toHaveBeenLastCalledWith("choose_shortcut", { choosing: false });
  });

  it("says the new shortcut once it is set", async () => {
    holdsSettings();
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
    );
    render(<Models />);

    fireEvent.click(await screen.findByRole("button", { name: "Change…" }));
    fireEvent.keyDown(window, { code: "KeyK", key: "k", ctrlKey: true, altKey: true });

    expect(await screen.findByText("Shortcut is now Control-Option-K")).toHaveAttribute(
      "role",
      "status",
    );
  });

  it("doesn't say a shortcut another app still has is now in use", async () => {
    holdsSettings("Ctrl+Alt+R");
    const commands = invokeMock.getMockImplementation()!;
    // The same keys again: another app still has them, and the backend keeps the one before.
    invokeMock.mockImplementation((cmd: string, args?: unknown) =>
      cmd === "set_settings"
        ? Promise.resolve({ ...settings, shortcutTaken: "Ctrl+Alt+R" })
        : commands(cmd, args),
    );
    render(<Models />);

    fireEvent.click(await screen.findByRole("button", { name: "Change…" }));
    fireEvent.keyDown(window, { code: "KeyR", key: "r", ctrlKey: true, altKey: true });
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_settings", { settings }),
    );
    // Let the save's reply land.
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));

    expect(screen.queryByText(/Shortcut is now/)).not.toBeInTheDocument();
  });

  it("says when another app already uses the shortcut", async () => {
    holdsSettings("Ctrl+Alt+R");
    render(<Models />);

    expect(
      await screen.findByText("Another app already uses Ctrl+Alt+R. Choose other keys with Change…"),
    ).toBeInTheDocument();
  });
});
