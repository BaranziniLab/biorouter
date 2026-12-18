import type { DecisionHistoryFilter } from '../../../utils/sessionDecisions';
import type { PanelSpot } from './panelWire';

/**
 * The side panel's shared types: what one chat's panel holds. Plain, read-only data, so a change
 * replaces a chat's record and no other. The store that holds them is `panelStore.ts`.
 */

/** Whose panel it is. */
export type PanelKey =
  /** A saved chat, by session id. Subagent chats included. */
  | `chat:${string}`
  /** A chat before its first message: the chat tab's id, or `tab:home` for Home. */
  | `tab:${string}`
  /** A replay: `view:history:<id>`, `view:shared:<token>`, `view:skills`. Never saved. */
  | `view:${string}`;

/** Something a tab can show. */
export type PanelPlace =
  | { kind: 'start' }
  /** A file OR a folder: the read says which. */
  | {
      kind: 'file';
      path: string;
      line?: number;
      /** The answer only mentioned it, so an error reads as such (`artifactFileErrors.ts`). Never saved. */
      mentionedOnly?: true;
    }
  | {
      kind: 'web';
      url: string;
      origin: 'person' | 'agent' | 'link';
      /**
       * Main's own page, set ONLY by `web/pageEvents.ts`. Never saved, and never copied from a
       * transcript.
       */
      viewId?: string;
    }
  /** Named by `artifactKey(source)`: `fig:`, `call:`, `view:`. The body is found by key and never kept here. */
  | { kind: 'artifact'; key: string }
  | { kind: 'decisions'; sessionId: string; filter: DecisionHistoryFilter };

/** One step of a tab's history. */
export interface PanelEntry {
  /** `e-<n>`: keys the content layer, the loaded content and the page. */
  readonly id: string;
  readonly place: PanelPlace;
  /** The file's name, the page's title, the artifact's title, or `New tab`. */
  readonly title: string;
  /** A second click on the same link or line raises it, and is acted on once. */
  readonly openedAt: number;
}

/** The file tree beside a tab's content. */
export interface PanelTree {
  /** `null` follows the kind: open for a folder, folded for a file. */
  readonly open: boolean | null;
  /** The folder it lists. */
  readonly root: string | null;
  /** 180 to 420, default 220. */
  readonly width: number;
  /** Absolute folders, at most 200. */
  readonly expanded: readonly string[];
}

export interface PanelTab {
  /** `p-<n>`: unique in the window, kept across a reload, and shown to the model. */
  readonly id: string;
  /** At most 50. */
  readonly entries: readonly PanelEntry[];
  readonly index: number;
  readonly tree: PanelTree;
  /**
   * `agent` until the person navigates the tab, types in it or opens a file in it. After a reload
   * every tab is the person's.
   */
  readonly openedBy: 'person' | 'agent';
  /** Hidden from the agent by the person. Kept when the tab goes elsewhere, and saved. */
  readonly hidden: boolean;
}

/** One chat's panel. */
export interface ChatPanel {
  readonly key: PanelKey;
  readonly open: boolean;
  readonly tabs: readonly PanelTab[];
  readonly activeTabId: string | null;
  /** A dragged side width; `null` is automatic (yieldLadder `previewSideWidth`). */
  readonly width: number | null;
  readonly stackRatio: number | null;
  /** The stacked sheet only. */
  readonly folded: boolean;
  /** Up by one at each change: what the model-facing block compares. */
  readonly revision: number;
}

/** How an entry was last looked at. Kept apart from `ChatPanel`: writing it notifies nobody. Read once when a viewer mounts. */
export interface EntryView {
  mode?: 'preview' | 'raw';
  scroll?: { top: number; left: number };
  /** One-based; PDF and PPTX. */
  page?: number;
  sheet?: string;
  zoom?: number | 'fit';
}

/** What the last read of an entry said. In memory only; writing it notifies nobody. */
export interface EntryFacts {
  format?: string;
  folder?: boolean;
  missing?: boolean;
  unsaved?: boolean;
}

/** Words the person selected in a tab, with what the tab showed when they did. */
export interface PanelSelection {
  tabId: string;
  text: string;
  /** Left out, the place the tab shows at the send. */
  entryId?: string;
  /** A website: its address when it was asked what is selected in it. */
  url?: string;
}

