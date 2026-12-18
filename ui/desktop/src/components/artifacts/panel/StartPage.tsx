import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentType,
} from 'react';
import type { EmbeddedBrowserBookmark, EmbeddedBrowserSuggestion } from '../../../browser/types';
import { folderName, homeFolder, tildePath } from '../../../utils/folderPath';
import { DECISION_HISTORY_TITLE } from '../../../utils/sessionDecisions';
import { isBrowserSurface } from '../../../utils/surface';
import { Bookmark, File, Folder, FolderOpen, Globe } from '../../icons/app-icons';
import { ENTITY_ICONS } from '../../icons/entity-icons';
import { ShowAll, foldedCount } from '../../ui/show-all';
import { useArtifactChat } from '../ArtifactChatContext';
import { EMPTY_ARTIFACT_INDEX, type ArtifactIndex } from '../artifactIndex';
import { PREVIEW_COPY } from '../copy';
import { opensNewTab } from '../files/FileTree';
import { useFileLinkExistences } from '../fileLinkStatus';
import { chatPlaces, filterPlaces } from './chatPlaces';
import { siteTarget } from './locationTarget';
import { shortAddress } from './locationText';
import type { PanelPlace } from './panelTypes';
import { baseName } from './placeFromArtifact';
import type { LocationField } from './useLocationField';

/** How many of the chat's own things are listed before "Show all". */
export const CHAT_ROWS = 8;
/** How many pages from the browser's history. */
export const VISITED_ROWS = 5;
const SUGGEST_DELAY_MS = 120;

interface Row {
  id: string;
  icon: ComponentType<{ size?: number; className?: string }>;
  title: string;
  detail?: string;
  run(how: { newTab: boolean }): void;
}

/**
 * An empty tab (panel.md 10): what it can become, and what the chat made. The field in the bar is
 * its one field. The same list stands in for a tab's content while its location is being changed.
 */
