/**
 * Where a chat's open question is, for the parts of the pane that are not the transcript. One per
 * pane: the question registers here, and the composer reads it to hold the answers above its field,
 * to change its placeholder and to send typed words as the answer.
 */

/** A question that can be answered now. */
export interface OpenAsk {
  key: string;
  title: string;
  /** The answers as buttons. Empty when the question is drawn with its own controls. */
  options: string[];
  /** The agent waits for it inside its turn. */
  waiting: boolean;
  choose(label: string): void;
  skip?(): void;
}

export interface AskHost {
  /** Registers an open question and returns the way to take it back. */
  open(ask: OpenAsk): () => void;
  /** Where its answers are. Decided once, when it opens, so nothing jumps. */
  place(key: string): 'composer' | 'transcript';
  /** The question the composer takes part in: one that waits, or the one whose answers it holds. */
  current(): OpenAsk | undefined;
  subscribe(listener: () => void): () => void;
}

/**
 * `composerIsFree` says whether the composer can hold the answers: it is on screen and empty. It is
 * asked once for each question, after the commit that showed it.
 */
export function createAskHost(composerIsFree: () => boolean): AskHost {
  const asks = new Map<symbol, OpenAsk>();
  const places = new Map<string, 'composer' | 'transcript'>();
  const listeners = new Set<() => void>();
  let current: OpenAsk | undefined;

  const settle = () => {
    const open = [...asks.values()].reverse();
    const undecided = open.filter(({ key, options }) => options.length && !places.has(key));
    for (const { key } of undecided) {
      // Two questions at once cannot share one row: a button there must have one meaning.
      const alone = open.filter(({ options }) => options.length).length === 1;
      places.set(key, alone && composerIsFree() ? 'composer' : 'transcript');
    }
    const next =
      open.find(({ waiting }) => waiting) ?? open.find(({ key }) => places.get(key) === 'composer');
    if (next === current && !undecided.length) return;
    current = next;
    for (const listener of [...listeners]) listener();
  };

  let due = false;
  // After the whole commit, so two questions that open together see each other.
  const schedule = () => {
    if (due) return;
    due = true;
    queueMicrotask(() => {
      due = false;
      settle();
    });
  };

  return {
    open(ask) {
      const id = Symbol(ask.key);
      asks.set(id, ask);
      schedule();
      return () => {
        if (asks.delete(id)) schedule();
      };
    },
    place: (key) => places.get(key) ?? 'transcript',
    current: () => current,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
