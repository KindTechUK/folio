import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { mmss } from "./format";
import { useInlineConfirm } from "./inlineConfirm";
import type { FoundIn, SearchHit, SessionMeta } from "./session";
import { Button, Chip } from "./ui";

// Saved-transcript list from Rust `list_sessions` (newest first), with per-row Open/Remove.

/** How long typing pauses before the transcripts are searched. */
const SEARCH_DELAY_MS = 150;

/** What a search found, by transcript, and the query it was for. */
const NOTHING_FOUND = { query: "", hits: new Map<string, SearchHit>() };

interface LibraryProps {
  /** Open a transcript; `found` when a search found words in it. */
  onOpen: (id: string, found?: FoundIn) => void;
  onImport: () => void;
  /** Remove a saved transcript, not its recording. Rejects with why it couldn't. */
  onRemove: (id: string) => Promise<void>;
  /** Changes when a transcript is saved elsewhere, to list it. */
  changes?: number;
}

export default function Library({ onOpen, onImport, onRemove, changes }: LibraryProps) {
  const [sessions, setSessions] = useState<SessionMeta[]>([]);
  // What happened last: a failure, or a transcript removed.
  const [status, setStatus] = useState<{ text: string; failed: boolean } | null>(null);
  const [query, setQuery] = useState("");
  // What the last search found, and for which query: a slower, older search
  // never replaces a newer one's results.
  const [found, setFound] = useState(NOTHING_FOUND);
  const removeConfirm = useInlineConfirm();
  // Each row's Open, where the focus goes when the row before it is removed.
  const openButtons = useRef(new Map<string, HTMLButtonElement>());
  const importRef = useRef<HTMLButtonElement>(null);

  /** Whether the list loaded: when it didn't, the status says so. */
  async function refresh(): Promise<boolean> {
    try {
      setSessions(await invoke<SessionMeta[]>("list_sessions"));
      setStatus(null);
      return true;
    } catch (e) {
      setStatus({
        text: `Couldn't load your transcripts. Select Refresh list to try again. Details: ${String(e)}`,
        failed: true,
      });
      return false;
    }
  }

  useEffect(() => {
    void refresh();
  }, [changes]);

  const searched = query.trim();
  // Search the words said and the notes once typing pauses, and again when a
  // transcript is saved, so the results stay current.
  useEffect(() => {
    if (searched === "") {
      setFound(NOTHING_FOUND);
      return;
    }
    let current = true;
    const timer = window.setTimeout(() => {
      invoke<SearchHit[]>("search_sessions", { query: searched })
        .then((hits) => {
          if (current) setFound({ query: searched, hits: new Map(hits.map((hit) => [hit.id, hit])) });
        })
        .catch((e) => {
          if (!current) return;
          setFound({ ...NOTHING_FOUND, query: searched });
          setStatus({
            text: `Couldn't search inside your transcripts. Details: ${String(e)}`,
            failed: true,
          });
        });
    }, SEARCH_DELAY_MS);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [searched, changes]);

  const normalizedQuery = searched.toLocaleLowerCase();
  // Until this search answers, the last one's results stay, so the list
  // doesn't empty and fill again at every letter.
  const hits = searched === "" ? NOTHING_FOUND.hits : found.hits;
  const searching = found.query !== searched;
  const visibleSessions = normalizedQuery
    ? sessions.filter(
        (session) =>
          session.audioFilename.toLocaleLowerCase().includes(normalizedQuery) ||
          hits.has(session.id),
      )
    : sessions;

  async function remove(session: SessionMeta) {
    const row = visibleSessions.findIndex((s) => s.id === session.id);
    const next = visibleSessions[row + 1] ?? visibleSessions[row - 1];
    try {
      await onRemove(session.id);
    } catch (e) {
      removeConfirm.keep();
      setStatus({
        text: `Couldn't remove this transcript. Try again. Details: ${String(e)}`,
        failed: true,
      });
      return;
    }
    removeConfirm.close();
    // A list that couldn't be loaded says so, in place of this.
    if (await refresh()) {
      setStatus({
        text: session.audioExists
          ? `Removed ${session.audioFilename}. Its recording is still on this computer.`
          : `Removed ${session.audioFilename}.`,
        failed: false,
      });
    }
    // Its row has gone: on to the next one, the one before, or Import when none are left.
    (next ? openButtons.current.get(next.id) : importRef.current)?.focus();
  }

  return (
    <section className="transcript-library">
      <div className="library-toolbar">
        <div className="library-search-label">
          <label>
            <span className="sr-only">Search transcripts</span>
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search transcripts"
              aria-describedby="library-search-hint"
              style={{ width: "100%", padding: "8px 10px" }}
            />
          </label>
          <span id="library-search-hint" className="library-search-hint">
            Searches the names, the words said, and your notes.
          </span>
        </div>
        <Button variant="ghost" onClick={() => void refresh()}>
          Refresh list
        </Button>
        <Button ref={importRef} variant="primary" onClick={onImport} style={{ marginLeft: "auto" }}>
          Import recording
        </Button>
        {/* Kept in place, and in the accessibility tree while empty, so what
            it says is read out as it changes. */}
        <span
          role="status"
          className={status ? undefined : "sr-only"}
          style={{
            color: status?.failed ? "var(--danger)" : "var(--privacy)",
            flexBasis: "100%",
            fontSize: "var(--text-sm)",
          }}
        >
          {status?.text}
        </span>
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
          {searching
            ? "Searching…"
            : `No transcripts match “${searched}”. Folio searches what was said, so try a word someone used.`}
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
              {visibleSessions.map((s) => {
                const hit = hits.get(s.id);
                return (
                <tr key={s.id}>
                  <td style={{ color: "var(--ink)", fontWeight: 600 }}>
                    {s.audioFilename}
                    {hit && <FoundWords hit={hit} />}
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
                    {s.audioDeleted ? (
                      <Chip tone="neutral">Deleted</Chip>
                    ) : (
                      <Chip tone={s.audioAvailable ? "privacy" : "danger"}>
                        {s.audioAvailable ? "Available" : s.audioExists ? "Can’t play" : "Missing"}
                      </Chip>
                    )}
                  </td>
                  <td>
                    {removeConfirm.confirming === s.id ? (
                      <span key="confirm" className="library-confirm" role="group" aria-label="Confirm remove">
                        <span>
                          {s.audioExists
                            ? "Remove this transcript? The recording stays on this computer."
                            : `Remove this transcript? Its recording ${s.audioDeleted ? "was deleted" : "is missing"}, so this is the only copy of what was said.`}
                        </span>
                        <Button size="sm" ref={removeConfirm.keepRef} onClick={removeConfirm.keep}>
                          Keep
                        </Button>
                        <Button size="sm" variant="danger" onClick={() => void remove(s)}>
                          Remove
                        </Button>
                      </span>
                    ) : (
                      <span key="actions" className="library-actions">
                        <Button
                          size="sm"
                          data-testid={`open-${s.id}`}
                          ref={(el) => {
                            if (el) openButtons.current.set(s.id, el);
                            else openButtons.current.delete(s.id);
                          }}
                          onClick={() =>
                            onOpen(
                              s.id,
                              hit && { text: found.query, notesOnly: hit.notesCount === hit.count },
                            )
                          }
                        >
                          Open
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          data-testid={`delete-${s.id}`}
                          ref={removeConfirm.triggerRef(s.id)}
                          onClick={() => {
                            setStatus(null);
                            removeConfirm.ask(s.id);
                          }}
                        >
                          Remove transcript
                        </Button>
                      </span>
                    )}
                  </td>
                </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

/** Where a search found its words in a transcript, and how often. */
function FoundWords({ hit }: { hit: SearchHit }) {
  const { at, before, hit: words, after } = hit.first;
  // Only worth saying when the matches are split between the words and the notes.
  const inNotes =
    hit.notesCount > 0 && hit.count > hit.notesCount ? `, ${hit.notesCount} in your notes` : "";
  return (
    <span className="found-words">
      <span className="found-snippet">
        <strong>{at === null ? "In your notes" : `At ${mmss(at)}`}</strong> “{before}
        <mark>{words}</mark>
        {after}”
      </span>
      <span className="found-count">
        {hit.count === 1 ? "1 match" : `${hit.count} matches`}
        {inNotes}
      </span>
    </span>
  );
}
