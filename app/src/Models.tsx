import { useEffect, useState, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { Button, Chip } from "./ui";
import { ThisComputer } from "./Device";
import DeletingRecordings from "./DeletingRecordings";
import RecordFromAnywhere from "./RecordFromAnywhere";
import { basename } from "./session";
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
  /** Verified, and the same model as one Folio came with (full installer). */
  included?: boolean;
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
  progress: ImportProgress;
  outcome?: { kind: "added"; pack: PackStatus } | { kind: "refused"; reason: string };
};

const SPEECH_PACK = "asr-parakeet-tdt-0.6b-v2.zip";
const SPEAKER_PACK = "diarization-pyannote-campplus.zip";
const PICKER = { filters: [{ name: "Folio model pack", extensions: ["zip"] }] };
const GENUINE = "Folio checked its signature, so it’s the genuine model.";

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

/** The import under way, or the one that just ended. It lives outside the view:
 *  someone can go to another page while a pack is added and come back to its
 *  bar, rather than to a picker that would start a second import. */
let currentJob: Job | null = null;
const jobListeners = new Set<() => void>();

function updateJob(next: (job: Job | null) => Job | null) {
  currentJob = next(currentJob);
  jobListeners.forEach((listener) => listener());
}

function subscribeToJob(listener: () => void) {
  jobListeners.add(listener);
  return () => void jobListeners.delete(listener);
}

/** The open view's `refresh`, so an import that outlives the view that started
 *  it updates the one showing. */
let refreshOpenView: (() => Promise<void>) | null = null;

/** The card for a pack's task: what someone chose it from doesn't matter. */
function cardFor(pack: PackStatus): Card {
  return pack.task === "diarization" ? "speakers" : "speech";
}

/** The speech models Folio can use, best first: the part of a pack's id that
 *  names it, and the model to ask the engine for. */
const ASR_MODELS = [
  { idPart: "parakeet", model: "parakeet" },
  { idPart: "small", model: "small.en" },
  { idPart: "medium", model: "medium.en" },
];

/** The verified speech pack Folio uses, and its model. */
function speechPack(packs: PackStatus[]): { pack: PackStatus; model: string } | undefined {
  const asr = packs.filter((pack) => pack.verified && pack.task === "asr");
  for (const { idPart, model } of ASR_MODELS) {
    const pack = asr.find((p) => p.id.toLocaleLowerCase().includes(idPart));
    if (pack) return { pack, model };
  }
  return undefined;
}

export function selectAsrModel(packs: PackStatus[]): string | null {
  return speechPack(packs)?.model ?? null;
}

