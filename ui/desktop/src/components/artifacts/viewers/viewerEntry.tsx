import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { panelStore } from '../panel/panelStore';
import type { EntryView, PanelEntry } from '../panel/panelTypes';
import { useEntryView } from '../panel/usePanel';

/**
 * Which entry of which tab a viewer draws (panel.md 14.4). A viewer reads how the entry was last
 * looked at when it mounts, says when that changes, and moves when someone else changes it
 * (`panelStore.goTo`: the agent went to page 4, a link named a line). Without a provider (a viewer
 * drawn outside a tab) the same hooks keep the choice in the viewer alone.
 */
interface ViewerEntry {
  id: string;
  /** Raised by each opening and each `goTo`. */
  openedAt: number;
  /** This opening has not been shown before. */
  fresh: boolean;
  /** And it names a spot: a line, or a page or sheet that is not the one already shown. */
  moved: boolean;
}

const ViewerEntryContext = createContext<ViewerEntry | null>(null);

/** The last opening of each entry that was drawn, and the page and sheet its viewer noted. */
const shown = new Map<string, { openedAt: number; page?: number; sheet?: string }>();
/** Entries remembered: far more than a window's tabs hold. */
const MAX_SHOWN = 1000;

function remember(id: string, patch: Partial<{ openedAt: number; page: number; sheet: string }>) {
  const record = { openedAt: 0, ...shown.get(id), ...patch };
  shown.delete(id);
  shown.set(id, record);
  if (shown.size > MAX_SHOWN) {
    const oldest = shown.keys().next().value;
    if (oldest !== undefined) shown.delete(oldest);
  }
}

/** An opening from before this page loaded came back with the reload: its kept scroll stands. */
function isFresh(entry: PanelEntry): boolean {
  const last = shown.get(entry.id)?.openedAt;
  return last === undefined ? entry.openedAt >= performance.timeOrigin : entry.openedAt > last;
}

/** Whether this opening names a spot of its own: a line, or a page or sheet nobody here noted. */
function namesASpot(entry: PanelEntry): boolean {
  if (entry.place.kind === 'file' && entry.place.line !== undefined) return true;
  const last = shown.get(entry.id);
  const view = panelStore.view(entry.id);
  return (
    (view.page !== undefined && view.page !== last?.page) ||
    (view.sheet !== undefined && view.sheet !== last?.sheet)
  );
}

/** Wrap an entry's content, keyed by the entry, before the content has loaded. */
export function ViewerEntryProvider({
  entry,
  children,
}: {
  entry: PanelEntry;
  children: ReactNode;
}) {
  const decided = useRef<{ openedAt: number; fresh: boolean; moved: boolean } | null>(null);
  if (decided.current?.openedAt !== entry.openedAt) {
    const isNew = isFresh(entry);
    decided.current = { openedAt: entry.openedAt, fresh: isNew, moved: isNew && namesASpot(entry) };
  }
  const { fresh, moved } = decided.current;
  useLayoutEffect(() => {
    // The kept scroll is where the person last was. A new spot replaces it, before the panel
    // (`useEntryScroll`, an ancestor, so later) reads it to put it back.
    if (moved) panelStore.noteView(entry.id, { scroll: undefined });
    remember(entry.id, { openedAt: entry.openedAt });
  }, [entry.id, entry.openedAt, moved]);
  const value = useMemo(
    () => ({ id: entry.id, openedAt: entry.openedAt, fresh, moved }),
    [entry.id, entry.openedAt, fresh, moved]
  );
  return <ViewerEntryContext.Provider value={value}>{children}</ViewerEntryContext.Provider>;
}

const ALONE = { openedAt: 0, fresh: true, moved: false };

/** When the entry was last opened or sent somewhere, and whether that is still to be shown. */
export function useOpening(): Pick<ViewerEntry, 'openedAt' | 'fresh' | 'moved'> {
  return useContext(ViewerEntryContext) ?? ALONE;
}

/**
 * One part of the entry's view: read when the viewer mounts and again when someone sends the entry
 * elsewhere, recorded when the person changes it.
 */
export function useKeptView<K extends 'mode' | 'page' | 'sheet' | 'zoom'>(
  part: K
): [EntryView[K], (next: NonNullable<EntryView[K]>) => void] {
  const entry = useContext(ViewerEntryContext);
  const [view, note] = useEntryView(entry?.id ?? '');
  const id = entry?.id;
  const openedAt = entry?.openedAt ?? 0;
  const [kept, setKept] = useState<{ openedAt: number; value: EntryView[K] }>(() => ({
    openedAt,
    value: id ? view[part] : undefined,
  }));
  let { value } = kept;
  if (kept.openedAt !== openedAt) {
    value = id ? (view[part] ?? value) : value;
    setKept({ openedAt, value });
  }
  const set = useCallback(
    (next: NonNullable<EntryView[K]>) => {
      setKept((current) => (current.value === next ? current : { ...current, value: next }));
      if (!id) return;
      if (part === 'page' || part === 'sheet') remember(id, { [part]: next });
      note({ [part]: next } as EntryView);
    },
    [id, note, part]
  );
  return [value, set];
}

export interface ScrollPlace {
  top: number;
  left: number;
}

/**
 * The entry's kept scroll, for content whose scroll the panel cannot read (`useEntryScroll` keeps
 * the layer's own scroller): a frame's document, which only its own script can ask, and a scroller
 * inside another. `initial` is where it was when the viewer mounted, unless the entry was sent to
 * a spot of its own.
 */
export function useKeptScroll(): {
  initial: ScrollPlace | undefined;
  note: (at: ScrollPlace) => void;
} {
  const entry = useContext(ViewerEntryContext);
  const id = entry?.id;
  const [view, keep] = useEntryView(id ?? '');
  const [initial] = useState(() => (id && !entry?.moved ? view.scroll : undefined));
  const note = useCallback(
    (at: ScrollPlace) => {
      if (id) keep({ scroll: at });
    },
    [id, keep]
  );
  return { initial, note };
}

/** The revision of the bytes each entry shows, which an attachment made from it names. */
const revisions = new Map<string, string>();

/** `PreviewBody` says which revision it drew, for as long as it draws it. */
export function useShownRevision(entryId: string, revision: string | undefined): void {
  useLayoutEffect(() => {
    if (!revision) return;
    revisions.set(entryId, revision);
    return () => {
      if (revisions.get(entryId) === revision) revisions.delete(entryId);
    };
  }, [entryId, revision]);
}

export function shownRevision(entryId: string): string | undefined {
  return revisions.get(entryId);
}

/** Tests only. */
export function resetShownEntriesForTests(): void {
  shown.clear();
  revisions.clear();
}
