import { afterEach, describe, expect, it, vi } from "vitest";
import { shortcutFrom } from "./shortcut";

afterEach(() => void vi.restoreAllMocks());

describe("A new shortcut", () => {
  it("is the letter marked on the key on Windows, wherever the keyboard has it", () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Edg/131.0.0.0",
    );
    // A German keyboard has Y where a US one has Z.
    const german = new Map([
      ["KeyZ", "y"],
      ["KeyY", "z"],
    ]);
    const pressed = { code: "KeyZ", ctrlKey: true, altKey: true, shiftKey: false, metaKey: false };

    expect(shortcutFrom(pressed, german)).toBe("Ctrl+Alt+Y");
  });
});
