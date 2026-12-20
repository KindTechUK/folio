import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "./ui";
import { dayMonth } from "./format";

// The words Folio fixes in every new transcript (Rust `vocab.rs`): the
// person's own fixes, which they add and remove here, and their
// organisation's `vocabulary.txt`, shown read-only.

/** Mirrors the Rust `Fix`. */
export type Fix = { heard: string; written: string; source: string; addedAt: string };

/** Mirrors the Rust `VocabularyView`. */
type Lists = {
  mine: Fix[];
  organisation: { heard: string; written: string }[];
  organisationTerms: number;
};

/** Mirrors the Rust `Imported`. */
type Imported = { added: number; duplicates: number; terms: number; unusable: number };

type Note = { text: string; bad: boolean };

function plural(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** What an import did, in one or two sentences. */
export function importedNote(r: Imported): string {
  const added = r.added === 0 ? "No fixes added." : `Added ${plural(r.added, "fix", "fixes")}.`;
  const left = [
    r.duplicates > 0 && `${plural(r.duplicates, "fix", "fixes")} you already have`,
    r.terms > 0 &&
      `${plural(r.terms, "line that names", "lines that name")} a word without saying how to write it`,
    r.unusable > 0 && `${plural(r.unusable, "line", "lines")} Folio couldn’t read`,
  ].filter((part): part is string => Boolean(part));
  if (left.length === 0) return added;
  const list =
    left.length === 1 ? left[0] : `${left.slice(0, -1).join(", ")} and ${left[left.length - 1]}`;
  return `${added} Left out ${list}.`;
}

export default function Vocabulary() {
  const [lists, setLists] = useState<Lists | null>(null);
  const [readError, setReadError] = useState<string | null>(null);
  const [heard, setHeard] = useState("");
  const [written, setWritten] = useState("");
  const [note, setNote] = useState<Note | null>(null);
  const [fileNote, setFileNote] = useState<Note | null>(null);
  const [busy, setBusy] = useState(false);
  const mineHeading = useRef<HTMLHeadingElement>(null);
  const mineTable = useRef<HTMLTableSectionElement>(null);
  // After a Remove, focus goes to the row that took its place.
  const [focusRow, setFocusRow] = useState<number | null>(null);

  async function load() {
    try {
      setLists(await invoke<Lists>("get_vocabulary"));
      setReadError(null);
    } catch (e) {
      setReadError(`Folio couldn’t read your vocabulary: ${String(e)}`);
    }
  }

  useEffect(() => {
    void load();
  }, []);

  useEffect(() => {
    if (focusRow === null) return;
    const buttons = mineTable.current?.querySelectorAll<HTMLButtonElement>("button") ?? [];
    const next = buttons[Math.min(focusRow, buttons.length - 1)];
    (next ?? mineHeading.current)?.focus();
    setFocusRow(null);
  }, [focusRow, lists]);

  // Newest first; the file keeps them in the order they apply.
  const mine = [...(lists?.mine ?? [])].reverse();
  const organisation = lists?.organisation ?? [];
  const terms = lists?.organisationTerms ?? 0;

  async function add(e: FormEvent) {
    e.preventDefault();
    if (heard.trim() === "" || written.trim() === "") {
      setNote({ text: "Fill in both: how Folio hears it, and how to write it.", bad: true });
      return;
    }
    try {
      const fix = await invoke<Fix>("add_vocabulary_fix", {
        heard,
        written,
        source: "Added here",
      });
      setLists((l) => l && { ...l, mine: [...l.mine, fix] });
      setHeard("");
      setWritten("");
      setNote({
        text: `Added. New transcripts will write “${fix.written}” when Folio hears “${fix.heard}”.`,
        bad: false,
      });
    } catch (err) {
      setNote({ text: String(err), bad: true });
    }
  }

  async function remove(fix: Fix, row: number) {
    try {
      await invoke("remove_vocabulary_fix", { heard: fix.heard });
      setLists((l) => l && { ...l, mine: l.mine.filter((m) => m.heard !== fix.heard) });
      setFocusRow(row);
      setNote({
        text: `Removed “${fix.heard} → ${fix.written}”. Transcripts already made keep it.`,
        bad: false,
      });
    } catch (err) {
      setNote({ text: `Couldn’t remove “${fix.heard} → ${fix.written}”: ${String(err)}`, bad: true });
    }
  }

  async function importFile() {
    setBusy(true);
    try {
      const report = await invoke<Imported | null>("import_vocabulary");
      if (report) {
        setFileNote({ text: importedNote(report), bad: false });
        await load();
      }
    } catch (err) {
      setFileNote({ text: String(err), bad: true });
    } finally {
      setBusy(false);
    }
  }

  async function exportFile() {
    setBusy(true);
    try {
      const saved = await invoke<number | null>("export_vocabulary");
      if (saved !== null) {
        setFileNote({
          text: `Saved ${plural(saved, "fix", "fixes")}. Your IT team can install the file as vocabulary.txt.`,
          bad: false,
        });
      }
    } catch (err) {
      setFileNote({ text: String(err), bad: true });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="vocab-page">
      <div className="vocab-files">
        <p
          role="status"
          className={fileNote?.bad ? "vocab-note vocab-note--bad" : "vocab-note"}
        >
          {fileNote?.text}
        </p>
        <Button disabled={busy} onClick={() => void importFile()}>
          Import…
        </Button>
        <Button disabled={busy || mine.length === 0} onClick={() => void exportFile()}>
          Export…
        </Button>
      </div>

      {readError && <p className="vocab-note vocab-note--bad">{readError}</p>}

      <section className="vocab-card vocab-add" aria-labelledby="vocab-add-h">
        <h2 id="vocab-add-h">Add a fix</h2>
        <form className="vocab-add-row" onSubmit={(e) => void add(e)}>
          <label className="vocab-field">
            Folio hears
            <input
              value={heard}
              onChange={(e) => setHeard(e.target.value)}
              placeholder="e.g. ocafor"
              autoComplete="off"
              spellCheck={false}
            />
          </label>
          <label className="vocab-field">
            Write it as
            <input
              value={written}
              onChange={(e) => setWritten(e.target.value)}
              placeholder="e.g. Okafor"
              autoComplete="off"
              spellCheck={false}
            />
          </label>
          <Button type="submit" variant="primary">
            Add
          </Button>
        </form>
        <p role="status" className={note?.bad ? "vocab-note vocab-note--bad" : "vocab-note"}>
          {note?.text}
        </p>
      </section>

      <section className="vocab-card" aria-labelledby="vocab-mine-h">
        <h2 id="vocab-mine-h" ref={mineHeading} tabIndex={-1}>
          Your fixes <span className="vocab-count">· {mine.length}</span>
        </h2>
        {lists && mine.length === 0 ? (
          <p className="vocab-empty">
            None yet. Add one above, or tick “Also fix in future transcripts” in a transcript’s
            Find & replace.
          </p>
        ) : (
          <div className="vocab-scroll">
            <table className="vocab-table">
              <thead>
                <tr>
                  <th scope="col" style={{ width: "24%" }}>
                    Folio hears
                  </th>
                  <th scope="col" style={{ width: "22%" }}>
                    Written as
                  </th>
                  <th scope="col" style={{ width: "40%" }}>
                    Added
                  </th>
                  <th scope="col" style={{ width: "14%" }}>
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody ref={mineTable}>
                {mine.map((fix, row) => (
                  <tr key={fix.heard}>
                    <td className="vocab-heard">{fix.heard}</td>
                    <th scope="row">{fix.written}</th>
                    <td className="vocab-source">
                      {fix.source}, {dayMonth(fix.addedAt)}
                    </td>
                    <td>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="vocab-remove"
                        aria-label={`Remove ${fix.heard} → ${fix.written}`}
                        onClick={() => void remove(fix, row)}
                      >
                        Remove
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {(organisation.length > 0 || terms > 0) && (
        <section className="vocab-card" aria-labelledby="vocab-org-h">
          <h2 id="vocab-org-h">
            From your organisation <span className="vocab-count">· {organisation.length}</span>
          </h2>
          <p className="vocab-card-text">
            Your IT team manages these. To change one, ask them. A fix of your own for the same
            words wins.
            {terms > 0 &&
              ` Its file also has ${plural(terms, "line that names", "lines that name")} a word without saying how to write it, which Folio can’t use.`}
          </p>
          {organisation.length > 0 && (
            <div className="vocab-scroll">
              <table className="vocab-table">
                <thead>
                  <tr>
                    <th scope="col" style={{ width: "24%" }}>
                      Folio hears
                    </th>
                    <th scope="col" style={{ width: "22%" }}>
                      Written as
                    </th>
                    <th scope="col" style={{ width: "54%" }}>
                      Added
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {organisation.map((fix, i) => (
                    <tr key={i}>
                      <td className="vocab-heard">{fix.heard}</td>
                      <th scope="row">{fix.written}</th>
                      <td className="vocab-source">vocabulary.txt, installed by IT</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      )}
    </div>
  );
}
