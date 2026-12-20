import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { KeyboardLayout } from "./shortcut";
import {
  keyboardLayout,
  macShortcutName,
  shortcutFrom,
  shortcutKeys,
  shortcutText,
} from "./shortcut";
import { isWindows } from "./TitleBar";
import { Button } from "./ui";

/** Mirrors the Rust `Settings` (settings.rs). */
interface Settings {
  keepInTray: boolean;
  showInMenuBar: boolean;
  openAtLogin: boolean;
  shortcut: string;
}

/** Mirrors the Rust `SettingsView`. */
interface SettingsView extends Settings {
  /** The shortcut another app already uses, when Folio couldn't have it. */
  shortcutTaken: string | null;
}

function Option({
  checked,
  onChange,
  title,
  children,
}: {
  checked: boolean;
  onChange: (on: boolean) => void;
  title: string;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <label className="anywhere-option">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
        aria-labelledby={`${id}-title`}
        aria-describedby={`${id}-more`}
      />
      <span>
        <strong id={`${id}-title`}>{title}</strong>
        <span id={`${id}-more`}>{children}</span>
      </span>
    </label>
  );
}

/** "Recording from anywhere" on Models & settings. Not shown where Folio can't (Linux). */
export default function RecordFromAnywhere() {
  const [settings, setSettingsState] = useState<SettingsView | null>(null);
  // The settings as last saved, and the change being saved now.
  const latest = useRef<SettingsView | null>(null);
  const saving = useRef<Promise<unknown>>(Promise.resolve());
  const setSettings = (view: SettingsView) => {
    latest.current = view;
    setSettingsState(view);
  };
  const [error, setError] = useState("");
  // Waiting for the keys of a new shortcut.
  const [choosing, setChoosing] = useState(false);
  const [unusable, setUnusable] = useState(false);
  // Said once a new shortcut is in force.
  const [changedTo, setChangedTo] = useState("");
  const windows = isWindows();
  // How a screen reader should say it: words on a Mac, where the symbols are easy to mix up.
  const spoken = (shortcut: string) => (windows ? shortcutText(shortcut) : macShortcutName(shortcut));

  useEffect(() => {
    let left = false;
    void (async () => {
      try {
        const view = await invoke<SettingsView | null>("get_settings");
        if (!left && view?.shortcut) setSettings(view);
      } catch {
        // Recording from Folio's window doesn't need this card.
      }
    })();
    return () => {
      left = true;
    };
  }, []);

  /**
   * One change at a time, each on top of the last, so a quick second one keeps
   * the first. Resolves to whether it was saved.
   */
  function change(changed: Partial<Settings>): Promise<boolean> {
    setError("");
    setChangedTo("");
    const saved: Promise<boolean> = saving.current.then(async () => {
      if (!latest.current) return false;
      const { shortcutTaken: _, ...current } = latest.current;
      try {
        setSettings(await invoke<SettingsView>("set_settings", { settings: { ...current, ...changed } }));
        return true;
      } catch (e) {
        setError(String(e));
        return false;
      }
    });
    saving.current = saved;
    return saved;
  }

  useEffect(() => {
    if (!choosing) return;
    // Pressing the shortcut Folio has would start a recording.
    void invoke("choose_shortcut", { choosing: true });
    // Which letter each key makes, where the keyboard isn't laid out as in the US.
    let layout: KeyboardLayout | undefined;
    void keyboardLayout().then((map) => (layout = map));
    const stop = () => setChoosing(false);
    const press = (event: KeyboardEvent) => {
      // Tab still moves on, so the keyboard is never caught here.
      if (event.code === "Tab") return stop();
      event.preventDefault();
      event.stopPropagation();
      if (event.code === "Escape") return stop();
      const shortcut = shortcutFrom(event, layout);
      setUnusable(shortcut === null);
      if (shortcut && shortcut !== "incomplete") {
        stop();
        void change({ shortcut }).then((saved) => {
          // Not when another app has them (the note below says so), even keys
          // that were already the shortcut, nor when it couldn't be saved.
          const now = latest.current;
          if (saved && now?.shortcut === shortcut && !now.shortcutTaken) {
            setChangedTo(`Shortcut is now ${spoken(shortcut)}`);
          }
        });
      }
    };
    window.addEventListener("keydown", press, true);
    window.addEventListener("blur", stop);
    return () => {
      window.removeEventListener("keydown", press, true);
      window.removeEventListener("blur", stop);
      void invoke("choose_shortcut", { choosing: false });
    };
  }, [choosing]);

  if (!settings) return null;

  return (
    <section className="model-card" aria-labelledby="anywhere-title">
      <h2 id="anywhere-title">Recording from anywhere</h2>

      {windows ? (
        <Option
          checked={settings.keepInTray}
          onChange={(keepInTray) => void change({ keepInTray })}
          title="Keep Folio in the tray when I close its window"
        >
          Off: closing the window quits Folio, unless it is recording. On: the tray menu and shortcut
          keep working with the window closed.
        </Option>
      ) : (
        <Option
          checked={settings.showInMenuBar}
          onChange={(showInMenuBar) => void change({ showInMenuBar })}
          title="Show Folio in the menu bar"
        >
          Start, pause and stop from the menu bar, with the window closed.
        </Option>
      )}

      <div className="anywhere-shortcut" role="group" aria-labelledby="anywhere-shortcut-title">
        <strong id="anywhere-shortcut-title">Shortcut to start or stop recording</strong>
        <div className="anywhere-keys">
          {choosing ? (
            <span role="status">Press the new keys…</span>
          ) : (
            <span>
              {shortcutKeys(settings.shortcut).map((key, i) => (
                <span key={key}>
                  {i > 0 && (windows ? " + " : " ")}
                  <span className="key">{key}</span>
                </span>
              ))}
            </span>
          )}
          <Button
            onClick={() => {
              setUnusable(false);
              setChoosing(!choosing);
            }}
          >
            {choosing ? "Cancel" : "Change…"}
          </Button>
        </div>
        {choosing && unusable && (
          <span className="anywhere-problem" role="alert">
            Hold {windows ? "Ctrl or Alt" : "Control, Option or Command"} and press a letter, a number
            or an F key
          </span>
        )}
        {!choosing && settings.shortcutTaken && (
          <span className="anywhere-problem" role="alert">
            Another app already uses {spoken(settings.shortcutTaken)}. Choose other keys with
            Change…
          </span>
        )}
        <span className="sr-only" role="status">
          {changedTo}
        </span>
        <span className="anywhere-note">
          {windows
            ? "Works in any app while Folio is running. If another app already uses it, Folio says so here."
            : `${macShortcutName(settings.shortcut)}. Works in any app while Folio is running, with no extra Mac permission.`}
        </span>
      </div>

      <Option
        checked={settings.openAtLogin}
        onChange={(openAtLogin) => void change({ openAtLogin })}
        title={windows ? "Start Folio when I sign in to Windows" : "Open Folio when I log in"}
      >
        {windows
          ? "It opens in the tray. The microphone stays off until you record."
          : "It opens in the menu bar, with no window. The microphone stays off until you record."}
      </Option>

      {!windows && (
        <p className="anywhere-note">
          The first time Folio sends a notification, macOS asks whether to allow them. Folio works the
          same if you don’t.
        </p>
      )}

      {error && (
        <span className="anywhere-problem" role="alert">
          {error}
        </span>
      )}
    </section>
  );
}
