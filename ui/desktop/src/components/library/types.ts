import type { ReactNode } from 'react';
import type { SwitchState } from '../../api';
import type { ItemCredit } from '../baam/credits';
import type { RegistryLoad } from '../baam/registry';
import type { MenuKeyAction } from '../ui/menu-key';
import type { RowActionItem } from '../ui/row-actions';

export type { SwitchState };
export type LibraryKind = 'skill' | 'extension' | 'workflow';
export type LibrarySource = 'personal' | 'installed' | 'builtin' | 'market';
export interface LibraryAction {
  label: string;
  /** What it does, which gives it its letter where a row's menu offers it too
   * (`shortcuts/menuKeys.ts`). `null` for one that is only ever a button. */
  action: MenuKeyAction;
  onSelect: () => void | Promise<unknown>;
  disabled?: boolean;
  /** An action opening its own review or confirmation must release the detail dialog. */
  closeCard?: boolean;
}

/** A longer part of the card: a paragraph, or a list that folds. */
export interface LibrarySection {
  title: string;
  text?: string;
  items?: ReactNode[];
}

export interface LibraryItem {
  /** Stable, unique within this page. Never written to storage or a URL. */
  id: string;
  /** Public BAAM identifier, shared by a marketplace listing and its installed copy. */
  registryId?: string;
  version?: string;
  source: LibrarySource;
  name: string;
  /** What it is. A row gives it one line; the card gives all of it. */
  description: string;
  /** The state a row says in place of its description while the item waits for a person. */
  waiting?: string;
  group?: string;
  category?: string;
  tags?: string[];
  keywords?: string[];
  prefix?: string;
  enabled?: boolean;
  onToggle?: (enabled: boolean) => void | Promise<unknown>;
  toggleLabel?: string;
  /** What a bundle holds: its one row opens to these in place, and each has a card of its own. */
  members?: LibraryItem[];
  /** Set with `members`: whether all of them are on, none, or some. */
  switchState?: SwitchState;
  /** The fold its members open under (`useFolds`), which is stored, so never a path. */
  fold?: string;
  /** Set on a marketplace listing if a matching local copy exists. */
  installed?: boolean;
  primary?: LibraryAction;
  secondary?: LibraryAction;
  /** When set, primary is the ordinary update action and also appears on the row. */
  updateVersion?: string;
  menu?: RowActionItem[];
  hint?: ReactNode;
  /** A state a person must act on: a refusal, a held update, a choice to make. Rows show it too. */
  notice?: ReactNode;
  /** Who may use it. A row marks Private alone, since Public is the ordinary case. */
  tier?: 'private' | 'public';
  enforcementUnconfirmed?: boolean;
  /** Where the tier comes from, as the row's chip says it. */
  tierHelp?: string;
  /** The institutions it belongs to, by name. */
  affiliation?: string;

  // What follows is the card's alone, in the order it draws them.
  /** More paragraphs on what it is, after the description. */
  about?: string[];
  credit?: ItemCredit | null;
  sourceUrl?: string;
  /** The version a person has or would get, then how it updates, one line each. */
  release?: string[];
  license?: string;
  /** Facts only this kind of item has. */
  facts?: Array<[string, ReactNode]>;
  download?: { filename: string; url: string };
  /** Opens its PROVENANCE.md, when it has one. */
  onProvenance?: () => void;
  sections?: LibrarySection[];

  busy?: string;
  error?: string;
  rowId?: string;
  rowAttributes?: Record<string, string>;
}

export interface LibraryPageProps {
  kind: LibraryKind;
  items: LibraryItem[];
  addActions: RowActionItem[];
  pageActions?: RowActionItem[];
  onCreate: () => void;
  /** Add a refresh action, with the caller reloading its own catalog. */
  onRefresh?: () => void;
  updateAll?: LibraryAction;
  registry?: RegistryLoad | null;
  loading?: boolean;
  loadingContent?: ReactNode;
  hideEmptyPrompt?: boolean;
  reviewOnly?: boolean;
  marketLoading?: boolean;
  notices?: ReactNode;
  afterYours?: ReactNode;
  headerActions?: ReactNode;
  info?: ReactNode;
  filterLabel?: string;
  addLabel?: string;
  moreLabel?: string;
  /** Expand the group containing the requested item. */
  openRequest?: { id: string };
  onOpenIdChange?: (id: string | null) => void;
  revealId?: string;
}
