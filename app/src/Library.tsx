import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { SessionMeta } from "./session";
import { Button, Chip } from "./ui";

// Saved-transcript list from Rust `list_sessions` (newest first), with per-row Open/Remove.

interface LibraryProps {
  onOpen: (id: string) => void;
  onImport: () => void;
  /** Remove a saved transcript, not its recording. Rejects with why it couldn't. */
  onRemove: (id: string) => Promise<void>;
  /** Changes when a transcript is saved elsewhere, to list it. */
  changes?: number;
}

export default function Library({ onOpen, onImport, onRemove, changes }: LibraryProps) {
  const [sessions, setSessions] = useState<SessionMeta[]>([]);
  const [status, setStatus] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  async function refresh() {
    try {
      setSessions(await invoke<SessionMeta[]>("list_sessions"));
      setStatus(null);
    } catch (e) {
      setStatus(`Couldn't load your transcripts. Select Refresh list to try again. Details: ${String(e)}`);
    }
  }

  useEffect(() => {
    void refresh();
  }, [changes]);

  const normalizedQuery = query.trim().toLocaleLowerCase();
  const visibleSessions = normalizedQuery
    ? sessions.filter((session) =>
        session.audioFilename.toLocaleLowerCase().includes(normalizedQuery),
      )
    : sessions;

  async function remove(id: string) {
    if (
      !window.confirm(
        "Remove this saved transcript? The source recording will not be deleted.",
      )
    ) {
      return;
    }
    try {
      await onRemove(id);
      await refresh();
    } catch (e) {
      setStatus(`Couldn't remove this transcript. Try again. Details: ${String(e)}`);
    }
  }

  return (
    <section className="transcript-library">
      <div className="library-toolbar">
        <label className="library-search-label">
          <span className="sr-only">Search transcripts</span>
          <input
            type="search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search transcripts"
            style={{ width: "100%", padding: "8px 10px" }}
          />
        </label>
        <Button variant="ghost" onClick={() => void refresh()}>
          Refresh list
        </Button>
        <Button variant="primary" onClick={onImport} style={{ marginLeft: "auto" }}>
          Import recording
        </Button>
        {status && (
          <span
            role="status"
            style={{ color: "var(--danger)", flexBasis: "100%", fontSize: "var(--text-sm)" }}
          >
            {status}
          </span>
        )}
      </div>

      {sessions.length === 0 ? (
        <div
          style={{
            padding: "var(--space-7) var(--space-5)",
            textAlign: "center",
            background: "var(--surface)",
            border: "1px dashed var(--slate-300)",
            borderRadius: "var(--radius-lg)",
          }}
        >
          <h2 style={{ margin: 0, fontSize: "var(--text-lg)" }}>Import your first recording</h2>
          <p
            style={{
              margin: "var(--space-2) auto var(--space-4)",
              color: "var(--slate-500)",
              maxWidth: 480,
            }}
          >
            Folio transcribes audio and video entirely on this computer.
            The recording is never uploaded.
          </p>
          <Button variant="primary" onClick={onImport}>
            Choose a recording
          </Button>
        </div>
      ) : visibleSessions.length === 0 ? (
        <div
          style={{
            padding: "var(--space-6)",
            textAlign: "center",
            color: "var(--slate-500)",
            background: "var(--surface)",
            border: "1px solid var(--slate-200)",
            borderRadius: "var(--radius)",
          }}
        >
          No transcripts match “{query.trim()}”.
        </div>
      ) : (
        <div className="transcript-list">
          <table>
            <thead>
              <tr>
                <th scope="col">Transcript</th>
                <th scope="col">Modified</th>
                <th scope="col">Mode</th>
                <th scope="col">Audio</th>
                <th scope="col" aria-label="Actions" />
              </tr>
            </thead>
            <tbody>
              {visibleSessions.map((s) => (
                <tr key={s.id}>
                  <td style={{ color: "var(--ink)", fontWeight: 600 }}>
                    {s.audioFilename}
                  </td>
                  <td className="tabular" style={{ whiteSpace: "nowrap" }}>
                    {new Date(s.updatedAt).toLocaleString()}
                  </td>
                  <td>
                    <Chip tone={s.diarized ? "accent" : "neutral"}>
                      {s.diarized ? "Speakers" : "Standard"}
                    </Chip>
                  </td>
                  <td>
                    <Chip tone={s.audioAvailable ? "privacy" : "danger"}>
                      {s.audioAvailable ? "Available" : s.audioExists ? "Can’t play" : "Missing"}
                    </Chip>
                  </td>
                  <td style={{ whiteSpace: "nowrap" }}>
                    <Button
                      size="sm"
                      data-testid={`open-${s.id}`}
                      onClick={() => onOpen(s.id)}
                      style={{ marginRight: 8 }}
                    >
                      Open
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      data-testid={`delete-${s.id}`}
                      onClick={() => void remove(s.id)}
                    >
                      Remove transcript
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
