import type { RenderedHtmlLayout } from '../renderedHtmlReview';

/**
 * The side panel's messages between the daemon and the window, over `/ui/workspace`. The daemon
 * sends a frame with a `request_id`; the window answers once with a `PanelReply`. The names are the
 * wire's, so they are the daemon's snake case.
 */

/** Common to every panel frame the daemon sends. */
export type PanelFrameBase = {
  type: 'workspace';
  session_id: string;
  request_id: string;
  tier: 'private' | 'public';
  /**
   * The chat's bound provider id: main keeps the person's site answers per provider, so a move to
   * another provider asks again.
   */
  provider: string;
  deadline_ms: number;
};

export type ReadPanelFrame = PanelFrameBase & {
  cmd: 'read_panel';
  /** Absent: the tab in front. */
  tab?: string;
  /** `list` sends no content. Default `text`. */
  want: 'list' | 'text';
  max_chars?: number;
  rendered?: true;
  purpose: 'turn' | 'tool';
  /** What the daemon already holds: an unchanged revision is answered without its content. */
  have?: { tab: string; revision: string };
};

export type CapturePanelFrame = PanelFrameBase & {
  cmd: 'capture_panel';
  /** Absent: the tab in front. */
  tab?: string;
  /** A PDF page, a slide or a sheet; absent: where the person is. */
  page?: number;
  sheet?: string;
};

/** A place inside a tab. `page`: a PDF page or a slide, from 1. `zoom`: 1 is 100%. */
export type PanelSpot = { line?: number; page?: number; sheet?: string; zoom?: number | 'fit' };

export type ShowInPanelFrame = PanelFrameBase & { cmd: 'show_in_panel' } & (
    | {
        action: 'open';
        target: { type: 'path'; path: string; folder: boolean } | { type: 'artifact'; id: string };
        /** An empty tab, or one the agent opened. */
        into?: string;
        at?: PanelSpot;
      }
    | { action: 'show'; tab: string; at?: PanelSpot }
    | { action: 'close' | 'reload'; tab: string }
  );

export type PanelTabWire =
  /** Hidden from the agent: nothing else is sent. */
  | { tab: string; kind: 'hidden' }
  | {
      tab: string;
      kind:
        | 'start'
        | 'file'
        | 'image'
        | 'folder'
        | 'website'
        | 'app'
        | 'figure'
        | 'report'
        | 'decisions';
      /** At most 256 characters, raw. */
      title: string;
      /** Absolute, raw. */
      path?: string;
      /** Absolute; only while the tree is shown. */
      tree_root?: string;
      /** Latched when the person sent their last message. */
      page?: number;
      sheet?: string;
      /** A website: main's current address, raw; the daemon reduces it. Never for an app. */
      url?: string;
      /** The figure id (`fig-…`) or the application id, without the store's key prefix. */
      artifact?: string;
      opened_by: 'person' | 'agent';
      /** A website or application this model may not read: main's answer. */
      closed?: 'ask' | 'declined' | 'local';
      unsaved?: true;
      missing?: true;
    };

export type PanelErrorKind =
  | 'closed'
  | 'unknown_tab'
  | 'unknown_artifact'
  | 'not_text'
  | 'loading'
  | 'hidden'
  | 'not_allowed'
  | 'declined'
  | 'local_page'
  | 'front_only'
  | 'person_tab'
  | 'unsaved'
  | 'unavailable'
  | 'page_gone'
  | 'changed'
  | 'no_capture'
  | 'no_chat';

export type PanelReply = {
  ok: boolean;
  detail: string;
  open: boolean;
  /** Every tab in the strip's order, at most 64. */
  tabs: PanelTabWire[];
  front: string | null;
  /** At most 400 characters. */
  selection?: { tab: string; text: string };
  /** Which tab the content fields below describe. */
  tab?: string;

  // The content fields keep the names the HTML receipt already reads.
  panel?: { kind: string; title: string; locator?: string; sourceRevision?: string };
  content?: string;
  content_trust?: 'local' | 'untrusted_external';
  security_note?: string | null;
  locator?: string | null;
  source_revision?: string | null;
  truncated?: boolean;
  total_chars?: number;
  layout?: RenderedHtmlLayout;
  rendered?: true;
  /** `have` matched, so no content was sent. */
  unchanged?: true;
  screenshot_path?: string;
  verified_html_revision?: string;

  // `show_in_panel` only.
  fronted?: boolean;
  already_open?: boolean;
  error_kind?: PanelErrorKind;
};
