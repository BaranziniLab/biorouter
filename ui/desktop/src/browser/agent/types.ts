/**
 * The shapes that cross the Biorouter Browser's agent channel (BB-10): the daemon's `browser`
 * frame, forwarded by the renderer over preload IPC (`biorouter-browser:agent`), and main's
 * answer, which the renderer sends back as the frame's `workspace_result`.
 *
 * Kept free of Electron so the renderer, main and the Vitest suites can all import it.
 */

export type BrowserAgentOp =
  | 'open'
  | 'navigate'
  | 'tabs'
  | 'snapshot'
  | 'read'
  | 'screenshot'
  | 'scroll'
  | 'hover'
  | 'wait'
  | 'click'
  | 'fill'
  | 'type'
  | 'press'
  | 'select'
  | 'dialog'
  | 'drag';

export const BROWSER_AGENT_OPS: ReadonlySet<string> = new Set<BrowserAgentOp>([
  'open',
  'navigate',
  'tabs',
  'snapshot',
  'read',
  'screenshot',
  'scroll',
  'hover',
  'wait',
  'click',
  'fill',
  'type',
  'press',
  'select',
  'dialog',
  'drag',
]);

export type BrowserAgentGrant = 'observe' | 'act';
export type BrowserAgentTier = 'public' | 'private';

export type BrowserAgentRequest = {
  /** The daemon's request id, so a `browser_cancel` can name the operation. */
  requestId: string;
  sessionId: string;
  op: BrowserAgentOp;
  args: Record<string, unknown>;
  /** The grant the daemon admitted this call under (BB-17). */
  grant: BrowserAgentGrant;
  /** The call's sampled capability tier (BB-20), never re-read. */
  tier: BrowserAgentTier;
  deadlineMs: number;
  /** Where an agent download is saved, under the act grant only (BB-05). */
  downloadDir?: string;
  /**
   * The side panel tab the call names (`p-4`), from the frame's arguments. Absent: the chat's
   * current browser tab, else `front` (context.md 3.6).
   */
  tab?: string;
  /** The tab in front of the chat's panel as the window sees it; null while the panel is closed. */
  front: string | null;
  /** Whether the chat is on screen in this window: acting needs it, looking does not (context.md 4.5). */
  onScreen: boolean;
  /**
   * The chat's bound provider, from the daemon's frame as `tier` is. Main keeps the person's site
   * answers per chat and provider (context.md 4.1).
   */
  provider: string;
};

export type BrowserAgentTabInfo = {
  /** The side panel's own tab id, `p-4`. */
  tab: string;
  title: string;
  url: string;
  active: boolean;
  opened_by: 'agent' | 'person';
  /**
   * Why the model may not use it (context.md 4.1): then `title` is empty and `url` the host only
   * (empty for a hidden or local page, `application <id>` for an application).
   */
  closed?: 'hidden' | 'ask' | 'declined' | 'local';
};

export type BrowserAgentDownload = {
  state: 'completed' | 'cancelled' | 'interrupted' | 'progressing';
  filename: string;
  bytes: number;
  mime: string;
  origin: string;
  path?: string;
  reason?: string;
};

export type BrowserAgentResult = {
  ok: boolean;
  detail: string;
  data?: {
    tab?: string;
    /** Who opened that tab: the daemon shortens the address of one that is not the agent's. */
    opened_by?: 'agent' | 'person';
    url?: string;
    title?: string;
    navigated?: boolean;
    refs_invalidated?: boolean;
    opened_tabs?: Array<{ tab: string; url: string }>;
    dialog?: { type: string; message: string; default_prompt?: string } | null;
    download?: BrowserAgentDownload | null;
    snapshot?: string;
    content?: string;
    truncated?: boolean;
    screenshot_path?: string;
    tabs?: BrowserAgentTabInfo[];
    person_interacted?: boolean;
    /**
     * An operation admitted under observe that needs the act grant (a click on anything but a
     * plain link to the page's own origin, an open, a back, forward or reload): nothing happened.
     */
    needs_act_grant?: boolean;
    /** How `open` ended (L1): the page loaded, the network policy refused it, or it failed. */
    load?: 'loaded' | 'blocked' | 'failed';
    /**
     * The file a copy was made from (context.md 4.7): the daemon runs its guards on it before it
     * returns anything.
     */
    source_path?: string;
    error_kind?: string;
  };
};

/**
 * Main tells the chat's panel to bring a tab forward before the agent acts in it (BB-15,
 * context.md 4.5): a new agent tab, or a tab already in the panel, which `tab` names. The panel
 * never moves the keyboard focus for it.
 */
export type BrowserAgentShowTab = {
  sessionId: string;
  viewId: string;
  url: string;
  title: string;
  /** The panel tab whose current place this page is, once bound (`p-4`). */
  tab?: string | null;
};

/** Main reports that an agent operation started or ended on a tab, for the bar and outline. */
export type BrowserAgentActivity = {
  sessionId: string;
  viewId: string;
  active: boolean;
};
