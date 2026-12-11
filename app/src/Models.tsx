import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { Button, Chip } from "./ui";
import { ThisComputer } from "./Device";
import type { DeviceProfile } from "./Device";

// Pack trust is decided in Rust (`modelpack` crate: ed25519 + sha256 +
// engine-version gate, fail-closed). This view only lists the verdicts; a
// rejected pack is shown with its reason and never installed.

/** Mirrors the Rust `PackStatus` (serde) returned by the backend commands. */
export type PackStatus = {
  dir: string;
  id: string;
  version: string;
  engine: string;
  task: string;
  attribution: string;
  verified: boolean;
  reason: string | null;
};

/** Mirrors the Rust `PackZip`: a model pack's .zip found in Downloads. */
export type PackZip = {
  name: string;
  path: string;
  size: number;
  modifiedMs: number;
  id: string;
  task: string;
  installed: boolean;
};

/** Mirrors the Rust `ImportProgress`, sent as `pack-import-progress`. */
type ImportProgress = {
  phase: "unpacking" | "checking" | "finishing";
  fraction: number;
};

type Card = "speech" | "speakers";

/** An import started from one of the cards, and how it ended. */
type Job = {
  card: Card;
  file: string;
  fromDownloads: boolean;
  progress: ImportProgress;
  outcome?: { kind: "added"; pack: PackStatus } | { kind: "refused"; reason: string };
};

const SPEECH_PACK = "asr-parakeet-tdt-0.6b-v2.zip";
const SPEAKER_PACK = "diarization-pyannote-campplus.zip";
const PICKER = { filters: [{ name: "Folio model pack", extensions: ["zip"] }] };

const PHASES: Record<ImportProgress["phase"], string> = {
  unpacking: "Unpacking…",
  checking: "Checking it’s the genuine Folio model…",
  finishing: "Finishing…",
};

const SPEECH_MODEL_NAMES: Record<string, string> = {
  parakeet: "Parakeet, English",
  "small.en": "Whisper small, English",
  "medium.en": "Whisper medium, English",
};

export function selectAsrModel(packs: PackStatus[]): string | null {
  const ids = packs
    .filter((pack) => pack.verified && pack.task === "asr")
    .map((pack) => pack.id.toLocaleLowerCase());
  if (ids.some((id) => id.includes("parakeet"))) return "parakeet";
  if (ids.some((id) => id.includes("small"))) return "small.en";
  if (ids.some((id) => id.includes("medium"))) return "medium.en";
  return null;
}

