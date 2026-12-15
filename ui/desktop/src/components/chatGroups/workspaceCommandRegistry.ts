import type {
  CapturePanelFrame,
  ReadPanelFrame,
  ShowInPanelFrame,
} from '../artifacts/panel/panelWire';

/**
 * The daemon→ChatGroups hand-off for BR-71 workspace command frames.
 *
 * The same seam, and deliberately the same shape, as newTabRegistry /
 * closeActiveTabRegistry — for the same reason: frames arrive at the app root
 * (the workspace WebSocket lives beside ChatGroupsProvider, but a frame can
 * arrive while the user is on Settings, where no provider is mounted). A live
 * provider registers a claim; frames with no claimant are QUEUED, not dropped,
 * and the next mounting provider drains them — the workspace analogue of
 * pendingNewTab (issue #38 taught us the redirect-vs-commit race; consume-once
 * protects against StrictMode double-mounts).
 *
 * What the model asks of the side panel and of the Biorouter Browser is different: it changes no
 * tab of the chat strip and is answered from stores that live as long as the window, so the app root
 * answers it (`registerRootCommands`), with any page in front. It is never queued.
 */
export type WorkspaceCommand = {
  type: 'workspace';
  cmd:
    | 'open_tab'
    | 'activate_tab'
    | 'close_tab'
    | 'open_window'
    | 'notify'
    | 'annotate_tab'
    | 'observe'
    | 'read_panel'
    | 'capture_panel'
    | 'show_in_panel'
    // BB-10: one Biorouter Browser operation, and the daemon abandoning one.
    | 'browser'
    | 'browser_cancel';
  session_id?: string;
  placement?: 'tab' | 'split' | 'window';
  focus?: boolean;
  level?: string;
  message?: string;
  badge?: string;
  parent_session_id?: string;
  request_id?: string;
  /** The side panel's frames, as `panelWire.ts` types them. */
  tab?: string;
  want?: ReadPanelFrame['want'];
  purpose?: ReadPanelFrame['purpose'];
  have?: ReadPanelFrame['have'];
  max_chars?: number;
  rendered?: true;
  page?: CapturePanelFrame['page'];
  sheet?: CapturePanelFrame['sheet'];
  action?: ShowInPanelFrame['action'];
  target?: Extract<ShowInPanelFrame, { action: 'open' }>['target'];
  into?: string;
  at?: Extract<ShowInPanelFrame, { action: 'open' }>['at'];
  /** `browser`: the operation, its arguments, and what the daemon admitted it under. */
  op?: string;
  args?: Record<string, unknown>;
  grant?: string;
  tier?: string;
  /**
   * Every panel and browser frame: the chat's bound provider id. Main keeps the person's site
   * answers under it, so the renderer hands it to main as the frame has it (context.md 4.1).
   */
  provider?: string;
  deadline_ms?: number;
  download_dir?: string;
  /** `browser_cancel`: the request id of the operation to abandon. */
  cancel_request_id?: string;
};

/**
 * `data` carries anything richer than a sentence — a panel's text, a capture's
 * path.
 *
 * The daemon side needed no change to accept it: `apply_inbound_frame` resolves
 * the parked tool call with the **whole** frame, so extra fields have always
 * survived; the renderer simply never sent any.
 */
export type WorkspaceCommandResult = {
  ok: boolean;
  detail?: string;
  data?: Record<string, unknown>;
};

/**
 * Handlers may be async.
 *
 * They could not be before, and that was the blocker for anything involving a
 * capture: `capturePage` is inherently asynchronous, as is reading a live
 * page's text out of a separate `WebContents`.
 */
export type WorkspaceCommandHandler = (
  cmd: WorkspaceCommand
) => WorkspaceCommandResult | Promise<WorkspaceCommandResult>;

let handler: WorkspaceCommandHandler | null = null;
let rootHandler: WorkspaceCommandHandler | null = null;
let onScreen: ((sessionId: string) => boolean) | null = null;
let pending: WorkspaceCommand[] = [];

/** Frames the app root answers: what the model reads, shows and does in the side panel. */
const ROOT_COMMANDS: ReadonlySet<WorkspaceCommand['cmd']> = new Set([
  'read_panel',
  'capture_panel',
  'show_in_panel',
  'browser',
  'browser_cancel',
] as const);

/** Registers what answers the panel's and the browser's frames. Mounted once, at the app root. */
export function registerRootCommands(next: WorkspaceCommandHandler): () => void {
  rootHandler = next;
  return () => {
    if (rootHandler === next) rootHandler = null;
  };
}

/** Registers who knows which chats are on screen: the chat strip, while it is mounted. */
export function registerChatsOnScreen(ask: (sessionId: string) => boolean): () => void {
  onScreen = ask;
  return () => {
    if (onScreen === ask) onScreen = null;
  };
}

/** Whether a chat is on screen now. With another page such as Settings in front, none is. */
export function isChatOnScreen(sessionId: string): boolean {
  return onScreen?.(sessionId) ?? false;
}

export function registerWorkspaceCommands(next: WorkspaceCommandHandler): () => void {
  handler = next;
  return () => {
    if (handler === next) handler = null;
  };
}

/** A browser operation is never queued: replayed later it would act on a page nobody watched. */
export const BROWSER_CHAT_NOT_ON_SCREEN =
  "Biorouter's browser runs in this chat's side panel, and the chat is not on screen. Ask the person to open the chat.";

function notAnswering(cmd: WorkspaceCommand): WorkspaceCommandResult {
  if (cmd.cmd === 'browser' || cmd.cmd === 'browser_cancel') {
    return {
      ok: false,
      detail: BROWSER_CHAT_NOT_ON_SCREEN,
      data: { error_kind: 'chat_not_on_screen' },
    };
  }
  return {
    ok: false,
    detail: 'the side panel is not answering in this window',
    data: { open: false, tabs: [], front: null, error_kind: 'no_chat' },
  };
}

/** Apply now if who answers it is mounted; otherwise queue and report deferral. */
export function applyWorkspaceCommand(
  cmd: WorkspaceCommand
): WorkspaceCommandResult | Promise<WorkspaceCommandResult> {
  if (ROOT_COMMANDS.has(cmd.cmd)) return rootHandler ? rootHandler(cmd) : notAnswering(cmd);
  if (handler) return handler(cmd);
  pending.push(cmd);
  return { ok: false, detail: 'no chat surface mounted; queued' };
}

/** Consume-once drain, by the provider on mount. */
export function drainPendingWorkspaceCommands(): WorkspaceCommand[] {
  const drained = pending;
  pending = [];
  return drained;
}

export function hasPendingWorkspaceCommands(): boolean {
  return pending.length > 0;
}

/** Tests only — the singleton must not leak across cases. */
export function resetWorkspaceCommandRegistry(): void {
  handler = null;
  rootHandler = null;
  onScreen = null;
  pending = [];
}
