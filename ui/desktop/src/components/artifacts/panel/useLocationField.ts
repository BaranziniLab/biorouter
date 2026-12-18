import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from 'react';
import { isComposing } from '../../../shortcuts/match';
import { openInBrowser } from '../../../utils/openInBrowser';
import { PREVIEW_COPY } from '../copy';
import { pageHost } from '../web/pageHost';
import { resolveTyped } from './locationTarget';
import { panelStore } from './panelStore';
import type { PanelEntry, PanelKey, PanelPlace, PanelTab } from './panelTypes';

/**
 * The one field of a tab (panel.md 9, 10): the bar's location while it is being edited, and the
 * field of an empty tab. The bar draws the field (`LocationField`) and the body draws the list it
 * filters (`StartPage`), so what is typed lives here, above both.
 */

/** What the list under the field answers to the field's keys. */
export interface LocationList {
  /** Moves the highlight; from none, to the first or the last row. */
  move(by: 1 | -1): void;
  /** Takes the highlighted row. False when none is. */
  take(how: { newTab: boolean }): boolean;
}

interface Draft {
  entryId: string;
  text: string;
  /** "Open a website" was chosen: the field asks for an address or words to search for. */
  website: boolean;
}

export interface LocationField {
  /** The field is drawn: the place is being edited, or the tab is empty. */
  editing: boolean;
  text: string;
  /** What the list is filtered by. Null while the tab shows its own content. */
  typed: string | null;
  website: boolean;
  /** Why the last Enter opened nothing. */
  refused: string | null;
  inputRef: RefObject<HTMLInputElement | null>;
  list: RefObject<LocationList | null>;
  /** The highlighted row's id, and the list's. */
  activeRow: string | null;
  setActiveRow(id: string | null): void;
  listId: string;
  /** Starts an edit with the whole place selected. False when the place can only be read. */
  edit(): boolean;
  /** Puts the old text back. */
  leave(): void;
  change(text: string): void;
  onKeyDown(event: KeyboardEvent<HTMLInputElement>): void;
  onBlur(next: EventTarget | null): void;
  openWebsite(): void;
  go(place: PanelPlace, title: string, how: { newTab: boolean }): void;
}

export function useLocationField({
  panelKey,
  tab,
  entry,
  full,
  base,
  workingDir,
  listId,
  onUnchanged,
}: {
  panelKey: PanelKey;
  tab: PanelTab | null;
  entry: PanelEntry | null;
  /** The whole path or address, as the field opens with it. Null where it can only be read. */
  full: string | null;
  /** The folder the tab is in. */
  base: string | null;
  workingDir?: string;
  listId: string;
  /** Enter with the place as it was: show it again. */
  onUnchanged(): void;
}): LocationField {
  const [draft, setDraft] = useState<Draft | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  const [activeRow, setActiveRow] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const list = useRef<LocationList | null>(null);
  /** One number per try: an answer that comes after the person typed on is dropped. */
  const run = useRef(0);

  const entryId = entry?.id ?? null;
  const tabId = tab?.id ?? null;
  const isStart = entry?.place.kind === 'start';
  const own = draft && draft.entryId === entryId ? draft : null;
  const text = own?.text ?? '';
  const editing = isStart || own !== null;
  const typed = isStart ? text : own && own.text !== full ? own.text : null;

  const settle = useCallback(() => {
    run.current += 1;
    setRefused(null);
    setActiveRow(null);
  }, []);

  // Another tab, or another place in this one: an edit of the old place is over.
  useEffect(() => settle, [entryId, settle]);

  const leave = useCallback(() => {
    settle();
    setDraft(null);
  }, [settle]);

  const edit = useCallback(() => {
    if (isStart) {
      inputRef.current?.focus({ preventScroll: true });
      inputRef.current?.select();
      return true;
    }
    if (entryId === null || full === null) return false;
    if (inputRef.current) {
      inputRef.current.focus({ preventScroll: true });
      inputRef.current.select();
    } else {
      setDraft({ entryId, text: full, website: false });
    }
    return true;
  }, [entryId, full, isStart]);

  const change = useCallback(
    (next: string) => {
      if (entryId === null) return;
      settle();
      setDraft((current) => ({
        entryId,
        text: next,
        website: current?.entryId === entryId && current.website,
      }));
    },
    [entryId, settle]
  );

  const openWebsite = useCallback(() => {
    if (entryId === null) return;
    settle();
    setDraft((current) => ({
      entryId,
      text: current?.entryId === entryId ? current.text : '',
      website: true,
    }));
    inputRef.current?.focus({ preventScroll: true });
  }, [entryId, settle]);

  const go = useCallback(
    (place: PanelPlace, title: string, { newTab }: { newTab: boolean }) => {
      leave();
      if (newTab || tabId === null) {
        panelStore.openPlace(panelKey, place, title, { newTab: true });
        return;
      }
      // A website goes to a website in its own page, which keeps the page's history.
      if (place.kind === 'web' && !place.viewId && pageHost.navigate(panelKey, tabId, place.url)) {
        return;
      }
      panelStore.navigate(panelKey, tabId, place, title);
    },
    [leave, panelKey, tabId]
  );

  const enter = async (newTab: boolean) => {
    if (list.current?.take({ newTab })) return;
    if (!isStart && text === full && !newTab) {
      leave();
      onUnchanged();
      return;
    }
    const mine = ++run.current;
    const searchEngine = await Promise.resolve(
      window.electron?.embeddedBrowser?.searchEngine?.()
    ).catch(() => null);
    const target = await resolveTyped(text, {
      base,
      workingDir,
      searchEngine,
      files: window.electron?.panelFiles,
    }).catch(() => ({ refused: PREVIEW_COPY.couldNotOpenTyped }));
    if (run.current !== mine || !target) return;
    if ('refused' in target) {
      setRefused(target.refused);
      return;
    }
    if ('external' in target) {
      leave();
      void openInBrowser(target.external);
      return;
    }
    go(target.place, target.title, { newTab });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isComposing(event)) return;
    if (event.key === 'Enter') {
      event.preventDefault();
      void enter(event.metaKey || event.ctrlKey);
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      if (!list.current || event.altKey || event.metaKey || event.ctrlKey) return;
      event.preventDefault();
      list.current.move(event.key === 'ArrowDown' ? 1 : -1);
    } else if (event.key === 'Escape') {
      // An empty tab's field stays: Escape only clears what was typed, and then means nothing here.
      if (isStart && !own) return;
      event.preventDefault();
      event.stopPropagation();
      leave();
    }
  };

  const onBlur = (next: EventTarget | null) => {
    if (isStart) return;
    // The window lost the keyboard, not the field; and a row of the list is still this edit.
    if (document.activeElement === inputRef.current) return;
    if (next instanceof Element && next.closest(`[data-location-list="${listId}"]`)) return;
    leave();
  };

  return {
    editing,
    text,
    typed,
    website: own?.website ?? false,
    refused,
    inputRef,
    list,
    activeRow,
    setActiveRow,
    listId,
    edit,
    leave,
    change,
    onKeyDown,
    onBlur,
    openWebsite,
    go,
  };
}
