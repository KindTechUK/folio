import { act, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import MicrophoneChoice from "./MicrophoneChoice";

const BUILT_IN = { id: "coreaudio:BuiltInMicrophoneDevice", name: "MacBook Pro Microphone" };
const JABRA = { id: "coreaudio:00-11-22:input", name: "Jabra Speak 510" };

afterEach(() => vi.useRealTimers());

it("lists a microphone plugged in while the page is open", async () => {
  vi.useFakeTimers();
  let connected = [BUILT_IN];
  invokeMock.mockImplementation(async () => ({
    defaultName: "MacBook Pro Microphone",
    connected,
    chosen: null,
  }));
  render(<MicrophoneChoice />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  const list = screen.getByRole("combobox", { name: "Microphone" });
  expect(within(list).queryByRole("option", { name: "Jabra Speak 510" })).toBeNull();

  connected = [BUILT_IN, JABRA];
  await act(() => vi.advanceTimersByTimeAsync(3000));

  expect(within(list).getByRole("option", { name: "Jabra Speak 510" })).toBeInTheDocument();
});
