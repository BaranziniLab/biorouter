import { useCallback, useEffect, useLayoutEffect, useRef, useSyncExternalStore } from 'react';
import { getSession, setFigureLook } from '../api';
import { QUICK_LOOKS, type QuickLook } from '../components/artifacts/quickLooks';
import { userActionHeaders } from '../utils/userAction';

/**
 * The quick looks a person picks under a figure: Larger text, Fewer labels, Other colors.
 *
 * A figure with an id keeps them with its chat, through
 * `POST /sessions/{session_id}/figures/{figure_id}/look`, and they are read from the chat's
 * `extension_data` when it is opened. They belong to the version on screen: when the model draws
 * the figure again the daemon puts them into the figure's own look and takes them off the chat, so
 * a new version starts as it was made and what the chat keeps is read again. A chart the app draws
 * has no id, and its looks last as long as it is on screen.
 */
export interface KeptFigure {
  chat: string;
  figure: string;
  /** The call that made the version on screen. */
  version: string;
}

const KEPT_AS = 'figure_looks.v1';
/** A slow daemon holds a figure back no longer than this. */
const WAIT_MS = 600;
export const NO_LOOKS: readonly QuickLook[] = [];
/** The line beside a figure whose look the chat did not take. The look stays on screen. */
export const LOOK_NOT_SAVED = 'This look was not saved with the chat.';

interface Entry {
  version: string;
  quick: readonly QuickLook[];
  /** When it last changed, against when a read was asked for: an older read says nothing of it. */
  at: number;
  /** The chat did not take it: it stays on the page only, and the figure says so beside itself. */
  unsaved?: boolean;
}

/** By chat and figure. */
const entries = new Map<string, Entry>();
/** By block, for a chart without an id. */
const loose = new Map<string, readonly QuickLook[]>();
/** The figure each block on screen draws. */
const blocks = new Map<string, KeptFigure>();
/** The blocks on screen, by chat. */
const open = new Map<string, number>();
/** What each chat kept when it was last read. */
const stored = new Map<string, Record<string, unknown>>();
/** Chats read at least once, or waited for long enough. */
const settled = new Set<string>();
const asking = new Set<string>();
/** Figures being saved, and whether they changed since. */
const saving = new Map<string, boolean>();
const listeners = new Set<() => void>();
let clock = 0;

const tell = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
const keyOf = ({ chat, figure }: KeptFigure) => JSON.stringify([chat, figure]);

/** Where a page's looks are kept. Undefined for a page without an id and for a chat shared as a file. */
export function keptFigure(
  chat: string | undefined,
  page: { id?: string; callId?: string } | undefined
): KeptFigure | undefined {
  if (!chat || chat.startsWith('shared:') || !page?.id || !page.callId) return undefined;
  return { chat, figure: page.id, version: page.callId };
}

const looksIn = (kept: unknown) =>
  Array.isArray(kept) ? QUICK_LOOKS.filter((look) => kept.includes(look)) : NO_LOOKS;
const same = (a: readonly QuickLook[], b: readonly QuickLook[]) =>
  a.length === b.length && a.every((look) => b.includes(look));

/** Reads what a chat keeps, once for everything that asks in the same moment. */
async function read(chat: string) {
  if (asking.has(chat)) return;
  asking.add(chat);
  await Promise.resolve();
  asking.delete(chat);
  const at = ++clock;
  const settle = () => {
    if (settled.has(chat)) return;
    settled.add(chat);
    tell();
  };
  const late = window.setTimeout(settle, WAIT_MS);
  try {
    const { data } = await getSession({
      path: { session_id: chat },
      query: { metadata_only: true },
      headers: await userActionHeaders(),
      throwOnError: true,
    });
    const kept = data.extension_data?.[KEPT_AS];
    const looks = kept && typeof kept === 'object' ? (kept as Record<string, unknown>) : {};
    stored.set(chat, looks);
    for (const [key, entry] of entries) {
      const [of, figure] = JSON.parse(key) as [string, string];
      if (of !== chat || entry.at > at || entry.unsaved || saving.has(key)) continue;
      const quick = looksIn(looks[figure]);
      if (!same(quick, entry.quick)) entries.set(key, { ...entry, quick, at });
    }
  } catch {
    // The figures stay as they are drawn.
  } finally {
    window.clearTimeout(late);
    settled.add(chat);
    tell();
  }
}

let channel: BroadcastChannel | undefined;
/** Other windows that show the chat read it again. Only the chat's id is said. */
function windows() {
  if (channel || typeof BroadcastChannel === 'undefined') return channel;
  channel = new BroadcastChannel('biorouter:figure-looks');
  channel.onmessage = ({ data }: MessageEvent) => {
    if (typeof data === 'string' && open.has(data)) void read(data);
  };
  return channel;
}

