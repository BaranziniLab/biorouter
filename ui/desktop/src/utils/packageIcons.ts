/**
 * The icons that makers ship with their packages (docs/extensions/package-icons.md), as the
 * daemon's `GET /icons` gives them: numbers and hex colours, never SVG text. One store for the
 * window, read with `useSyncExternalStore`, so no provider is needed and every place that draws an
 * item draws the same icon.
 *
 * It asks when the first icon is drawn, then whenever the catalog changes, the window is focused or
 * a page that lists items opens ({@link refreshPackageIcons}). A failure is quiet: what is drawn
 * stays, an item not yet answered for draws its kind's plain mark, and the next of those moments
 * asks again. An icon that a later answer brings replaces the mark.
 *
 * ⚠ The answer is not trusted to be drawable. {@link readPackageIcon} checks every icon before
 * anything reads a path or a colour from it, and one that fails is no icon at all.
 */
import { useSyncExternalStore } from 'react';
import { packageIcons } from '../api';
import { client } from '../api/client.gen';
import { CATALOG_CHANGED_EVENT } from './catalogSubscription';
import { allExtensionKeys } from './extensionRenames';

export type PackageIconKind = 'skill' | 'bundle' | 'extension' | 'workflow' | 'application';

export interface PackageIconMark {
  /** Absolute M L C Q A Z and numbers, on a 16 by 16 grid. */
  d: string;
  /** 0 is the line colour. Absent is no line. */
  stroke?: 0;
  /** 0 is the line colour, 1 and 2 an accent. Absent is no fill. */
  fill?: 0 | 1 | 2;
}

export interface PackageIconDrawing {
  color: string;
  accents: string[];
  marks: PackageIconMark[];
}

// The renderer's own copy of the two checks every reader of the wire makes
// (`WIRE_PATH` and `WIRE_COLOR` in `landing/scripts/lib/icon-check.mjs`).
const PATH = /^[MLCQAZ0-9 .-]{1,2000}$/;
const COLOR = /^#[0-9a-f]{6}$/;
const MAX_MARKS = 10;
const MAX_ACCENTS = 2;

/** An answer that says `pending` left items out. It is asked again this soon, this many times. */
const PENDING_DELAY_MS = 250;
const PENDING_ASKS = 20;

const GROUPS = ['skills', 'bundles', 'extensions', 'workflows', 'applications', 'market'] as const;
type Group = (typeof GROUPS)[number];
type Icons = Record<Group, Record<string, unknown>>;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** One icon off the wire, or null when any part the app would draw fails a check. */
export function readPackageIcon(value: unknown): PackageIconDrawing | null {
  if (!isRecord(value)) return null;
  const { color, accents = [], marks } = value;
  if (typeof color !== 'string' || !COLOR.test(color)) return null;
  if (!Array.isArray(accents) || accents.length > MAX_ACCENTS) return null;
  if (!accents.every((accent) => typeof accent === 'string' && COLOR.test(accent))) return null;
  if (!Array.isArray(marks) || marks.length < 1 || marks.length > MAX_MARKS) return null;
  for (const mark of marks as unknown[]) {
    if (!isRecord(mark) || typeof mark.d !== 'string' || !PATH.test(mark.d)) return null;
    const { stroke, fill } = mark;
    if (stroke === undefined && fill === undefined) return null;
    if (stroke !== undefined && stroke !== 0) return null;
    if (fill !== undefined && ![0, 1, 2].slice(0, accents.length + 1).includes(fill as number))
      return null;
  }
  return { color, accents: accents as string[], marks: marks as PackageIconMark[] };
}

const noIcons = () => Object.fromEntries(GROUPS.map((group) => [group, {}])) as Icons;

let icons = noIcons();
let revision: unknown;
/** Whether a whole answer has arrived, so an item that is not in it has no icon. */
let answered = false;
/** Whether an ask came back with no answer, so an item no answer has named draws its plain mark. */
let failed = false;
let asking = false;
let changedWhileAsking = false;
let listening = false;
const checked = new WeakMap<object, PackageIconDrawing | null>();
const listeners = new Set<() => void>();

/**
 * One answer from `GET /icons`, null for anything that is not one (an older daemon's 404, a 500,
 * no daemon, a body with no revision), and undefined when there was nobody to ask.
 */
