import type { ReactNode } from "react";
import { isWindows } from "./TitleBar";

export type View = "library" | "record" | "transcribe" | "models" | "vocabulary";

interface NavItem {
  id: View;
  label: string;
  hint: string;
  icon: ReactNode;
}

// 24-unit line icons, drawn with currentColor. They show only when the
// sidebar is a rail (theme.css), where they stand in for the labels.
const PRIMARY_NAV: NavItem[] = [
  {
    id: "library",
    label: "Transcripts",
    hint: "Saved drafts",
    icon: (
      <>
        <path d="M7 3h7l5 5v13H7z" />
        <path d="M14 3v5h5M10 12h6M10 16h6" />
      </>
    ),
  },
  {
    id: "record",
    label: "Record",
    hint: "Capture a conversation",
    icon: (
      <>
        <rect x="9" y="3" width="6" height="11" rx="3" />
        <path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21" />
      </>
    ),
  },
  {
    id: "transcribe",
    label: "Import recording",
    hint: "Start a local transcript",
    icon: (
      <>
        <path d="M12 3v12M7.5 10.5L12 15l4.5-4.5" />
        <path d="M4 16v4h16v-4" />
      </>
    ),
  },
];

const SETTINGS_NAV: NavItem[] = [
  {
    id: "models",
    label: "Models & settings",
    hint: "Verified model packs",
    icon: (
      <>
        <path d="M4 7h9M17 7h3M4 17h3M11 17h9" />
        <circle cx="15" cy="7" r="2" />
        <circle cx="9" cy="17" r="2" />
      </>
    ),
  },
  {
    id: "vocabulary",
    label: "Vocabulary",
    hint: "Names and terms",
    icon: (
      <>
        <path d="M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3z" />
        <path d="M5 17a3 3 0 0 1 3-3h11M9 8h6" />
      </>
    ),
  },
];

function LineIcon({ children }: { children: ReactNode }) {
  return (
    <svg
      className="nav-icon"
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

/** The app icon (icons/source.svg): a page whose first line is a sound wave. */
function FolioMark() {
  return (
    <svg className="sidebar-mark" viewBox="0 0 64 64" aria-hidden="true">
      <rect x="2" y="2" width="60" height="60" rx="14" fill="#2f4868" />
      <path
        d="M20 12h17l11 11v27a3 3 0 0 1-3 3H20a3 3 0 0 1-3-3V15a3 3 0 0 1 3-3z"
        fill="#ffffff"
      />
      <path d="M37 12v8a3 3 0 0 0 3 3h8z" fill="#c3cad8" />
      <path
        d="M23 31v2M27 27v10M31 24v16M35 28v8M39 30v4M43 31v2"
        stroke="#2f6b4f"
        strokeWidth="3"
        strokeLinecap="round"
        fill="none"
      />
      <path d="M23 46h16" stroke="#97a0b5" strokeWidth="3" strokeLinecap="round" />
    </svg>
  );
}

function NavigationItem({
  item,
  active,
  onNavigate,
}: {
  item: NavItem;
  active: boolean;
  onNavigate: (view: View) => void;
}) {
  return (
    <button
      type="button"
      className="nav-item"
      onClick={() => onNavigate(item.id)}
      aria-current={active ? "page" : undefined}
    >
      <LineIcon>{item.icon}</LineIcon>
      {/* On the rail this becomes the hover/focus tooltip; it stays in the
          accessibility tree either way, so the button keeps its name. */}
      <span className="nav-text">
        <span className="nav-label">{item.label}</span>
        <span className="nav-hint">{item.hint}</span>
      </span>
    </button>
  );
}

export default function Sidebar({
  view,
  onNavigate,
}: {
  view: View;
  onNavigate: (v: View) => void;
}) {
  const item = (nav: NavItem) => (
    <NavigationItem
      key={nav.id}
      item={nav}
      active={view === nav.id}
      onNavigate={onNavigate}
    />
  );

  return (
    <aside className="sidebar">
      {/* On Windows Folio draws its own title bar, and this row is part of
          it: drag it to move the window, double-click it to maximise. */}
      <div
        className="sidebar-brand"
        data-tauri-drag-region={isWindows() ? "deep" : undefined}
      >
        <FolioMark />
        <span className="sidebar-name">Folio</span>
      </div>

      <nav aria-label="Main navigation" className="sidebar-nav">
        {PRIMARY_NAV.map(item)}
        <hr className="sidebar-divider" />
        {SETTINGS_NAV.map(item)}
      </nav>

      <div className="sidebar-footer">
        <div className="sidebar-privacy">
          <LineIcon>
            <path d="M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z" />
            <path d="M9 12l2 2 4-4" />
          </LineIcon>
          <span className="sidebar-privacy-label">Local only · no network</span>
        </div>
        <p className="sidebar-note">
          No network access. Audio and transcripts never leave this device.
        </p>
        <p className="sidebar-note">© 2026 KindTech</p>
      </div>
    </aside>
  );
}
