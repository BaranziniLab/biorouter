import {
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
  useEffect,
  useId,
  useState,
} from 'react';
import type { FolderEntry, PanelFolderListing } from '../../../preload';
import { ShowAll, foldedCount } from '../../ui/show-all';
import { formatBytes } from '../artifactIdentity';
import MarkdownDocument from '../MarkdownDocument';
import { DESKTOP_ONLY } from '../panel/loadContent';
import { PreviewSkeleton } from '../panel/panelControls';
import { placeFromArtifact } from '../panel/placeFromArtifact';
import { folderListing, useFolders } from '../panel/usePanelContent';
import type { OpenPlace } from '../viewers/PreviewBody';
import { TREE_COPY, itemGlyph, opensNewTab } from './FileTree';
import './files.css';

/** Rows drawn before "Show all". */
export const LISTING_ROWS = 200;

/** "12 KB": the app's byte format without an empty decimal. */
const fileSize = (bytes: number) => formatBytes(bytes).replace('.0 ', ' ');

/** When an item changed: the time today, the day this year, and the year before that. */
export function changedOn(time: number, now = Date.now()): { short: string; long: string } {
  const at = new Date(time);
  const today = new Date(now);
  if (at.toDateString() === today.toDateString()) {
    const clock = new Intl.DateTimeFormat(undefined, { timeStyle: 'short' }).format(at);
    return { short: clock, long: `today at ${clock}` };
  }
  const year = at.getFullYear() === today.getFullYear() ? undefined : ('numeric' as const);
  const day = (month: 'short' | 'long') =>
    new Intl.DateTimeFormat(undefined, { day: 'numeric', month, year }).format(at);
  return { short: day('short'), long: day('long') };
}

/** One name for the whole row: "counts.csv, 12 KB, changed 3 December". */
function rowName(entry: FolderEntry): string {
  return [
    entry.name,
    entry.isDirectory ? 'folder' : entry.size === undefined ? null : fileSize(entry.size),
    entry.modifiedAt === undefined ? null : `changed ${changedOn(entry.modifiedAt).long}`,
  ]
    .filter(Boolean)
    .join(', ');
}

const README_NAMES = ['readme.md', 'readme.markdown', 'readme.txt', 'readme'];

/** The folder's README, whatever its case; Markdown first. */
export function readmeIn(entries: readonly FolderEntry[]): FolderEntry | undefined {
  for (const name of README_NAMES) {
    const found = entries.find((entry) => !entry.isDirectory && entry.name.toLowerCase() === name);
    if (found) return found;
  }
  return undefined;
}

/** The README's text, read again when the listing says that it changed. */
function useReadme(entry: FolderEntry | undefined): { path: string; text: string } | null {
  const [readme, setReadme] = useState<{ path: string; text: string } | null>(null);
  const path = entry?.path;
  const version = entry ? `${entry.modifiedAt}:${entry.size}` : '';
  useEffect(() => {
    if (path === undefined) {
      setReadme(null);
      return;
    }
    let left = false;
    window.electron.readArtifactFile(path).then(
      (file) => {
        if (left || !('text' in file)) return;
        setReadme((before) =>
          before?.path === path && before.text === file.text ? before : { path, text: file.text }
        );
      },
      () => {}
    );
    return () => {
      left = true;
    };
  }, [path, version]);
  return readme && readme.path === path ? readme : null;
}

/** False while its box has no size: a panel behind another chat watches nothing. */
function useOnScreen(box: HTMLElement | null): boolean {
  const [onScreen, setOnScreen] = useState(true);
  useEffect(() => {
    if (!box || typeof ResizeObserver === 'undefined') return;
    const resizes = new ResizeObserver(() =>
      setOnScreen(box.clientWidth > 0 || box.clientHeight > 0)
    );
    resizes.observe(box);
    return () => resizes.disconnect();
  }, [box]);
  return onScreen;
}

/**
 * A folder as the panel's content (panel.md 12.4): its items by name, folders first, with their
 * size and when they changed, and its README under them. A click opens an item in this tab; a
 * modified or a middle click opens it in a new one.
 */
export function FolderListing({
  path,
  onOpenPlace,
}: {
  path: string;
  onOpenPlace: OpenPlace;
}): ReactElement {
  const [box, setBox] = useState<HTMLElement | null>(null);
  useFolders([path], useOnScreen(box));
  const listing = folderListing(path);

  let body: ReactNode;
  if (!window.electron?.panelFiles) body = <Sentence>{DESKTOP_ONLY}</Sentence>;
  else if (!listing) body = <PreviewSkeleton />;
  else if (!listing.found) body = <Sentence>{TREE_COPY.unreadable}</Sentence>;
  else body = <Listing key={path} listing={listing} onOpenPlace={onOpenPlace} />;

  return (
    <div
      ref={setBox}
      className="br-paper br-paper-scroll br-listing"
      data-preview-scroller=""
      data-testid="folder-listing"
    >
      {body}
    </div>
  );
}

