import { useEffect, useRef, useState } from "react";

/**
 * A question asked in place of the button that asked it ("Delete this
 * recording permanently? Keep / Delete permanently"). The safe choice takes
 * the focus when it opens, and Keep gives the focus back to the button that
 * asked. After the other choice, focus goes wherever its caller sends it: the
 * button that asked has usually gone with what it deleted.
 *
 * In a list, `ask(key)` names the item asking; put `triggerRef(key)` on each
 * item's button and `keepRef` on the one Keep shown.
 */
export function useInlineConfirm() {
  const [confirming, setConfirming] = useState<string | null>(null);
  const asked = useRef<string | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const keepRef = useRef<HTMLButtonElement | null>(null);
  const kept = useRef(false);

  useEffect(() => {
    if (confirming !== null) {
      keepRef.current?.focus();
    } else if (kept.current) {
      kept.current = false;
      trigger.current?.focus();
    }
  }, [confirming]);

  return {
    /** The key of the item asking, or null when nothing is. */
    confirming,
    ask(key = "") {
      asked.current = key;
      setConfirming(key);
    },
    keep() {
      kept.current = true;
      setConfirming(null);
    },
    /** Closes the question without moving the focus: after the other choice. */
    close() {
      setConfirming(null);
    },
    /** The ref for the button that asks, in the item named `key`. */
    triggerRef(key = "") {
      return (el: HTMLButtonElement | null) => {
        if (key === asked.current) trigger.current = el;
      };
    },
    keepRef,
  };
}
