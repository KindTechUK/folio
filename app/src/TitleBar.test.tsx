import { afterEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";

const minimize = vi.fn(() => Promise.resolve());
const toggleMaximize = vi.fn(() => Promise.resolve());
const close = vi.fn(() => Promise.resolve());
let maximized = false;

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    minimize,
    toggleMaximize,
    close,
    isMaximized: () => Promise.resolve(maximized),
    onResized: () => Promise.resolve(() => {}),
  }),
}));

import TitleBar from "./TitleBar";

const WINDOWS_UA =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
const MAC_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

function asUserAgent(ua: string) {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(ua);
}

afterEach(() => {
  vi.restoreAllMocks();
  minimize.mockClear();
  toggleMaximize.mockClear();
  close.mockClear();
  maximized = false;
});

describe("TitleBar on Windows", () => {
  it("minimises, maximises and closes the window", async () => {
    asUserAgent(WINDOWS_UA);
    render(<TitleBar />);

    fireEvent.click(screen.getByRole("button", { name: "Minimise" }));
    fireEvent.click(await screen.findByRole("button", { name: "Maximise" }));
    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    expect(minimize).toHaveBeenCalledTimes(1);
    expect(toggleMaximize).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledTimes(1);
  });

  it("names the middle button Restore down when the window is maximised", async () => {
    asUserAgent(WINDOWS_UA);
    maximized = true;
    render(<TitleBar />);

    expect(await screen.findByRole("button", { name: "Restore down" })).toBeInTheDocument();
  });
});

describe("TitleBar elsewhere", () => {
  it("draws no caption buttons", () => {
    asUserAgent(MAC_UA);
    render(<TitleBar />);

    expect(screen.queryByRole("button", { name: "Minimise" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Maximise" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Close" })).not.toBeInTheDocument();
  });
});
