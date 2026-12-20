/** Speaker labelling for a recording or an import: a switch, a count, and a plain summary of what will happen. */

const MAX_SPEAKERS = 20;

/** When speakers are labelled: at Stop while recording, or as an import is transcribed. */
type When = "stop" | "transcribe";

const LABELLED: Record<When, string> = {
  stop: "Speakers will be labelled when you stop",
  transcribe: "Speakers will be labelled in the transcript",
};

/** The number of speakers in `speakerCount`, or 0 for automatic. */
function countOf(speakerCount: string): number {
  const n = parseInt(speakerCount, 10);
  return Number.isFinite(n) && n > 0 ? n : 0;
}

/** What will be done about speakers, in words. */
function speakerSummary(labelSpeakers: boolean, speakerCount: string, when: When): string {
  if (!labelSpeakers) return "Speakers won't be labelled.";
  const n = countOf(speakerCount);
  if (n === 0) return `${LABELLED[when]}. Folio will work out how many.`;
  return `${LABELLED[when]}, assuming ${n} ${n === 1 ? "person" : "people"}.`;
}

/** The speaker count to ask for, or undefined for automatic or no labelling. */
export function requestedSpeakers(labelSpeakers: boolean, speakerCount: string): number | undefined {
  const n = countOf(speakerCount);
  return labelSpeakers && n > 0 ? n : undefined;
}

export default function SpeakerBar({
  when = "stop",
  labelSpeakers,
  onLabelSpeakers,
  speakerCount,
  onSpeakerCount,
  disabled = false,
}: {
  when?: When;
  labelSpeakers: boolean;
  onLabelSpeakers: (on: boolean) => void;
  /** "" means work it out automatically. */
  speakerCount: string;
  onSpeakerCount: (count: string) => void;
  disabled?: boolean;
}) {
  const count = countOf(speakerCount);
  // Below 1 the count goes back to automatic; up from automatic starts at 2.
  const fewer = () => onSpeakerCount(count <= 1 ? "" : String(count - 1));
  const more = () => onSpeakerCount(String(count === 0 ? 2 : Math.min(count + 1, MAX_SPEAKERS)));

  return (
    <div className={labelSpeakers ? "speaker-bar on" : "speaker-bar"} role="group" aria-label="Speaker labels">
      <p className="speaker-summary" data-testid="speaker-summary" aria-live="polite">
        {speakerSummary(labelSpeakers, speakerCount, when)}
      </p>
      <div className="speaker-controls">
        {labelSpeakers && (
          <div className="speaker-stepper">
            <span id="speaker-count-label">Speakers</span>
            <button
              type="button"
              onClick={fewer}
              disabled={disabled || count === 0}
              aria-label="Fewer speakers"
            >
              −
            </button>
            <output
              className="tabular"
              aria-labelledby="speaker-count-label"
              data-testid="speaker-count-value"
            >
              {count === 0 ? "Auto" : count}
            </output>
            <button
              type="button"
              onClick={more}
              disabled={disabled || count >= MAX_SPEAKERS}
              aria-label="More speakers"
            >
              +
            </button>
          </div>
        )}
        <label className="speaker-switch">
          <span>Label speakers</span>
          <input
            type="checkbox"
            role="switch"
            data-testid="label-speakers"
            checked={labelSpeakers}
            disabled={disabled}
            onChange={(e) => onLabelSpeakers(e.target.checked)}
          />
        </label>
      </div>
    </div>
  );
}