export function StartPage({
  field,
  sessionId,
  workingDir,
}: {
  field: LocationField;
  sessionId?: string;
  workingDir?: string;
}) {
  const { listId, go, openWebsite, website } = field;
  const typed = (field.typed ?? '').trim();
  const desktop = !isBrowserSurface() && Boolean(window.electron?.panelFiles);

  const actions = useMemo<Row[]>(() => {
    if (typed) return [];
    const rows: Row[] = [];
    if (desktop) {
      const choose = (kind: 'file' | 'folder') => (how: { newTab: boolean }) =>
        void window.electron.panelFiles?.choose(kind, workingDir).then((path) => {
          if (path) go({ kind: 'file', path }, baseName(path), how);
        });
      rows.push(
        { id: 'file', icon: File, title: PREVIEW_COPY.openAFile, run: choose('file') },
        { id: 'folder', icon: FolderOpen, title: PREVIEW_COPY.openAFolder, run: choose('folder') }
      );
      if (window.electron?.embeddedBrowser) {
        rows.push({ id: 'site', icon: Globe, title: PREVIEW_COPY.openAWebsite, run: openWebsite });
      }
      if (workingDir) {
        rows.push({
          id: 'here',
          icon: Folder,
          title: folderName(workingDir, homeFolder()),
          detail: tildePath(workingDir, homeFolder()),
          run: (how) => go({ kind: 'file', path: workingDir }, baseName(workingDir), how),
        });
      }
    }
    if (sessionId) {
      const place: PanelPlace = { kind: 'decisions', sessionId, filter: {} };
      rows.push({
        id: 'decisions',
        icon: ENTITY_ICONS.decision,
        title: PREVIEW_COPY.decisionsInChat,
        run: (how) => go(place, DECISION_HISTORY_TITLE, how),
      });
    }
    return rows;
  }, [desktop, go, openWebsite, sessionId, typed, workingDir]);

  const bookmarks = useBookmarks(desktop && website && !typed);
  const bookmarkRows = useMemo<Row[]>(
    () => bookmarks.map((page, index) => pageRow(`bookmark-${index}`, page, Bookmark, go)),
    [bookmarks, go]
  );

  const places = useChatPlaces(workingDir);
  const chatRows = useMemo<Row[]>(
    () =>
      filterPlaces(places, typed).map((place) => ({
        id: place.key,
        icon: place.icon,
        title: place.title,
        detail: place.detail,
        run: (how) => go(place.place, place.title, how),
      })),
    [go, places, typed]
  );

  const visited = useVisited(desktop ? typed : '');
  const visitedRows = useMemo<Row[]>(() => {
    const listed = new Set(
      places.flatMap(({ place }) => (place.kind === 'web' ? [place.url] : []))
    );
    return visited
      .filter((page) => !listed.has(page.url))
      .slice(0, VISITED_ROWS)
      .map((page, index) =>
        pageRow(`visited-${index}`, page, page.bookmarked ? Bookmark : Globe, go)
      );
  }, [go, places, visited]);

  const [allOf, setAllOf] = useState<{ chat?: boolean; bookmarks?: boolean }>({});
  const groups = [
    { name: 'open', rows: actions, shown: actions.length },
    {
      name: 'bookmarks',
      heading: PREVIEW_COPY.bookmarks,
      rows: bookmarkRows,
      shown: allOf.bookmarks ? bookmarkRows.length : foldedCount(bookmarkRows.length, CHAT_ROWS),
      expanded: allOf.bookmarks === true,
      onExpandedChange: (all: boolean) => setAllOf((now) => ({ ...now, bookmarks: all })),
    },
    {
      name: 'chat',
      heading: PREVIEW_COPY.fromThisChat,
      rows: chatRows,
      shown: allOf.chat ? chatRows.length : foldedCount(chatRows.length, CHAT_ROWS),
      expanded: allOf.chat === true,
      onExpandedChange: (all: boolean) => setAllOf((now) => ({ ...now, chat: all })),
    },
    {
      name: 'visited',
      heading: PREVIEW_COPY.pagesVisited,
      rows: visitedRows,
      shown: visitedRows.length,
    },
  ].filter((group) => group.rows.length > 0);

  // The field's own keys move the highlight and take it.
  const rowId = (group: string, index: number) => `${listId}-${group}-${index}`;
  const order = groups.flatMap((group) =>
    group.rows.slice(0, group.shown).map((row, index) => ({ id: rowId(group.name, index), row }))
  );
  const { activeRow, list, setActiveRow } = field;
  useLayoutEffect(() => {
    list.current = {
      move: (by) => {
        if (order.length === 0) return;
        const at = order.findIndex((item) => item.id === activeRow);
        const next = at < 0 ? (by > 0 ? 0 : order.length - 1) : at + by;
        const item = order[next];
        // Past either end the highlight goes, and Enter is the field's again.
        setActiveRow(item ? item.id : null);
        if (item) document.getElementById(item.id)?.scrollIntoView({ block: 'nearest' });
      },
      take: (how) => {
        const item = order.find((each) => each.id === activeRow);
        item?.row.run(how);
        return Boolean(item);
      },
    };
    return () => {
      list.current = null;
    };
  });

  return (
    <div
      className="br-paper br-paper-scroll br-start"
      data-testid="panel-start-page"
      data-location-list={listId}
      data-preview-scroller=""
      // A press in the list is still part of the edit: the field keeps the keyboard.
      onMouseDown={(event) => {
        if (document.activeElement === field.inputRef.current) event.preventDefault();
      }}
    >
      <div className="br-preview-measure br-start__body" data-preview-intrinsic="">
        {!desktop && !typed && <p className="br-start__note">{PREVIEW_COPY.onlyOnDesktop}</p>}
        <div id={listId} role="listbox" aria-label={PREVIEW_COPY.location}>
          {groups.map((group) => (
            <div
              key={group.name}
              role="group"
              className="br-start__group"
              aria-label={group.heading ?? PREVIEW_COPY.newTab}
            >
              {group.heading && (
                <div className="br-start__heading" aria-hidden="true">
                  {group.heading}
                </div>
              )}
              {group.rows.slice(0, group.shown).map((row, index) => (
                <StartRow
                  key={row.id}
                  id={rowId(group.name, index)}
                  row={row}
                  active={activeRow === rowId(group.name, index)}
                />
              ))}
              {group.onExpandedChange &&
                foldedCount(group.rows.length, CHAT_ROWS) < group.rows.length && (
                  <div role="presentation" className="br-start__all">
                    <ShowAll
                      total={group.rows.length}
                      expanded={group.expanded}
                      onExpandedChange={group.onExpandedChange}
                      controls={listId}
                    />
                  </div>
                )}
            </div>
          ))}
        </div>
        {desktop && !typed && <p className="br-start__note">{PREVIEW_COPY.orDrop}</p>}
      </div>
    </div>
  );
}

