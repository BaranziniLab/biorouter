import type { LibraryKind } from './types';

/**
 * Every visible string the library pages and their card share, in one place. Tests import these
 * rather than restating them: sentence case, "Biorouter", no dashes as punctuation.
 */
export const LIBRARY_COPY = {
  /** What Local holds, in its info mark. */
  localHelp: {
    skill: 'Installed from the marketplace, or built into Biorouter.',
    extension: 'Installed from the marketplace, or built into Biorouter.',
    workflow: 'Added from the marketplace.',
  } satisfies Record<LibraryKind, string>,
  fromMarket: 'From the marketplace',
  builtIn: 'Built into Biorouter',
  /** The first sentence of the marketplace's info mark; the second is the catalog's age. */
  market: 'From BAAM, the Biorouter AI Agent Marketplace.',
  checked: (when?: string) => (when ? `Checked ${when}.` : 'Checked just now.'),
  saved: (when?: string) =>
    when ? `Showing the catalog saved ${when}.` : 'Showing the bundled catalog.',
  offline: 'Offline',
  openInBrowser: 'Open in browser',
  /** A bundle's count while some of its members are on and some are off. */
  someOn: (on: number, total: number) => `${on} of ${total} on`,
  /** The chevron's name: what it opens, and where. */
  showMembers: (count: number, kind: LibraryKind, name: string) =>
    `Show the ${count === 1 ? kind : `${count} ${kind}s`} in ${name}`,
} as const;

/** The card's labels, in the order it draws them. */
export const CARD_COPY = {
  affiliation: (names: string) => `Affiliation: ${names}`,
  madeBy: 'Made by',
  curatedBy: 'Curated by',
  source: 'Source',
  version: 'Version',
  license: 'License',
  requirements: 'Requirements',
  tags: 'Tags',
  download: 'Download',
  tools: 'Tools',
  examples: 'Examples',
  sources: 'Sources',
} as const;