function speechModelName(packs: PackStatus[]): string | null {
  const model = selectAsrModel(packs);
  return model ? (SPEECH_MODEL_NAMES[model] ?? model) : null;
}

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/** "455 MB", with a non-breaking space so the unit never wraps alone. */
function sizeText(bytes: number): string {
  const mb = bytes / 1024 / 1024;
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)}\u00a0GB`;
  if (mb >= 1) return `${Math.round(mb)}\u00a0MB`;
  return `${Math.max(1, Math.round(bytes / 1024))}\u00a0KB`;
}

/** "today at 11:30", "yesterday at 09:05" or "on 3 December". */
function downloadedWhen(ms: number, now = new Date()): string {
  const at = new Date(ms);
  const time = at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(now) - day(at)) / 86_400_000);
  if (days === 0) return `today at ${time}`;
  if (days === 1) return `yesterday at ${time}`;
  const year = at.getFullYear() === now.getFullYear() ? undefined : "numeric";
  return `on ${at.toLocaleDateString(undefined, { day: "numeric", month: "long", year })}`;
}

function ZipIcon() {
  return (
    <svg width="36" height="36" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.5">
      <path d="M6 2.75h8.5L19 7.25V20a1.25 1.25 0 0 1-1.25 1.25H6A1.25 1.25 0 0 1 4.75 20V4A1.25 1.25 0 0 1 6 2.75z" />
      <path d="M10 3v2h2v2h-2v2h2v2h-2" />
    </svg>
  );
}

function AddedIcon() {
  return (
    <svg width="28" height="28" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="12" cy="12" r="11" fill="currentColor" />
      <path d="M7 12.5l3.2 3.2L17 9" fill="none" stroke="#fff" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** The bar and phase of an import that is running. */
function Progress({ job }: { job: Job }) {
  const percent = Math.round(Math.min(1, Math.max(0, job.progress.fraction)) * 100);
  return (
    <div className="model-progress-block">
      <div className="model-card-title">Adding {job.file}</div>
      <div
        className="model-progress"
        role="progressbar"
        aria-label={`Adding ${job.file}`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
      >
        <div style={{ width: `${percent}%` }} />
      </div>
      <div className="model-card-sub" role="status">
        {PHASES[job.progress.phase]}
      </div>
    </div>
  );
}

/** Where the zip can go now its pack is installed. */
function deleteNote(job: Job): string {
  return job.fromDownloads
    ? `You can delete ${job.file} from Downloads now.`
    : `You can delete ${job.file} now: Folio has its own copy.`;
}

/** Why the last import didn't add anything. */
function Refused({ job }: { job: Job }) {
  if (job.outcome?.kind !== "refused") return null;
  return (
    <div className="model-card-refused" role="alert">
      <strong>Folio couldn’t add {job.file}</strong>
      <span>{job.outcome.reason}</span>
    </div>
  );
}

export default function Models({
  onPacksChanged,
  device,
  onRecord,
}: {
  onPacksChanged?: (packs: PackStatus[]) => void;
  /** This computer's tier; null while the check is still running. */
  device?: DeviceProfile | null;
  /** Go to Record, once the speech model is added. */
  onRecord?: () => void;
}) {
  const [packs, setPacks] = useState<PackStatus[]>([]);
  // The pack zips in Downloads; null until the first look answers.
  const [zips, setZips] = useState<PackZip[] | null>(null);
  const [job, setJob] = useState<Job | null>(null);
  const [listError, setListError] = useState("");

  async function refresh() {
    try {
      const nextPacks = await invoke<PackStatus[]>("list_model_packs");
      setPacks(nextPacks);
      setListError("");
      onPacksChanged?.(nextPacks);
    } catch (e) {
      setListError(`error listing packs: ${String(e)}`);
    }
  }

  async function lookInDownloads() {
    try {
      setZips((await invoke<PackZip[]>("find_pack_zips")) ?? []);
    } catch {
      setZips([]); // Looking is a convenience; the picker still works.
    }
  }

  useEffect(() => {
    void refresh();
    void lookInDownloads();
  }, []);

  const busy = job !== null && !job.outcome;

  async function addPack(card: Card, path: string) {
    const fromDownloads = zips?.some((zip) => zip.path === path) ?? false;
    setJob({ card, file: fileName(path), fromDownloads, progress: { phase: "unpacking", fraction: 0 } });
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<ImportProgress>("pack-import-progress", (event) =>
        setJob((current) => (current && !current.outcome ? { ...current, progress: event.payload } : current)),
      );
    } catch {
      // Progress is a nicety: the import goes ahead without it.
    }
    try {
      const pack = await invoke<PackStatus>("import_model_pack", { srcDir: path });
      const outcome: Job["outcome"] = pack.verified
        ? { kind: "added", pack }
        : { kind: "refused", reason: `It isn’t a genuine Folio model pack: ${pack.reason ?? "verification failed"}.` };
      setJob((current) => current && { ...current, outcome });
      await Promise.all([refresh(), lookInDownloads()]);
    } catch (e) {
      setJob((current) => current && { ...current, outcome: { kind: "refused", reason: String(e) } });
    } finally {
      unlisten?.();
    }
  }

  async function chooseFile(card: Card) {
    const picked = await open(PICKER);
    if (typeof picked !== "string") return;
    await addPack(card, picked);
  }

  const speechZip = zips?.find((zip) => zip.task === "asr" && !zip.installed);
  const speakerZip = zips?.find((zip) => zip.task === "diarization" && !zip.installed);
  const speechModel = speechModelName(packs);
  const speakersInstalled = packs.some((p) => p.verified && p.task === "diarization");
  const speechJob = job?.card === "speech" ? job : null;
  const speakerJob = job?.card === "speakers" ? job : null;

  function speechBody() {
    if (speechJob && !speechJob.outcome) return <Progress job={speechJob} />;
    if (speechJob?.outcome?.kind === "added") {
      const pack = speechJob.outcome.pack;
      const name = speechModelName([pack]) ?? (pack.id || pack.dir);
      return (
        <>
          <div className="model-added">
            <AddedIcon />
            <div>
              <div className="model-added-title">
                {pack.task === "diarization" ? "Speaker labels added" : "Speech model added"}
              </div>
              <div className="model-card-text">
                {name}. Folio checked its signature, so it’s the genuine model. {deleteNote(speechJob)}
              </div>
            </div>
          </div>
          {onRecord && pack.task === "asr" && (
            <div>
              <Button variant="primary" onClick={onRecord}>
                Make a test recording
              </Button>
            </div>
          )}
        </>
      );
    }
    if (zips === null) return null;
    const refused = speechJob && <Refused job={speechJob} />;
    if (speechZip) {
      return (
        <>
          {refused}
          <div className="model-found">
            <ZipIcon />
            <div>
              <div className="model-card-title">Found in your Downloads: {speechZip.name}</div>
              <div className="model-card-sub">
                {sizeText(speechZip.size)}
                {speechZip.modifiedMs > 0 && `, downloaded ${downloadedWhen(speechZip.modifiedMs)}`}. Folio
                checks it’s genuine before using it.
              </div>
            </div>
          </div>
          <div className="model-card-actions">
            <Button variant="primary" disabled={busy} onClick={() => void addPack("speech", speechZip.path)}>
              Add speech model
            </Button>
            <Button disabled={busy} onClick={() => void chooseFile("speech")}>
              Choose a different file…
            </Button>
          </div>
        </>
      );
    }
    if (speechModel) {
      return (
        <>
          {refused}
          <div className="model-added">
            <AddedIcon />
            <div>
              <div className="model-card-title">{speechModel}</div>
              <div className="model-card-text">Folio checked its signature, so it’s the genuine model.</div>
            </div>
          </div>
          <div className="model-card-actions">
            <Button disabled={busy} onClick={() => void chooseFile("speech")}>
              Choose a different file…
            </Button>
          </div>
        </>
      );
    }
    return (
      <>
        {refused}
        <p className="model-card-text">
          Folio needs its speech model before it can transcribe. Download <b>{SPEECH_PACK}</b> from the
          Folio release page on GitHub (github.com/KindTechUK/folio/releases). There’s no need to unzip
          it: Folio looks for it in Downloads.
        </p>
        <div className="model-card-actions">
          <Button variant="primary" disabled={busy} onClick={() => void lookInDownloads()}>
            Look in Downloads again
          </Button>
          <Button disabled={busy} onClick={() => void chooseFile("speech")}>
            Choose the file…
          </Button>
        </div>
      </>
    );
  }

  function speakerSummary() {
    if (speakerJob?.outcome?.kind === "added") {
      return `Shows who said what. Folio checked its signature, so it’s the genuine model. ${deleteNote(speakerJob)}`;
    }
    if (speakersInstalled) return "Shows who said what. Added: Folio checked its signature, so it’s the genuine model.";
    if (speakerZip) {
      return `Shows who said what. Found in your Downloads: ${speakerZip.name} · ${sizeText(speakerZip.size)}.`;
    }
    return `Shows who said what. Download ${SPEAKER_PACK} from the same page and add it the same way.`;
  }

  function speakerAction() {
    if (speakerJob && !speakerJob.outcome) return null;
    if (speakerJob?.outcome?.kind === "added" || speakersInstalled) {
      return <Chip tone="privacy">✓ Added</Chip>;
    }
    if (speakerZip) {
      return (
        <Button disabled={busy} onClick={() => void addPack("speakers", speakerZip.path)}>
          Add speaker labels
        </Button>
      );
    }
    return (
      <Button disabled={busy} onClick={() => void chooseFile("speakers")}>
        Add speaker labels…
      </Button>
    );
  }

  return (
    <section>
      <section className="model-card" aria-labelledby="speech-model-title">
        <h2 id="speech-model-title">Speech model</h2>
        {speechBody()}
      </section>

      <section className="model-card" aria-labelledby="speaker-labels-title">
        <div className="model-card-row">
          <div className="model-card-grow">
            <h2 id="speaker-labels-title" className="model-card-optional">
              Speaker labels <span>(optional)</span>
            </h2>
            <div className="model-card-sub">{speakerSummary()}</div>
          </div>
          {speakerAction()}
        </div>
        {speakerJob && !speakerJob.outcome && <Progress job={speakerJob} />}
        {speakerJob && <Refused job={speakerJob} />}
      </section>

      {device && <ThisComputer device={device} />}

      {listError && (
        <p role="status" style={{ color: "var(--slate-600)" }}>
          {listError}
        </p>
      )}

      {packs.length === 0 ? (
        <p style={{ color: "var(--slate-500)" }}>
          No model packs installed. Import a signed pack to add a model — unsigned or
          tampered packs are refused.
        </p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>Status</th>
              <th>Model</th>
              <th>Engine / task</th>
              <th>Attribution</th>
            </tr>
          </thead>
          <tbody>
            {packs.map((p) => (
              <tr key={p.dir}>
                <td style={{ whiteSpace: "nowrap" }}>
                  {p.verified ? (
                    <Chip tone="privacy">✓ verified</Chip>
                  ) : (
                    <Chip tone="danger">✗ rejected</Chip>
                  )}
                </td>
                <td>
                  {p.id || p.dir}
                  {p.version && <span style={{ color: "var(--slate-400)" }}> v{p.version}</span>}
                  {!p.verified && p.reason && (
                    <div style={{ color: "var(--danger)", fontSize: "var(--text-xs)" }}>
                      {p.reason}
                    </div>
                  )}
                </td>
                <td>
                  {p.engine || "—"}
                  {p.task && ` / ${p.task}`}
                </td>
                <td>{p.attribution || "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
