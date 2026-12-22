import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isWindows } from "./TitleBar";
import { Banner } from "./ui";

/** A microphone someone can choose: its stable id and its name. */
interface Microphone {
  id: string;
  name: string;
}

interface Microphones {
  defaultName: string | null;
  connected: Microphone[];
  /** The saved choice, connected or not; null means the system default. */
  chosen: Microphone | null;
}

/** The option for the system default. Device ids are never empty. */
const SYSTEM_DEFAULT = "";

/** How often the list is read again, so one plugged in or unplugged shows. */
const LIST_EVERY_MS = 3000;

/**
 * Which microphone recording uses. Listing them doesn't open one: the
 * microphone stays off until recording starts.
 */
export default function MicrophoneChoice({ disabled = false }: { disabled?: boolean }) {
  const [microphones, setMicrophones] = useState<Microphones | null>(null);
  // Why they couldn't be listed: shown only until there's a list to keep.
  const [listError, setListError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    let timer: number | undefined;
    const list = async () => {
      try {
        const found = await invoke<Microphones>("list_microphones");
        if (!current) return;
        // The choice is changed only here, so a list asked for before a change
        // must not put the old one back.
        setMicrophones((m) => (m ? { ...found, chosen: m.chosen } : found));
      } catch (e) {
        if (!current) return;
        setListError(`Couldn't list the microphones. Details: ${String(e)}`);
      }
      timer = window.setTimeout(() => void list(), LIST_EVERY_MS);
    };
    void list();
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, []);

  if (!microphones) {
    return listError ? <Banner variant="warning" role="alert">{listError}</Banner> : null;
  }
  const { defaultName, connected, chosen } = microphones;
  // Found by id, else by name, as recording finds it.
  const present = chosen
    ? (connected.find((m) => m.id === chosen.id) ?? connected.find((m) => m.name === chosen.name))
    : undefined;
  const missing = present ? null : chosen;
  const value = (present ?? chosen)?.id ?? SYSTEM_DEFAULT;
  const systemDefault = defaultName ? `the system default, ${defaultName}` : "the system default";

  async function choose(id: string) {
    const microphone =
      id === SYSTEM_DEFAULT ? null : (connected.find((m) => m.id === id) ?? missing ?? null);
    setSaveError(null);
    try {
      await invoke("set_microphone", { microphone });
      setMicrophones((m) => m && { ...m, chosen: microphone });
    } catch (e) {
      setSaveError(`Couldn't save your choice of microphone. Details: ${String(e)}`);
    }
  }

  return (
    <div className="microphone-choice">
      <div className="microphone-row">
        <label htmlFor="microphone">Microphone</label>
        <select
          id="microphone"
          value={value}
          onChange={(e) => void choose(e.target.value)}
          disabled={disabled}
        >
          <option value={SYSTEM_DEFAULT}>
            {defaultName ? `System default (${defaultName})` : "System default"}
          </option>
          {connected.map((m) => (
            <option key={m.id} value={m.id}>
              {m.name}
            </option>
          ))}
          {missing && <option value={missing.id}>{missing.name} (not connected)</option>}
        </select>
      </div>
      {missing && (
        <Banner variant="warning" role="status" style={{ marginBottom: 0 }}>
          {missing.name} isn't connected. Folio will record with {systemDefault}. Plug it in to use
          it again; Folio keeps your choice.
        </Banner>
      )}
      {saveError && (
        <Banner variant="warning" role="alert" style={{ marginBottom: 0 }}>
          {saveError}
        </Banner>
      )}
      <p className="microphone-hint">
        Folio remembers your choice. Recording from the {isWindows() ? "tray" : "menu bar"} or with
        the shortcut uses it too. If it's unplugged while you record, Folio carries on with the
        system default.
      </p>
    </div>
  );
}
