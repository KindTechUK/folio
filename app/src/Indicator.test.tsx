import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";

const emitMock = vi.fn((..._args: unknown[]) => Promise.resolve());
// Event handlers registered through `listen`, so tests can emit backend events.
let handlers: Record<string, (event: { payload: unknown }) => void>;

vi.mock("@tauri-apps/api/event", () => ({
  emit: (...args: unknown[]) => emitMock(...args),
  listen: (name: string, handler: (event: { payload: unknown }) => void) => {
    handlers[name] = handler;
    return Promise.resolve(() => {});
  },
}));

import Indicator from "./Indicator";

/** The backend says what the recording is doing, 24 minutes and 3 seconds in. */
async function tell(phase: string) {
  await act(async () =>
    handlers["recording-status"]!({
      payload: { phase, elapsedS: 1443, name: "Recording 17 Dec 15:10" },
    }),
  );
}

beforeEach(() => {
  handlers = {};
  emitMock.mockClear();
  // jsdom lays nothing out, so there is no size to report.
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    disconnect() {}
  });
});

describe("The tab on the edge of the screen", () => {
  it("is named with what Folio is doing and for how long", async () => {
    render(<Indicator />);
    await tell("recording");

    expect(
      screen.getByRole("button", { name: "Folio, recording 24:03. Show controls" }),
    ).toBeInTheDocument();
  });

  it("sends Pause and Stop to Folio", async () => {
    render(<Indicator />);
    await tell("recording");
    fireEvent.click(
      screen.getByRole("button", { name: "Folio, recording 24:03. Show controls" }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    expect(emitMock).toHaveBeenLastCalledWith("tray-command", "pause");

    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(emitMock).toHaveBeenLastCalledWith("tray-command", "stop");
  });

  it("says the recording is finishing, then where its transcript is, after Stop", async () => {
    render(<Indicator />);
    await tell("recording");
    await tell("finishing");
    fireEvent.click(screen.getByRole("button", { name: "Hide controls" }));

    expect(
      screen.getByRole("button", { name: "Folio, finishing 24:03. Show controls" }),
    ).toBeInTheDocument();

    await tell("saved");

    expect(screen.getByText("Recording 17 Dec 15:10 is in Transcripts.")).toBeInTheDocument();
  });

  it("names its › button Close once the transcript is saved, and closes", async () => {
    render(<Indicator />);
    await tell("recording");
    await tell("finishing");
    await tell("saved");

    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    expect(emitMock).toHaveBeenLastCalledWith("indicator-done");
  });

  it("starts small again for the next recording", async () => {
    render(<Indicator />);
    await tell("recording");
    await tell("finishing");
    await tell("saved");
    await tell("recording");

    expect(
      screen.getByRole("button", { name: "Folio, recording 24:03. Show controls" }),
    ).toBeInTheDocument();
  });
});
