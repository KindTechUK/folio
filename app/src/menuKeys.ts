import type { KeyboardEvent } from "react";

/** A menu's items, in order. */
export function menuItems(menu: HTMLElement | null): HTMLElement[] {
  return Array.from(menu?.querySelectorAll<HTMLElement>('[role^="menuitem"]') ?? []);
}

/**
 * The keys of an open menu, as WAI-ARIA's menu pattern has them: ↑ and ↓ go
 * round its items, Home and End to the first and last, and Esc or Tab close
 * it. `close` puts the focus back on the button that opened it, so the focus
 * never goes with the menu. Put this on the element with role="menu".
 */
export function menuKeyDown(e: KeyboardEvent<HTMLElement>, close: () => void): void {
  const all = menuItems(e.currentTarget);
  const at = all.indexOf(document.activeElement as HTMLElement);
  let next: number;
  if (e.key === "ArrowDown") next = (at + 1) % all.length;
  else if (e.key === "ArrowUp") next = (at - 1 + all.length) % all.length;
  else if (e.key === "Home") next = 0;
  else if (e.key === "End") next = all.length - 1;
  else if (e.key === "Escape" || e.key === "Tab") {
    e.preventDefault();
    close();
    return;
  } else return;
  e.preventDefault();
  all[next]?.focus();
}