async function ask(): Promise<Record<string, unknown> | null | undefined> {
  // Before `renderer.tsx` has told the client where its daemon is, there is nobody to ask.
  const { baseUrl, headers } = client.getConfig();
  if (!baseUrl || !new Headers(headers as HeadersInit | undefined).get('X-Secret-Key'))
    return undefined;
  try {
    // Read as JSON whatever the answer says it is; anything else is no answer.
    const { data } = await packageIcons({ parseAs: 'json' });
    return isRecord(data) && typeof data.revision === 'string' ? data : null;
  } catch {
    return null;
  }
}

function take(body: Record<string, unknown>, whole: boolean) {
  if (body.revision === revision && (answered || !whole)) return;
  revision = body.revision;
  const next = noIcons();
  for (const group of GROUPS) {
    const given = body[group];
    // What a partial answer has not reached keeps the drawing it has.
    next[group] = { ...(whole ? {} : icons[group]), ...(isRecord(given) ? given : {}) };
  }
  icons = next;
  answered ||= whole;
  tell();
}

function tell() {
  for (const listener of listeners) listener();
}

async function refresh() {
  asking = true;
  try {
    for (let left = PENDING_ASKS; left > 0; ) {
      changedWhileAsking = false;
      const body = await ask();
      if (body === undefined) break;
      const pending = body?.pending === true;
      if (pending) left -= 1;
      if (body) take(body, !pending || left === 0);
      else if (!answered && !failed) {
        failed = true;
        tell();
      }
      if (pending) await new Promise((resolve) => setTimeout(resolve, PENDING_DELAY_MS));
      else if (!changedWhileAsking) break;
    }
  } finally {
    asking = false;
  }
}

/** Ask for the icons again: a page that lists items has opened, or the window is back in front. */
export function refreshPackageIcons() {
  if (!asking) void refresh();
}

function catalogChanged() {
  // An answer already on its way may have been read before the change.
  changedWhileAsking = true;
  refreshPackageIcons();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (!listening) {
    listening = true;
    window.addEventListener(CATALOG_CHANGED_EVENT, catalogChanged);
    window.addEventListener('focus', refreshPackageIcons);
    refreshPackageIcons();
  }
  return () => {
    listeners.delete(listener);
  };
}

function placesOf(kind: PackageIconKind, id: string, market: boolean): Array<[Group, string]> {
  if (market) return [['market', `${kind === 'bundle' ? 'skill' : kind}:${id}`]];
  switch (kind) {
    case 'skill':
      // Some of Biorouter's own skill rows stand for a whole bundle (`knowledge-bases`).
      return [
        ['skills', id],
        ['bundles', id],
      ];
    case 'bundle':
      return [['bundles', id]];
    case 'extension':
      // An old chat and an old configuration name an extension by an id it had before.
      return allExtensionKeys(id).map((key) => ['extensions', key]);
    case 'workflow':
      return [['workflows', id]];
    case 'application':
      return [['applications', id]];
  }
}

function find(
  kind: PackageIconKind,
  id: string,
  market: boolean
): PackageIconDrawing | null | undefined {
  for (const [group, key] of placesOf(kind, id, market)) {
    const value = Object.prototype.hasOwnProperty.call(icons[group], key) && icons[group][key];
    if (!isRecord(value)) continue;
    if (!checked.has(value)) checked.set(value, readPackageIcon(value));
    const drawing = checked.get(value);
    if (drawing) return drawing;
  }
  return answered || failed ? null : undefined;
}

/**
 * The icon an item ships: `null` when it ships none that can be drawn or the daemon could not say,
 * and `undefined` until the first ask has come back. `market` reads a marketplace listing, where
 * `id` is its registry id.
 */
export function usePackageIcon(
  kind: PackageIconKind,
  id: string,
  market = false
): PackageIconDrawing | null | undefined {
  const read = () => find(kind, id, market);
  return useSyncExternalStore(subscribe, read, read);
}

/** For tests: forget every answer, as a window that has just opened. */
export function resetPackageIconsForTests() {
  window.removeEventListener(CATALOG_CHANGED_EVENT, catalogChanged);
  window.removeEventListener('focus', refreshPackageIcons);
  icons = noIcons();
  revision = undefined;
  answered = failed = asking = changedWhileAsking = listening = false;
  listeners.clear();
}
