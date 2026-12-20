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
 *
 * Give the question's container and the buttons' container different `key`s
 * (key="confirm", key="actions"). Otherwise React reuses the button that asked
 * as Keep, the focus doesn't move, and a screen reader hears nothing new.
 */
export function useInlineConfirm() {
  const [confirming, setConfirming] = useState<string | null>(null);
  // The item whose Keep was just chosen, until its button has the focus back.
  const kept = useRef<string | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const keepRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (confirming !== null) {
      keepRef.current?.focus();
    } else if (kept.current !== null) {
      kept.current = null;
      trigger.current?.focus();
    }
  }, [confirming]);

  return {
    /** The key of the item asking, or null when nothing is. */
    confirming,
    ask(key = "") {
      setConfirming(key);
    },
    keep() {
      kept.current = confirming;
      setConfirming(null);
    },
    /** Closes the question without moving the focus: after the other choice. */
    close() {
      setConfirming(null);
    },
    /** The ref for the button that asks, in the item named `key`. */
    triggerRef(key = "") {
      return (el: HTMLButtonElement | null) => {
        if (key === kept.current) trigger.current = el;
      };
    },
    keepRef,
  };
}
