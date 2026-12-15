import type { RenderedHtmlLayout } from './renderedHtmlReview';

/**
 * What only the mounted panel can answer for the model: the picture of the tab in front as it is on
 * screen, and the words of an HTML page as it is drawn. Everything else about a panel is read from
 * `panelStore` (`chatGroups/panelCommands.ts`), so a chat that is not on screen answers too.
 */

export interface RenderedRead {
  path: string;
  /** The revision of the bytes the page was drawn from, checked on disk before and after. */
  revision: string;
  text: string;
  truncated: boolean;
  layout: RenderedHtmlLayout;
}

export interface PanelShot {
  /** A file, never the bytes: the channel to the daemon takes 128 KiB at most. */
  path: string;
  width: number;
  height: number;
  /** Set for an HTML file whose drawn page matched the file before and after the picture. */
  verifiedHtmlRevision?: string;
}

export interface PanelAccessor {
  /** Null: the tab in front is not an HTML file drawn as a page, or it changed meanwhile. */
  readRendered(maxChars: number): Promise<RenderedRead | null>;
  /** Null: nothing is on screen to picture, or it changed meanwhile. */
  capture(): Promise<PanelShot | null>;
  /** The person is typing in the panel or selecting an area of it: another tab stays behind. */
  busy(): boolean;
}

const accessors = new Map<string, PanelAccessor>();

/** Registers the panel this chat has on screen. Returns the function that takes it out. */
export function registerPanelAccess(sessionId: string, accessor: PanelAccessor): () => void {
  accessors.set(sessionId, accessor);
  return () => {
    // Only while this is still the one: a remount registers before the old effect is cleaned up.
    if (accessors.get(sessionId) === accessor) accessors.delete(sessionId);
  };
}

/** Null: this chat has no panel on screen in this window. */
export function panelAccessFor(sessionId: string): PanelAccessor | null {
  return accessors.get(sessionId) ?? null;
}

/** Tests only. */
export function resetPanelAccessRegistry(): void {
  accessors.clear();
}