function show(figure: KeptFigure) {
  const { chat, version } = figure;
  windows();
  const count = open.get(chat) ?? 0;
  open.set(chat, count + 1);
  const key = keyOf(figure);
  const known = entries.get(key);
  if (!count)
    // The chat is opened again: it shows what it kept.
    for (const [other, entry] of entries)
      if (entry.unsaved && (JSON.parse(other) as string[])[0] === chat)
        entries.set(other, { ...entry, unsaved: false });
  if (known?.version !== version)
    entries.set(key, {
      version,
      quick: known ? NO_LOOKS : looksIn(stored.get(chat)?.[figure.figure]),
      at: ++clock,
    });
  if (!count || (known && known.version !== version)) void read(chat);
  tell();
  return () => {
    const left = (open.get(chat) ?? 1) - 1;
    if (left > 0) open.set(chat, left);
    else open.delete(chat);
  };
}

/** Sends the whole list, one request at a time, so a quick second press is never overtaken. */
async function save(figure: KeptFigure) {
  const key = keyOf(figure);
  if (saving.has(key)) {
    saving.set(key, true);
    return;
  }
  let sent: Entry | undefined;
  let failed = false;
  do {
    saving.set(key, false);
    sent = entries.get(key);
    failed = false;
    try {
      await setFigureLook({
        path: { session_id: figure.chat, figure_id: figure.figure },
        body: { quick: [...(sent?.quick ?? NO_LOOKS)] },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
    } catch {
      failed = true;
    }
  } while (saving.get(key));
  saving.delete(key);
  if (!failed) windows()?.postMessage(figure.chat);
  const now = entries.get(key);
  if (now && now.version === sent?.version) {
    entries.set(key, { ...now, at: ++clock, unsaved: failed });
    // The figure says beside itself whether the chat kept what it shows.
    if (failed !== (now.unsaved === true)) tell();
  } else {
    // The figure was drawn again meanwhile. The chat knows what it kept.
    void read(figure.chat);
  }
}

const toggled = (quick: readonly QuickLook[], look: QuickLook) =>
  quick.includes(look) ? quick.filter((each) => each !== look) : [...quick, look];

/** Puts a look on the figure a block draws, or takes it off, and keeps it with the chat. */
export function toggleQuickLook(block: string, look: QuickLook) {
  const figure = blocks.get(block);
  const key = figure && keyOf(figure);
  const entry = key ? entries.get(key) : undefined;
  if (!figure || !key || !entry) {
    loose.set(block, toggled(loose.get(block) ?? NO_LOOKS, look));
    tell();
    return;
  }
  entries.set(key, { ...entry, quick: toggled(entry.quick, look), at: ++clock });
  tell();
  void save(figure);
}

const looksOf = (block: string) => {
  const figure = blocks.get(block);
  return (figure ? entries.get(keyOf(figure))?.quick : loose.get(block)) ?? NO_LOOKS;
};

/** The looks of the figure a block draws, for the choices that stand elsewhere. */
export function useQuickLooks(block: string): readonly QuickLook[] {
  return useSyncExternalStore(
    subscribe,
    useCallback(() => looksOf(block), [block])
  );
}

/**
 * The looks a block draws its figure with, whether what the chat keeps is still being read, and
 * whether the chat refused the looks on screen. An earlier version keeps the looks it was last read
 * with, and takes none of the newer one's.
 */
export function useFigureLooks(
  block: string,
  kept?: KeptFigure,
  earlier = false
): { quick: readonly QuickLook[]; waiting: boolean; unsaved: boolean } {
  const { chat, figure, version } = kept ?? {};
  useLayoutEffect(() => {
    if (!chat || !figure || !version) return;
    const drawn = { chat, figure, version };
    blocks.set(block, drawn);
    const hide = earlier ? undefined : show(drawn);
    return () => {
      hide?.();
      blocks.delete(block);
    };
  }, [block, chat, figure, version, earlier]);
  useEffect(() => () => void loose.delete(block), [block]);

  const quick = useSyncExternalStore(
    subscribe,
    useCallback(() => {
      if (!chat || !figure || !version) return loose.get(block) ?? NO_LOOKS;
      const entry = entries.get(keyOf({ chat, figure, version }));
      return entry?.version === version ? entry.quick : NO_LOOKS;
    }, [block, chat, figure, version])
  );
  const waiting = useSyncExternalStore(
    subscribe,
    useCallback(() => !!chat && !settled.has(chat), [chat])
  );
  const unsaved = useSyncExternalStore(
    subscribe,
    useCallback(() => {
      if (!chat || !figure || !version) return false;
      const entry = entries.get(keyOf({ chat, figure, version }));
      return entry?.version === version && entry.unsaved === true;
    }, [chat, figure, version])
  );
  const last = useRef(NO_LOOKS);
  if (!earlier) last.current = quick;
  return {
    quick: earlier ? last.current : quick,
    waiting: waiting && !earlier,
    unsaved: unsaved && !earlier,
  };
}

export function resetFigureLooksForTests() {
  for (const all of [entries, loose, blocks, open, stored, settled, asking, saving]) all.clear();
  clock = 0;
}
