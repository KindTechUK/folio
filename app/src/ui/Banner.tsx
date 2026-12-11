import type { ReactNode } from "react";

// One banner component for every in-app notice. `privacy` is the calm trust
// signal, `warning` is reserved for genuine warnings (e.g. unencrypted volume),
// `info` is for quiet advisories (e.g. the machine-draft disclaimer). Looks live
// in theme.css (`.banner`, `.banner--<variant>`).

type Variant = "privacy" | "warning" | "info";

export interface BannerProps {
  variant?: Variant;
  children: ReactNode;
  onDismiss?: () => void;
  /** Forwarded to the root element (e.g. for data-testid / role). */
  role?: string;
  "data-testid"?: string;
  "aria-label"?: string;
  dismissLabel?: string;
  dismissTestid?: string;
  style?: React.CSSProperties;
}

export default function Banner({
  variant = "info",
  children,
  onDismiss,
  role,
  "data-testid": testId,
  "aria-label": ariaLabel,
  dismissLabel = "Dismiss",
  dismissTestid,
  style,
}: BannerProps) {
  return (
    <div
      role={role}
      data-testid={testId}
      aria-label={ariaLabel}
      className={`banner banner--${variant}`}
      style={style}
    >
      <span className="banner-body">{children}</span>
      {onDismiss && (
        <button
          type="button"
          className="banner-dismiss"
          aria-label={dismissLabel}
          data-testid={dismissTestid}
          onClick={onDismiss}
        >
          ×
        </button>
      )}
    </div>
  );
}
