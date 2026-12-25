import { useCallback, useState } from 'react';

/** What {@link useCameByItself} compares from one render to the next. */
export interface CrewStanding {
  connectionId: string;
  /** A workspace view, live or being verified again, is on screen. */
  view: boolean;
  /** How the daemon says the connection stands, as one word to compare. Empty: not known yet. */
  stands: string;
  /** Something the person did is under way: a connect, a sign-in, a Disconnect, a save, a dialog. */
  acting: boolean;
}

function cameByItself(before: CrewStanding & { byItself: boolean }, now: CrewStanding): boolean {
  if (before.connectionId !== now.connectionId) return false;
  // What the person's act left behind is theirs too, so the render it ended in counts.
  if (before.acting || now.acting) return false;
  if (before.view && !now.view) return true;
  if (before.stands && now.stands && before.stands !== now.stands) return true;
  return before.byItself;
}

/**
 * Whether what is on screen came about by itself since the person last did something here: the
 * workspace dropped, or the daemon moved it on. A screen that replaces the composer then leaves
 * the keyboard alone, or the next Enter of someone typing would press its button.
 */
export function useCameByItself({ connectionId, view, stands, acting }: CrewStanding): {
  byItself: boolean;
  /** The person starts something now. An act that is over before the next render counts as well. */
  noteAct(): void;
} {
  const now = { connectionId, view, stands, acting };
  const [seen, setSeen] = useState({ ...now, byItself: false });
  const noteAct = useCallback(
    () => setSeen((current) => ({ ...current, acting: true, byItself: false })),
    []
  );
  if (
    seen.connectionId === connectionId &&
    seen.view === view &&
    seen.stands === stands &&
    seen.acting === acting
  )
    return { byItself: seen.byItself, noteAct };
  // Set while rendering, not in an effect: a screen that mounts in this commit reads it in its own
  // mount effect, which runs before any effect here.
  const byItself = cameByItself(seen, now);
  setSeen({ ...now, byItself });
  return { byItself, noteAct };
}