/** A panel as the model-facing side reads it. */
export interface PanelSnapshot {
  open: boolean;
  revision: number;
  activeTabId: string | null;
  /**
   * Latched when the person sends a message; at most 400 characters. Null once its tab shows
   * another place: the words were never of that one. `url` is the website they were selected in.
   */
  selection: { tabId: string; text: string; url?: string } | null;
  tabs: {
    id: string;
    kind: 'start' | 'file' | 'folder' | 'website' | 'app' | 'artifact' | 'decisions';
    /** Raw; the daemon sanitises it. */
    title: string;
    /** A file or folder: absolute, raw. */
    path?: string;
    /** A website: main's current address (`pageHost.state`), else the place's. Raw; the daemon reduces it. */
    url?: string;
    /** An artifact or an application. */
    artifactKey?: string;
    /** A website or an application, while a page exists. */
    viewId?: string;
    /** `EntryFacts.format`: the preview's kind, or the document's format. */
    format?: string;
    /** Set while the tree is shown: the file was picked in this folder. */
    treeRoot?: string;
    /** As latched at the last send, so reading on sends nothing again. */
    page?: number;
    sheet?: string;
    openedBy: 'person' | 'agent';
    /** Then the model is sent the id and nothing else. */
    hidden?: true;
    unsaved?: true;
    missing?: true;
  }[];
}

/** How `openPlace` opens a place. */
export interface OpenPlaceHow {
  /** Always a new tab. */
  newTab?: boolean;
  /** Fill this tab: an empty one, or one the agent opened. */
  into?: string;
  /** The tab opens behind the one in front. */
  background?: boolean;
  /** `agent`: the model asked. */
  by?: 'person' | 'agent';
  /** A tab a hidden page opened. */
  hidden?: boolean;
}

/** The per-window panel store (`panelStore.ts`). All synchronous; every write is a no-op on an unknown id. */
export interface PanelStore {
  /** An empty record, never undefined. */
  get(key: PanelKey): ChatPanel;
  subscribe(key: PanelKey, listener: () => void): () => void;
  /** Adopts `tab:` to `chat:` the first time a tab has a session id. */
  keyFor(sessionId: string | undefined, tabId: string | undefined): PanelKey;
  /** Home, before it leaves for the chat it started. */
  adopt(from: PanelKey, sessionId: string): void;
  /** `pageHost` binds its pages to the chat. */
  onMoved(listener: (from: PanelKey, to: PanelKey) => void): () => void;
  /** A mounted panel host; returns detach. */
  attach(key: PanelKey, info: { createdAt?: string; workingDir?: string }): () => void;

  /** Opens the panel. */
  openPlace(
    key: PanelKey,
    place: PanelPlace,
    title: string,
    how?: OpenPlaceHow
  ): { tabId: string; alreadyOpen: boolean };
  /** Line, page, sheet, zoom: writes `EntryView` and raises `openedAt`; the viewer moves there. */
  goTo(key: PanelKey, tabId: string, at: PanelSpot): void;
  /** Hide from the agent. */
  setHidden(key: PanelKey, tabId: string, hidden: boolean): void;
  /** Same tab; joins its history. */
  navigate(key: PanelKey, tabId: string, place: PanelPlace, title: string): void;
  /** A double-click: the entry just pushed out of this tab goes to a new tab beside it. */
  liftToNewTab(key: PanelKey, tabId: string): void;
  back(key: PanelKey, tabId: string): void;
  forward(key: PanelKey, tabId: string): void;
  activate(key: PanelKey, tabId: string): void;
  closeTab(key: PanelKey, tabId: string): void;
  reorder(key: PanelKey, fromId: string, toId: string): void;
  /** Shows the tabs, or adds a start tab when there are none. */
  openPanel(key: PanelKey): void;
  /** `open: false`. The tabs stay. */
  closePanel(key: PanelKey): void;
  /** At the END of a drag. */
  resize(
    key: PanelKey,
    size: { width?: number | null; stackRatio?: number | null; folded?: boolean }
  ): void;
  setTree(key: PanelKey, tabId: string, patch: Partial<PanelTree>): void;

  view(entryId: string): EntryView;
  /** Silent; saved with the debounce. */
  noteView(entryId: string, patch: EntryView): void;
  /** Silent; never saved. */
  noteFacts(entryId: string, patch: EntryFacts): void;
  /** The person sent a message. */
  latchForSend(key: PanelKey, selection: PanelSelection | null): void;

  /** The chat was deleted. */
  forgetChat(sessionId: string): void;
  /** Chats with a tab open in this window. */
  retainOpenChats(sessionIds: Iterable<string>, tabIds: Iterable<string>): void;
  snapshot(key: PanelKey): PanelSnapshot;
}
