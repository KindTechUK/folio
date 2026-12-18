// The shortcut that starts and stops recording, as the backend keeps it
// ("Ctrl+Alt+R" on every system) and as people on each system read it.

import { isWindows } from "./TitleBar";

const MAC_SYMBOLS: Record<string, string> = { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Super: "⌘" };
const MAC_NAMES: Record<string, string> = {
  Ctrl: "Control",
  Alt: "Option",
  Shift: "Shift",
  Super: "Command",
};

/** Its keys, as they're marked on this system's keyboards. */
export function shortcutKeys(shortcut: string): string[] {
  const keys = shortcut.split("+");
  return isWindows() ? keys : keys.map((key) => MAC_SYMBOLS[key] ?? key);
}

/** On one line: "Ctrl+Alt+R", or "⌃⌥R" on a Mac. */
export function shortcutText(shortcut: string): string {
  return shortcutKeys(shortcut).join(isWindows() ? "+" : "");
}

/** Said in words on a Mac, where the symbols are easy to mix up: "Control-Option-R". */
export function macShortcutName(shortcut: string): string {
  return shortcut
    .split("+")
    .map((key) => MAC_NAMES[key] ?? key)
    .join("-");
}

type Pressed = Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">;

/** Which character each key makes on this keyboard, by its `code`. */
export type KeyboardLayout = ReadonlyMap<string, string>;

/** This keyboard's layout, where the webview can say: WebView2 can, Safari can't. */
export async function keyboardLayout(): Promise<KeyboardLayout | undefined> {
  const keyboard = (navigator as { keyboard?: { getLayoutMap?: () => Promise<KeyboardLayout> } })
    .keyboard;
  try {
    return await keyboard?.getLayoutMap?.();
  } catch {
    return undefined;
  }
}

/**
 * The shortcut a key press makes: a letter, number or F key held with Ctrl or
 * Alt (or Command on a Mac). "incomplete" while only those are held, and null
 * for anything else. Reads the key's place, not its character, which Option
 * changes on a Mac. Windows finds a letter by what the key is marked with, so
 * there the letter is the one `layout` gives the key, when it gives one.
 */
export function shortcutFrom(
  event: Pressed,
  layout?: KeyboardLayout,
): string | "incomplete" | null {
  if (/^(Control|Alt|Shift|Meta|OS)/.test(event.code)) return "incomplete";
  const key = /^(?:Key([A-Z])|Digit([0-9])|(F(?:[1-9]|1[0-2])))$/.exec(event.code);
  const command = event.metaKey && !isWindows();
  if (!key || !(event.ctrlKey || event.altKey || command)) return null;
  const held = [
    event.ctrlKey && "Ctrl",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    command && "Super",
  ];
  const marked = isWindows() && key[1] ? layout?.get(event.code)?.toUpperCase() : undefined;
  const letter = marked && /^[A-Z]$/.test(marked) ? marked : key[1];
  return [...held.filter(Boolean), letter ?? key[2] ?? key[3]].join("+");
}