function StartRow({ id, row, active }: { id: string; row: Row; active: boolean }) {
  const Glyph = row.icon;
  return (
    <div
      id={id}
      role="option"
      aria-selected={active}
      aria-label={row.detail ? `${row.title}, ${row.detail}` : row.title}
      className="br-start__row"
      title={row.detail ? `${row.title}\n${row.detail}` : undefined}
      onClick={(event) => row.run({ newTab: opensNewTab(event) })}
      onAuxClick={(event) => {
        if (event.button !== 1) return;
        event.preventDefault();
        row.run({ newTab: true });
      }}
    >
      <Glyph size={16} className="br-start__glyph" aria-hidden="true" />
      <span className="br-start__title">{row.title}</span>
      {row.detail && <span className="br-start__detail">{row.detail}</span>}
    </div>
  );
}

function pageRow(
  id: string,
  page: { url: string; title: string },
  icon: Row['icon'],
  go: LocationField['go']
): Row {
  const address = shortAddress(page.url);
  const title = page.title.trim() || address;
  return {
    id,
    icon,
    title,
    detail: title === address ? undefined : address,
    run: (how) => {
      const site = siteTarget(page.url);
      if ('place' in site) go(site.place, title, how);
    },
  };
}

const noSubscription = () => () => {};

const sameEntries = (a: ArtifactIndex, b: ArtifactIndex) =>
  a === b ||
  (a.entries.length === b.entries.length &&
    a.entries.every((entry, index) => {
      const other = b.entries[index];
      return entry.key === other.key && entry.turn === other.turn && entry.title === other.title;
    }));

/** What the chat made or named. A streamed word changes the index and none of these. */
function useChatPlaces(workingDir: string | undefined) {
  const store = useArtifactChat()?.index;
  const kept = useRef<ArtifactIndex>(EMPTY_ARTIFACT_INDEX);
  const read = useCallback(() => {
    const next = store?.get() ?? EMPTY_ARTIFACT_INDEX;
    if (!sameEntries(kept.current, next)) kept.current = next;
    return kept.current;
  }, [store]);
  const index = useSyncExternalStore(store?.subscribe ?? noSubscription, read, read);

  // A file the assistant only named is listed once it is known to be there.
  const named = useMemo(
    () =>
      index.entries.flatMap((entry) => {
        const source = entry.mentionedOnly ? entry.source() : null;
        return source?.kind === 'file' ? [{ path: source.path, workingDir }] : [];
      }),
    [index, workingDir]
  );
  const existence = useFileLinkExistences(named);
  return useMemo(
    () =>
      chatPlaces(index, {
        workingDir,
        home: homeFolder(),
        isMissing: (path) => {
          const verdict = existence.of(path, workingDir);
          return verdict === 'missing' || verdict === 'checking';
        },
      }),
    [existence, index, workingDir]
  );
}

const NO_PAGES: EmbeddedBrowserSuggestion[] = [];

/** The pages of the browser's own history that the typed words are in. */
function useVisited(typed: string): EmbeddedBrowserSuggestion[] {
  const [pages, setPages] = useState(NO_PAGES);
  useEffect(() => {
    const suggest = window.electron?.embeddedBrowser?.suggest;
    if (!typed || !suggest) {
      setPages(NO_PAGES);
      return;
    }
    let current = true;
    // The last answer stays while the next is on its way, so the rows do not blink with each key.
    const timer = setTimeout(() => {
      void Promise.resolve(suggest(typed))
        .then((found) => {
          if (current) setPages(found ?? NO_PAGES);
        })
        .catch(() => undefined);
    }, SUGGEST_DELAY_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [typed]);
  return typed ? pages : NO_PAGES;
}

const NO_BOOKMARKS: EmbeddedBrowserBookmark[] = [];

function useBookmarks(wanted: boolean): EmbeddedBrowserBookmark[] {
  const [bookmarks, setBookmarks] = useState(NO_BOOKMARKS);
  useEffect(() => {
    if (!wanted) return;
    let current = true;
    void Promise.resolve(window.electron?.embeddedBrowser?.bookmarks?.())
      .then((all) => {
        if (current) setBookmarks(all ?? NO_BOOKMARKS);
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [wanted]);
  return wanted ? bookmarks : NO_BOOKMARKS;
}