function Sentence({ children }: { children: ReactNode }) {
  return (
    <div className="br-preview-state">
      <p className="br-preview-state__line text-body text-text-muted">{children}</p>
    </div>
  );
}

function Listing({
  listing,
  onOpenPlace,
}: {
  listing: Extract<PanelFolderListing, { found: true }>;
  onOpenPlace: OpenPlace;
}) {
  const { entries } = listing;
  const [all, setAll] = useState(false);
  const rowsId = useId();
  const readme = useReadme(readmeIn(entries));
  const folded = foldedCount(entries.length, LISTING_ROWS);
  const shown = all ? entries : entries.slice(0, folded);

  if (entries.length === 0) return <Sentence>{TREE_COPY.empty}</Sentence>;

  const open = (entry: FolderEntry, newTab: boolean) =>
    onOpenPlace({ kind: 'file', path: entry.path }, { newTab });

  // Every row is a Tab stop, as any list of links is; the arrows go from one to the next.
  const onKeyDown = (event: KeyboardEvent<HTMLUListElement>) => {
    const rows = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button')];
    const at = rows.indexOf(event.target as HTMLButtonElement);
    if (event.altKey) return;
    if (event.metaKey || event.ctrlKey) {
      // A button does not press itself with ⌘ or Ctrl held: this is the click with one held.
      if (event.key !== 'Enter' || event.repeat || !shown[at]) return;
      event.preventDefault();
      open(shown[at], true);
      return;
    }
    const next = {
      ArrowDown: Math.min(rows.length - 1, at + 1),
      ArrowUp: Math.max(0, at - 1),
      Home: 0,
      End: rows.length - 1,
    }[event.key];
    if (at < 0 || next === undefined) return;
    event.preventDefault();
    rows[next].focus();
  };

  return (
    <>
      <div className="br-preview-measure br-listing__body" data-preview-intrinsic="">
        <div className="br-listing__list">
          <ul
            id={rowsId}
            className="br-listing__rows"
            data-long={shown.length > LISTING_ROWS ? '' : undefined}
            onKeyDown={onKeyDown}
          >
            {shown.map((entry) => (
              <li key={entry.path}>
                <ListingRow entry={entry} onOpen={open} />
              </li>
            ))}
          </ul>
          {folded < entries.length && (
            <ShowAll
              total={entries.length}
              expanded={all}
              onExpandedChange={setAll}
              noun="items"
              controls={rowsId}
            />
          )}
          {listing.truncated && (
            <p className="br-listing__note">{TREE_COPY.firstFiles(entries.length)}</p>
          )}
        </div>
      </div>
      {readme && <Readme readme={readme} onOpenPlace={onOpenPlace} />}
    </>
  );
}

function ListingRow({
  entry,
  onOpen,
}: {
  entry: FolderEntry;
  onOpen: (entry: FolderEntry, newTab: boolean) => void;
}) {
  const Glyph = itemGlyph(entry);
  return (
    <button
      type="button"
      className="br-listing__row"
      aria-label={rowName(entry)}
      title={entry.name}
      onClick={(event) => {
        // The second click of a double click belongs to the first (`useTreePane`).
        if (event.detail < 2) onOpen(entry, opensNewTab(event));
      }}
      onAuxClick={(event) => {
        if (event.button !== 1) return;
        event.preventDefault();
        onOpen(entry, true);
      }}
    >
      <Glyph size={16} className="br-listing__glyph" aria-hidden="true" />
      <span className="br-listing__name">{entry.name}</span>
      <span className="br-listing__size br-digits">
        {entry.isDirectory || entry.size === undefined ? '' : fileSize(entry.size)}
      </span>
      <span className="br-listing__changed br-digits">
        {entry.modifiedAt === undefined ? '' : changedOn(entry.modifiedAt).short}
      </span>
    </button>
  );
}

function Readme({
  readme,
  onOpenPlace,
}: {
  readme: { path: string; text: string };
  onOpenPlace: OpenPlace;
}) {
  return (
    <div className="br-listing__readme">
      <div className="br-preview-measure">
        <div className="br-listing__rule" />
      </div>
      <MarkdownDocument
        text={readme.text}
        path={readme.path}
        onOpenArtifact={(artifact, newTab) => onOpenPlace(placeFromArtifact(artifact), { newTab })}
      />
    </div>
  );
}