function speechModelName(packs: PackStatus[]): string | null {
  const model = selectAsrModel(packs);
  return model ? (SPEECH_MODEL_NAMES[model] ?? model) : null;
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
  return `You can delete ${job.file} now: Folio has its own copy.`;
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
  openSessionId = null,
  onRecordingsDeleted = () => {},
}: {
  onPacksChanged?: (packs: PackStatus[]) => void;
  /** This computer's tier; null while the check is still running. */
  device?: DeviceProfile | null;
  /** Go to Record, once the speech model is added. */
  onRecord?: () => void;
  /** The transcript open in the editor, whose recording is never deleted. */
  openSessionId?: string | null;
  /** Old recordings were deleted. */
  onRecordingsDeleted?: () => void;
}) {
  const [packs, setPacks] = useState<PackStatus[]>([]);
  // Whether the first look at the installed packs has answered.
  const [listed, setListed] = useState(false);
  const job = useSyncExternalStore(subscribeToJob, () => currentJob);
  const [listError, setListError] = useState("");

  async function refresh() {
    try {
      const nextPacks = await invoke<PackStatus[]>("list_model_packs");
      setPacks(nextPacks);
      setListError("");
      onPacksChanged?.(nextPacks);
    } catch (e) {
      setListError(
        `Couldn't list the model packs. Open Models & settings again to retry. Details: ${String(e)}`,
      );
    } finally {
      setListed(true);
    }
  }

  useEffect(() => {
    void refresh();
    // An import that ended is told once, in the view open when it ended (or
    // the next one); one still running stays for the next view.
    return () => updateJob((current) => (current?.outcome ? null : current));
  }, []);

  useEffect(() => {
    refreshOpenView = refresh;
    return () => {
      if (refreshOpenView === refresh) refreshOpenView = null;
    };
  });

  const busy = job !== null && !job.outcome;

  async function addPack(card: Card, path: string) {
    updateJob(() => ({ card, file: basename(path), progress: { phase: "unpacking", fraction: 0 } }));
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<ImportProgress>("pack-import-progress", (event) =>
        updateJob((current) => (current && !current.outcome ? { ...current, progress: event.payload } : current)),
      );
    } catch {
      // Progress is a nicety: the import goes ahead without it.
    }
    try {
      const pack = await invoke<PackStatus>("import_model_pack", { srcDir: path });
      const outcome: Job["outcome"] = pack.verified
        ? { kind: "added", pack }
        : { kind: "refused", reason: `It isn’t a genuine Folio model pack: ${pack.reason ?? "verification failed"}.` };
      // An added pack shows on the card for its task, whichever card it was chosen from.
      updateJob((current) => current && { ...current, card: pack.verified ? cardFor(pack) : current.card, outcome });
      // With no view open, this closed one's refresh still tells App about the pack.
      await (refreshOpenView ?? refresh)();
    } catch (e) {
      updateJob((current) => current && { ...current, outcome: { kind: "refused", reason: String(e) } });
    } finally {
      unlisten?.();
    }
  }

  async function chooseFile(card: Card) {
    const picked = await open(PICKER);
    if (typeof picked !== "string") return;
    await addPack(card, picked);
  }

  const speechModel = speechModelName(packs);
  const speechIncluded = speechPack(packs)?.pack.included === true;
  const speakersInstalled = packs.some((p) => p.verified && p.task === "diarization");
  const speakersIncluded = packs.some((p) => p.verified && p.task === "diarization" && p.included);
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
              <div className="model-added-title">Speech model added</div>
              <div className="model-card-text">
                {name}. {GENUINE} {deleteNote(speechJob)}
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
    if (!listed) return null;
    const refused = speechJob && <Refused job={speechJob} />;
    if (speechModel) {
      return (
        <>
          {refused}
          <div className="model-added">
            <AddedIcon />
            <div>
              <div className="model-card-title">{speechModel}</div>
              <div className="model-card-text">
                {speechIncluded && "Came with Folio. "}
                {GENUINE}
              </div>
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
          Folio needs its speech model before it can transcribe. The full Folio installer includes
          it. If you installed the app-only version, download <b>{SPEECH_PACK}</b> from the Folio
          release page on GitHub (github.com/KindTechUK/folio/releases), then choose it here. There’s
          no need to unzip it.
        </p>
        <div className="model-card-actions">
          <Button variant="primary" disabled={busy} onClick={() => void chooseFile("speech")}>
            Choose the file…
          </Button>
        </div>
      </>
    );
  }

  function speakerSummary() {
    if (speakerJob?.outcome?.kind === "added") return `Shows who said what. ${GENUINE} ${deleteNote(speakerJob)}`;
    if (speakersIncluded) return `Shows who said what. Came with Folio: ${GENUINE}`;
    if (speakersInstalled) return `Shows who said what. Added: ${GENUINE}`;
    return `Shows who said what. Download ${SPEAKER_PACK} from the same page and add it the same way.`;
  }

  function speakerAction() {
    if (speakerJob && !speakerJob.outcome) return null;
    if (speakerJob?.outcome?.kind === "added" || speakersInstalled) {
      return <Chip tone="privacy">✓ Added</Chip>;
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

      <DeletingRecordings keep={openSessionId} onDeleted={onRecordingsDeleted} />

      <RecordFromAnywhere />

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
                  {p.version && <span style={{ color: "var(--slate-500)" }}> v{p.version}</span>}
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
