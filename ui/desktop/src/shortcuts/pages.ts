import type { CommandId } from './registry';

/**
 * The pages that have a command, with the address each one opens at: `/` and the name here. The
 * Go menu, the numbered keys and the hints on the rail all read this list.
 */

/** In the rail's order, counting pages and not the New chat button. Their number is their place. */
export const NUMBERED_PAGES = [
  ['page.home', ''],
  ['page.crew', 'crew'],
  ['page.history', 'sessions'],
  ['page.workflows', 'workflows'],
  ['page.scheduler', 'schedules'],
  ['page.extensions', 'extensions'],
  ['page.skills', 'skills'],
] as const satisfies readonly (readonly [CommandId, string])[];

/** The rest have no key. They are in the Go menu. */
export const OTHER_PAGES = [
  ['page.knowledge', 'knowledge'],
  ['page.dictionary', 'dictionary'],
  ['page.applications', 'applications'],
  ['page.models', 'models'],
] as const satisfies readonly (readonly [CommandId, string])[];

const PAGES: readonly (readonly [CommandId, string])[] = [...NUMBERED_PAGES, ...OTHER_PAGES];

/** The page a command opens, as a path. Null when the command is not a page. */
export function pagePathOf(id: CommandId): string | null {
  const page = PAGES.find(([command]) => command === id);
  return page ? `/${page[1]}` : null;
}

/** The command that opens the page at this path, for its hint. */
export function pageCommandOf(path: string): CommandId | undefined {
  return PAGES.find(([, view]) => `/${view}` === path)?.[0];
}
