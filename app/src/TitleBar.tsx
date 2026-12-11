import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

/** Folio draws its own title bar on Windows only (tauri.windows.conf.json
 *  turns the native one off); macOS keeps the system title bar. */
export function isWindows(): boolean {
  return navigator.userAgent.includes("Windows");
}

// Windows' own caption glyphs, from Segoe Fluent Icons (Windows 11) or
// Segoe MDL2 Assets (Windows 10).
const GLYPH = {
  minimise: "\uE921",
  maximise: "\uE922",
  restore: "\uE923",
  close: "\uE8BB",
};

/**
 * The top strip of the main column on Windows: a drag region (double-click
 * maximises) with the Minimise, Maximise and Close buttons. Close goes through
 * `close()`, which still raises CloseRequested, so a recording in progress is
 * finished before the window goes.
 */
export default function TitleBar() {
  const windows = isWindows();
  const [maximised, setMaximised] = useState(false);

  useEffect(() => {
    if (!windows) return;
    const win = getCurrentWindow();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const sync = () =>
      win
        .isMaximized()
        .then((value) => {
          if (!disposed) setMaximised(value);
        })
        .catch(() => {});
    void sync();
    // Maximising, restoring and Win+arrow snaps all arrive as resizes.
    win
      .onResized(() => void sync())
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [windows]);

  if (!windows) return null;

  const maximiseLabel = maximised ? "Restore down" : "Maximise";
  return (
    <div className="title-bar" data-tauri-drag-region="deep">
      <button
        type="button"
        className="caption-button"
        aria-label="Minimise"
        title="Minimise"
        onClick={() => void getCurrentWindow().minimize()}
      >
        <span aria-hidden="true">{GLYPH.minimise}</span>
      </button>
      <button
        type="button"
        className="caption-button"
        aria-label={maximiseLabel}
        title={maximiseLabel}
        onClick={() => void getCurrentWindow().toggleMaximize()}
      >
        <span aria-hidden="true">{maximised ? GLYPH.restore : GLYPH.maximise}</span>
      </button>
      <button
        type="button"
        className="caption-button close"
        aria-label="Close"
        title="Close"
        onClick={() => void getCurrentWindow().close()}
      >
        <span aria-hidden="true">{GLYPH.close}</span>
      </button>
    </div>
  );
}
