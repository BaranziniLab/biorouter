import type { ReactNode } from 'react';
import type { RegistryLoad } from '../baam/registry';
import type { RowActionItem } from '../ui/row-actions';

export type LibraryKind = 'skill' | 'extension' | 'workflow';
export type LibrarySource = 'personal' | 'installed' | 'builtin' | 'market';
export interface LibraryAction {
  label: string;
  onSelect: () => void | Promise<unknown>;
  disabled?: boolean;
  /** An action opening its own review or confirmation must release the detail dialog. */
  closeCard?: boolean;
}

export interface LibraryItem {
  /** Stable, unique within this page. Never written to storage or a URL. */
  id: string;
  /** Public BAAM identifier, shared by a marketplace listing and its installed copy. */
  registryId?: string;
  version?: string;
  source: LibrarySource;
  name: string;
  description: string;
  group?: string;
  category?: string;
  tags?: string[];
  keywords?: string[];
  prefix?: string;
  private?: boolean;
  enabled?: boolean;
  onToggle?: (enabled: boolean) => void | Promise<unknown>;
  toggleLabel?: string;
  /** Set on a marketplace listing if a matching local copy exists. */
  installed?: boolean;
  primary?: LibraryAction;
  secondary?: LibraryAction;
  /** When set, primary is the ordinary update action and also appears on the row. */
  updateVersion?: string;
  menu?: RowActionItem[];
  hint?: ReactNode;
  /** Required visible privacy, refusal or safety information. */
  notice?: ReactNode;
  /** Extra inline row metadata, e.g. privacy badge and credit. */
  badges?: ReactNode;
  summary?: ReactNode;
  details?: ReactNode;
  facts?: Array<[string, ReactNode]>;
  credit?: ReactNode;
  download?: { filename: string; url: string };
  sourceUrl?: string;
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
  marketNote?: ReactNode;
  notices?: ReactNode;
  afterYours?: ReactNode;
  headerActions?: ReactNode;
  scopeNote?: ReactNode;
  info?: ReactNode;
  filterLabel?: string;
  addLabel?: string;
  moreLabel?: string;
  /** Expand the group containing the requested item. */
  openRequest?: { id: string };
  onOpenIdChange?: (id: string | null) => void;
  revealId?: string;
}
