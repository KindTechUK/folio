import { useRef } from "react";
import type { CSSProperties, KeyboardEvent } from "react";

/** The transcript and its notes, side by side while recording and when reviewing. */
export const VIEW_TABS = [
  { key: "transcript", label: "Transcript" },
  { key: "notes", label: "Your notes" },
] as const;

/**
 * A row of tabs that is one Tab stop: the arrow keys, Home and End move along
 * it, and each tab is shown as the focus reaches it. Tab `key`'s ids are
 * `${idPrefix}tab-${key}`, and its panel's `${idPrefix}panel-${key}`.
 */
export default function Tabs<K extends string>({
  label,
  idPrefix = "",
  tabs,
  selected,
  onSelect,
  style,
}: {
  label: string;
  idPrefix?: string;
  tabs: readonly { key: K; label: string }[];
  selected: K;
  onSelect: (key: K) => void;
  style?: CSSProperties;
}) {
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);

  function move(event: KeyboardEvent<HTMLButtonElement>, from: number) {
    const last = tabs.length - 1;
    const to = {
      ArrowRight: from === last ? 0 : from + 1,
      ArrowLeft: from === 0 ? last : from - 1,
      Home: 0,
      End: last,
    }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    onSelect(tabs[to]!.key);
    buttons.current[to]?.focus();
  }

  return (
    <div className="recording-tabs" role="tablist" aria-label={label} style={style}>
      {tabs.map((tab, i) => (
        <button
          key={tab.key}
          ref={(el) => {
            buttons.current[i] = el;
          }}
          type="button"
          role="tab"
          id={`${idPrefix}tab-${tab.key}`}
          aria-selected={tab.key === selected}
          aria-controls={`${idPrefix}panel-${tab.key}`}
          tabIndex={tab.key === selected ? 0 : -1}
          onClick={() => onSelect(tab.key)}
          onKeyDown={(event) => move(event, i)}
        >
          {tab.label}
        </button>
      ))}
    </div>
  );
}
