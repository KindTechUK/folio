import type { ReactNode } from "react";

// Small pill/badge; `tone` selects the colour pairing (theme.css `.chip--<tone>`).

type Tone = "privacy" | "neutral" | "accent" | "warning" | "danger";

export interface ChipProps {
  tone?: Tone;
  children: ReactNode;
  style?: React.CSSProperties;
}

export default function Chip({ tone = "neutral", children, style }: ChipProps) {
  return (
    <span className={`chip chip--${tone}`} style={style}>
      {children}
    </span>
  );
}
