import type { BrowserWindow, WebContents } from 'electron';
import log from 'electron-log';
import { errorKind } from '../../utils/logText';
import {
  agentBrowserTab,
  agentBrowserTabByPanelId,
  agentBrowserTabLoad,
  agentBrowserTabs,
  agentFrameClosed,
  agentMayUse,
  beginAgentInput,
  closeAgentBrowserTab,
  controlAgentBrowserTab,
  createAgentBrowserTab,
  endAgentInput,
  navigateAgentBrowserTab,
  onPageClosedToAgent,
  panelPageRevision,
  panelPageSize,
  reportAgentActivity,
  setAgentDownloadRoute,
  settleWindowDictationBeforeAgentFocus,
  showAgentBrowserTab,
  siteAnswersHeard,
  type AgentDownloadReport,
  type AgentTabInfo,
  type AgentUse,
} from '../../utils/embeddedBrowser';
import { guardedPicture } from './pictureGuard';
import { COPY_NOTE, STALE_COPY, panelBench, type PanelCopy } from '../../utils/panelBench';
import {
  CONTAINS_FUNCTION,
  DESCRIBE_COVER_FUNCTION,
  DESCRIBE_TARGET_FUNCTION,
  ELEMENT_FACTS_FUNCTION,
  LOCATE_FUNCTION,
  NAMING,
  PAGE_SHOWS_FUNCTION,
  SET_VALUE_INPUT_TYPES,
  STABLE_BOX_FUNCTION,
  UNFILLABLE_INPUT_TYPES,
  boxOfQuads,
  checkElement,
  clickPoint,
  dropPointIn,
  isPlainLinkClick,
  isStable,
  type Box,
  type ElementFacts,
} from './actionability';
import { TabCdp, type CdpEvent, type IsolatedWorld } from './cdp';
import { fieldsInClosedRoots, type ClosedField } from './closedRoots';
import { onlyMoves, parseChord, strokeForCharacter, type KeyStroke } from './keys';
import {
  AGENT_WORLD,
  CHECK_PROTECTED_FUNCTION,
  HIDE_PROTECTED_FUNCTION,
  MARK_PROTECTED_FUNCTION,
  PROTECTED_FIELD_WORLD,
  PROTECTED_WORDS,
  WATCH_INSERT_FUNCTION,
  WATCH_PROTECTED_FIELDS,
  protectedWordRule,
  type ProtectedField,
} from './protectedField';
import { protectedRefusal, type FieldAnswer, type ProtectedAct } from './protectedRefusal';
import { READ_AS_MARKDOWN_FUNCTION } from './readPage';
import { RefStore, fallbackMatch, type RefTarget } from './refs';
import { buildSnapshot, type AXNode, type DomFacts, type SnapshotFrame } from './snapshot';
import { performDrag, type Point } from './drag';
import {
  CONTEXT_MAX,
  DRAG_CURSORS,
  TEXT_MAX,
  markDragAffordances,
  type DragDomNode,
} from './dragAffordance';
import {
  BROWSER_AGENT_OPS,
  type BrowserAgentRequest,
  type BrowserAgentResult,
  type BrowserAgentTabInfo,
} from './types';

/**
 * The Biorouter Browser's agent driver (BB-11 to BB-15, context.md 4): what main does with one
 * `browser` operation the daemon sent through the chat's window.
 *
 * - **The chat's panel pages, under one rule.** Every page of the chat's panel counts: the
 *   person's, the agent's and applications. `agentMayUse` (embeddedBrowser.ts) decides each use,
 *   before the operation and again before its result is handed back. Tabs are named by the
 *   panel's own ids (`p-4`).
 * - **Looking moves nothing; acting is seen.** A snapshot, a read, a picture, a wait or a tab
 *   switch works on a page behind another tab without bringing it forward. An acting operation
 *   needs the chat on screen and first brings its tab forward, without keyboard focus; if the
 *   panel cannot show it within 2.5 s the operation fails with a reason the model can retry on.
 * - **One operation at a time per tab**, in a queue; the person's own input is never blocked.
 * - **Checked actions** (BB-13): references resolve through the stored `backendNodeId`, the
 *   target is scrolled into view, must be visible, enabled, stable and not covered, and is
 *   flashed with the inspector overlay before the input is dispatched.
 * - **Protected fields** (BB-13): one rule (`protectedField.ts`) decides which fields only the
 *   person fills. Every step that could put a value in one, change it or show it asks the rule
 *   first, again just before each piece of input, and a rule that cannot be asked counts as yes.
 * - **Never the operating system focus.** Input goes through CDP into this web contents only;
 *   no operation focuses the view, moves the system cursor or raises the window.
 */

export type DriverDeps = {
  /** Write a PNG where the daemon will read it (the app's pasted image temp folder). */
  writeScreenshot: (png: Buffer) => Promise<string>;
  /** Make a PNG smaller (Electron's nativeImage in main). */
  resizePng?: (png: Buffer, maxWidth: number, maxHeight: number) => Buffer;
};

type PendingDialog = { type: string; message: string; defaultPrompt: string; sessionId?: string };

type TabState = {
  cdp: TabCdp;
  refs: RefStore;
  dialog: PendingDialog | null;
  dialogWaiters: Set<() => void>;
  mainNavigations: number;
  queue: Promise<unknown>;
  download: AgentDownloadReport | null;
  stopListening: () => void;
  /** Each child frame's address as last seen, so a reference into it is judged by its site. */
  frameUrls: Map<string, string>;
  /** The sessions whose memory of password fields, from before the attach, was taken over. */
  carried: Set<string | undefined>;
  /** The field the agent wrote in last, until something else takes the focus. */
  edited: { frameKey: string; backendNodeId: number } | null;
};

const tabStates = new WeakMap<WebContents, TabState>();
/** `${window id}:${session}` -> the view id of the chat's current agent tab. */
const currentTabs = new Map<string, string>();
const inFlight = new Map<
  string,
  { controller: AbortController; contents: WebContents | null; target: WebContents | null }
>();

/** Hiding a page, or a "no" for its site, stops what the agent runs in it (context.md 4.3). */
onPageClosedToAgent((contents) => {
  for (const running of inFlight.values()) {
    if (running.target === contents) running.controller.abort(new Error('closed'));
  }
});

/** Operations that look: they work on a page behind another tab and never bring it forward. */
const LOOKING_OPERATIONS = new Set(['snapshot', 'read', 'screenshot', 'wait', 'tabs']);

/** On the person's tabs everything that moves the page is an act (context.md 4.5). */
const PERSON_TAB_ACTS = new Set([
  'scroll',
  'hover',
  'click',
  'fill',
  'type',
  'press',
  'select',
  'dialog',
  'drag',
]);

const APPROVAL_REFUSAL = "Only the person answers what this application's own agent asks.";
const APP_PUBLIC_MODEL_REFUSAL =
  "This application's agent runs on a public model, so this private chat cannot work in it.";
const NOT_ON_SCREEN =
  "Biorouter's browser runs in this chat's side panel, and the chat is not on screen. Ask the person to open the chat.";

/** The model's sentence for a page the rule closed (context.md 3.4). */
function closedSentence(use: Exclude<AgentUse, 'yes'>, tab: string, app: boolean): string {
  switch (use) {
    case 'hidden':
      return `The person hid ${tab} from you. Go on without it.`;
    case 'ask':
      return "The person has not allowed this site for this chat's model yet. They can press Allow above the page.";
    case 'declined':
      return "The person chose not to let this chat's model read this site. Go on without it.";
    case 'local':
      return app
        ? "This application works with a private model, which this chat's model cannot read."
        : 'This page is on this computer or the local network, which a model outside the institution cannot read.';
    case 'gone':
      return 'That page is no longer loaded. Ask the person to open it again.';
  }
}

function tabName(info: AgentTabInfo): string {
  return info.tab ?? 'this tab';
}

/**
 * An application's address, port and token are never shown (context.md 4.6): every string of a
 * result that names its origin, with any path after it, reads `application <id>` instead.
 */
function redactApplication<T>(value: T, origin: string, appId: string): T {
  const host = origin.replace(/^https?:\/\//, '');
  const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const pattern = new RegExp(`(?:${escape(origin)}|${escape(host)})[^\\s)\\]"'<>]*`, 'g');
  const visit = (item: unknown): unknown => {
    if (typeof item === 'string') return item.replace(pattern, `application ${appId}`);
    if (Array.isArray(item)) return item.map(visit);
    if (item && typeof item === 'object') {
      return Object.fromEntries(Object.entries(item).map(([key, inner]) => [key, visit(inner)]));
    }
    return item;
  };
  return visit(value) as T;
}

const SHOW_WAIT_MS = 2_500;
const HIGHLIGHT_MS = 300;
const SETTLE_START_MS = 500;
const SNAPSHOT_BYTES_MAX = 96 * 1024;
const VIEWPORT_LONG_SIDE = 1_568;
const FULL_PAGE_MAX_CSS_HEIGHT = 8_000;
/** Leaving a field lets the page check it: a form's own check often runs a moment after. */
const LEAVE_FIELD_MS = 100;

class OpFailure extends Error {
  constructor(
    message: string,
    readonly extra: BrowserAgentResult['data'] = {}
  ) {
    super(message);
  }
}

function sessionKey(window: BrowserWindow, sessionId: string): string {
  return `${window.webContents.id}:${sessionId}`;
}

function delay(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) {
      reject(abortError(signal));
      return;
    }
    const timer = setTimeout(() => {
      signal.removeEventListener('abort', onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      clearTimeout(timer);
      reject(abortError(signal));
    };
    signal.addEventListener('abort', onAbort, { once: true });
  });
}

function abortError(signal: AbortSignal): Error {
  const reason = signal.reason;
  return reason instanceof Error ? reason : new Error(String(reason ?? 'cancelled'));
}

function raceAbort<T>(promise: Promise<T>, signal: AbortSignal): Promise<T> {
  if (signal.aborted) return Promise.reject(abortError(signal));
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(abortError(signal));
    signal.addEventListener('abort', onAbort, { once: true });
    promise.then(
      (value) => {
        signal.removeEventListener('abort', onAbort);
        resolve(value);
      },
      (error) => {
        signal.removeEventListener('abort', onAbort);
        reject(error);
      }
    );
  });
}

function hostOf(url: string): string {
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
}

/** Cut text to `maxChars` characters and to what the socket's 128 KiB frame cap leaves room for. */
function fitText(text: string, maxChars: number): { text: string; cut: boolean } {
  let out = text.length > maxChars ? text.slice(0, maxChars) : text;
  let cut = out.length < text.length;
  while (Buffer.byteLength(out, 'utf8') > SNAPSHOT_BYTES_MAX) {
    out = out.slice(0, Math.floor(out.length * 0.9));
    cut = true;
  }
  return { text: out, cut };
}

function stateFor(contents: WebContents): TabState {
  let state = tabStates.get(contents);
  if (state) return state;
  const cdp = new TabCdp(contents, { source: WATCH_PROTECTED_FIELDS, worldName: AGENT_WORLD });
  const refs = new RefStore();
  const created: TabState = {
    cdp,
    refs,
    dialog: null,
    dialogWaiters: new Set(),
    mainNavigations: 0,
    queue: Promise.resolve(),
    download: null,
    stopListening: () => undefined,
    frameUrls: new Map(),
    carried: new Set(),
    edited: null,
  };
  created.stopListening = cdp.on((event: CdpEvent) => onCdpEvent(created, contents, event));
  contents.once('destroyed', () => {
    created.stopListening();
    cdp.detach();
    refs.invalidateAll('', 'discarded');
  });
  tabStates.set(contents, created);
  state = created;
  return state;
}

function onCdpEvent(state: TabState, contents: WebContents, event: CdpEvent): void {
  if (event.method === 'Page.frameNavigated') {
    const frame = event.params.frame as { id: string; parentId?: string; url?: string } | undefined;
    if (!frame) return;
    const url = contents.isDestroyed() ? '' : contents.getURL();
    if (!frame.parentId && !event.sessionId) {
      state.mainNavigations += 1;
      state.edited = null;
      state.refs.invalidateAll(url);
    } else {
      state.refs.invalidateFrame(frame.id, url);
      if (typeof frame.url === 'string') state.frameUrls.set(frame.id, frame.url);
    }
  } else if (event.method === 'Page.javascriptDialogOpening') {
    state.dialog = {
      type: String(event.params.type ?? 'alert'),
      message: String(event.params.message ?? '').slice(0, 2_000),
      defaultPrompt: String(event.params.defaultPrompt ?? '').slice(0, 2_000),
      sessionId: event.sessionId,
    };
    for (const wake of state.dialogWaiters) wake();
  } else if (event.method === 'Page.javascriptDialogClosed') {
    state.dialog = null;
  }
}

/**
 * Take control of the tab, and take over what is remembered of its password fields. The panel
 * watches a page's password inputs from the moment it is ready, long before an agent looks at it
 * (`embeddedBrowser.ts`), in an isolated world of its own, and this driver did in the world it
 * had before developer tools took the debugger away. Those elements are marked in the world the
 * driver asks the rule in now. Elements only: their values are never read.
 */
async function attachTab(state: TabState): Promise<void> {
  if (!state.cdp.isAttached) state.carried.clear();
  await state.cdp.attach();
  await carryAll(state, undefined);
}

/** The same for one session: the page's own, or that of a frame of another site. */
async function carryAll(state: TabState, sessionId: string | undefined): Promise<void> {
  const { cdp, carried } = state;
  if (carried.has(sessionId)) return;
  // A frame's worlds are reported before this answers.
  if (sessionId) await cdp.send('Runtime.enable', {}, sessionId);
  for (const [key, world] of [...cdp.isolatedWorlds]) {
    if (world.sessionId !== sessionId) continue;
    try {
      await carryRemembered(state, world);
    } catch (error) {
      // A document that went away took its fields with it. Anything else is not known.
      if (cdp.isolatedWorlds.has(key)) throw error;
    }
  }
  carried.add(sessionId);
}

async function carryRemembered(state: TabState, world: IsolatedWorld): Promise<void> {
  const { cdp } = state;
  const { contextId, sessionId, frameId } = world;
  const found = await cdp.send<{ result: { objectId?: string } }>(
    'Runtime.evaluate',
    {
      expression: `(() => {
        const known = globalThis[Symbol.for('biorouter.protectedFields')];
        const fields = known && known.document === document ? known.api.remembered() : [];
        return fields.length > 0 ? fields : null;
      })()`,
      contextId,
      returnByValue: false,
    },
    sessionId
  );
  if (!found.result.objectId) return;
  const agent = await cdp.send<{ executionContextId: number }>(
    'Page.createIsolatedWorld',
    { frameId, worldName: AGENT_WORLD, grantUniveralAccess: false },
    sessionId
  );
  if (agent.executionContextId === contextId) return;
  for (const objectId of await itemsOf(cdp, found.result.objectId, sessionId)) {
    const { node } = await cdp.send<{ node: { backendNodeId: number } }>(
      'DOM.describeNode',
      { objectId },
      sessionId
    );
    const resolved = await cdp.send<{ object: { objectId?: string } }>(
      'DOM.resolveNode',
      { backendNodeId: node.backendNodeId, executionContextId: agent.executionContextId },
      sessionId
    );
    await cdp.send(
      'Runtime.callFunctionOn',
      {
        objectId: resolved.object.objectId,
        functionDeclaration: MARK_PROTECTED_FUNCTION,
        returnByValue: true,
      },
      sessionId
    );
  }
}

/** The object id of each item of an array in the page. */
async function itemsOf(
  cdp: TabCdp,
  objectId: string,
  sessionId: string | undefined
): Promise<string[]> {
  const { result } = await cdp.send<{
    result: Array<{ name: string; value?: { objectId?: string } }>;
  }>('Runtime.getProperties', { objectId, ownProperties: true }, sessionId);
  return result
    .filter((entry) => /^\d+$/.test(entry.name) && entry.value?.objectId)
    .map((entry) => entry.value!.objectId!);
}

/** Tests only: forget every chat's current tab. */
export function resetAgentDriverForTests(): void {
  currentTabs.clear();
  inFlight.clear();
}

/** Stop an operation the daemon no longer waits for (a cancel or its own timeout). */
export function cancelAgentBrowserOperation(requestId: string): boolean {
  const running = inFlight.get(requestId);
  if (!running) return false;
  running.controller.abort(new Error('cancelled'));
  if (running.contents && !running.contents.isDestroyed() && running.contents.isLoading()) {
    running.contents.stop();
  }
  return true;
}

async function waitShown(
  window: BrowserWindow,
  viewId: string,
  signal: AbortSignal
): Promise<AgentTabInfo> {
  let info = agentBrowserTab(window, viewId);
  if (!info) throw new OpFailure('The browser tab was closed. Use browser_open to open a page.');
  // Shown, and bound to its panel tab, so the rule can name it (context.md 4.1).
  if (info.visible && info.tab) return info;
  await raceAbort(settleWindowDictationBeforeAgentFocus(window), signal);
  showAgentBrowserTab(window, viewId);
  const until = Date.now() + SHOW_WAIT_MS;
  while (Date.now() < until) {
    await delay(50, signal);
    info = agentBrowserTab(window, viewId);
    if (!info) throw new OpFailure('The browser tab was closed. Use browser_open to open a page.');
    if (info.visible && info.tab) return info;
  }
  throw new OpFailure(
    "The browser panel is not visible right now (it is closed, or a menu or dialog covers it). Try again in a moment; if it keeps failing, ask the person to show the chat's side panel.",
    { error_kind: 'not_visible' }
  );
}

/**
 * The main document's ready state through CDP. Not `executeJavaScript`, which waits for a load
 * in progress to finish, exactly when this is asked.
 */
async function readyState(state: TabState): Promise<string> {
  const result = await state.cdp
    .send<{ result: { value?: string } }>('Runtime.evaluate', {
      expression: 'document.readyState',
      returnByValue: true,
    })
    .catch(() => ({ result: { value: 'loading' } }));
  return result.result.value ?? 'loading';
}

/** Wait for a main frame load to start (up to `startMs`) and then to settle. */
async function settleNavigation(
  contents: WebContents,
  state: TabState,
  before: number,
  startMs: number,
  untilMs: number,
  signal: AbortSignal
): Promise<boolean> {
  const startBy = Date.now() + startMs;
  while (Date.now() < startBy && state.mainNavigations === before && !contents.isLoading()) {
    await delay(50, signal);
  }
  if (state.mainNavigations === before && !contents.isLoading()) return false;
  while (Date.now() < untilMs && contents.isLoading() && !state.dialog) {
    // DOMContentLoaded is enough: a page whose last image never arrives is still usable.
    const ready = await readyState(state);
    if (ready !== 'loading' && state.mainNavigations !== before) break;
    await delay(100, signal);
  }
  return state.mainNavigations !== before;
}

type Context = {
  window: BrowserWindow;
  request: BrowserAgentRequest;
  contents: WebContents;
  info: AgentTabInfo;
  state: TabState;
  signal: AbortSignal;
  deadline: number;
  /** When the operation started: input the person made after it is reported. */
  startedAt: number;
  deps: DriverDeps;
  /** Isolated worlds made during this operation, per frame key. */
  worlds: Map<string, number>;
  /** The private copy this operation works in, for a figure, report, sheet or HTML file (4.7). */
  copy: PanelCopy | null;
};

type Resolved = {
  target: RefTarget;
  sessionId: string | undefined;
  objectId: string;
  /** Offset of the frame's viewport inside the main viewport (out-of-process frames only). */
  offset: { x: number; y: number };
  label: string;
};

function describeTarget(target: RefTarget): string {
  return target.name ? `[${target.role}] "${target.name}"` : `[${target.role}] ${target.ref}`;
}

async function mainFrameId(ctx: Context, sessionId?: string): Promise<string> {
  const tree = await ctx.state.cdp.send<{ frameTree: { frame: { id: string } } }>(
    'Page.getFrameTree',
    {},
    sessionId
  );
  return tree.frameTree.frame.id;
}

/** An isolated world in the frame: a page cannot replace the DOM methods run there. */
async function worldFor(ctx: Context, frameKey: string): Promise<number> {
  const cached = ctx.worlds.get(frameKey);
  if (cached !== undefined) return cached;
  const sessionId = sessionForFrame(ctx, frameKey);
  if (sessionId) await carryAll(ctx.state, sessionId);
  const frameId = frameKey === 'main' || sessionId ? await mainFrameId(ctx, sessionId) : frameKey;
  const world = await ctx.state.cdp.send<{ executionContextId: number }>(
    'Page.createIsolatedWorld',
    { frameId, worldName: AGENT_WORLD, grantUniveralAccess: false },
    sessionId
  );
  ctx.worlds.set(frameKey, world.executionContextId);
  return world.executionContextId;
}

function sessionForFrame(ctx: Context, frameKey: string): string | undefined {
  if (frameKey === 'main') return undefined;
  return ctx.state.cdp.frameSessions.get(frameKey);
}

async function frameOffset(ctx: Context, frameKey: string): Promise<{ x: number; y: number }> {
  const sessionId = sessionForFrame(ctx, frameKey);
  if (!sessionId) return { x: 0, y: 0 };
  const owner = await ctx.state.cdp.send<{ backendNodeId: number }>('DOM.getFrameOwner', {
    frameId: frameKey,
  });
  const box = await ctx.state.cdp.send<{ model: { content: number[] } }>('DOM.getBoxModel', {
    backendNodeId: owner.backendNodeId,
  });
  return { x: box.model.content[0], y: box.model.content[1] };
}

async function callOn<T>(
  ctx: Context,
  objectId: string,
  sessionId: string | undefined,
  functionDeclaration: string,
  args: unknown[] = [],
  awaitPromise = false
): Promise<T> {
  const result = await ctx.state.cdp.send<{
    result: { value?: T };
    exceptionDetails?: { text?: string };
  }>(
    'Runtime.callFunctionOn',
    {
      functionDeclaration,
      objectId,
      arguments: args.map((value) =>
        typeof value === 'object' && value && 'objectId' in (value as object) ? value : { value }
      ),
      returnByValue: true,
      awaitPromise,
    },
    sessionId
  );
  if (result.exceptionDetails) {
    throw new OpFailure(
      `The page refused the action (${result.exceptionDetails.text ?? 'error'}).`
    );
  }
  return result.result.value as T;
}

async function resolveNodeObject(
  ctx: Context,
  frameKey: string,
  backendNodeId: number
): Promise<string | null> {
  const sessionId = sessionForFrame(ctx, frameKey);
  const executionContextId = await worldFor(ctx, frameKey);
  try {
    const resolved = await ctx.state.cdp.send<{ object: { objectId?: string } }>(
      'DOM.resolveNode',
      { backendNodeId, executionContextId },
      sessionId
    );
    return resolved.object.objectId ?? null;
  } catch {
    return null;
  }
}

/**
 * Page text on its way to the model, without what a protected field of that frame holds: a name
 * can carry the value of the field inside it. `near` marks what stands around such a field, and
 * `max` is how long each text may be: it is cut there, after the value is out of it. Null when the
 * page did not answer.
 */
async function hideHeld(
  ctx: Context,
  frameKey: string,
  texts: string[],
  near: boolean[] = [],
  max: Array<number | null> = []
): Promise<string[] | null> {
  if (texts.every((text) => text === '')) return texts;
  try {
    const answer = await ctx.state.cdp.send<{ result: { value?: string[] } }>(
      'Runtime.callFunctionOn',
      {
        functionDeclaration: HIDE_PROTECTED_FUNCTION,
        executionContextId: await worldFor(ctx, frameKey),
        arguments: [{ value: texts }, { value: near }, { value: max }],
        returnByValue: true,
      },
      sessionForFrame(ctx, frameKey)
    );
    const { value } = answer.result;
    return Array.isArray(value) && value.length === texts.length ? value : null;
  } catch (error) {
    if (ctx.signal.aborted) throw error;
    return null;
  }
}

/** One such text; nothing at all when the page did not answer. */
async function hideHeldIn(
  ctx: Context,
  frameKey: string,
  text: string,
  near = false
): Promise<string> {
  return (await hideHeld(ctx, frameKey, [text], [near]))?.[0] ?? '';
}

/**
 * The accessibility names of one frame, and the hints a snapshot adds to them, without the values
 * of its protected fields. With no answer the names around every field are left out.
 */
async function hideHeldInTree(
  ctx: Context,
  frameKey: string,
  nodes: AXNode[],
  found: FrameFields | null,
  dom: Map<number, DomFacts>
): Promise<void> {
  const fields = found && found.fields;
  const holds = (node: AXNode) => {
    if (node.backendDOMNodeId === undefined) return false;
    if (fields === null) return dom.get(node.backendDOMNodeId)?.tag === 'input';
    const field = fields.get(node.backendDOMNodeId);
    return !!field && (field === 'unknown' || !field.empty);
  };
  const holding = nodes.filter(holds);
  if (holding.length === 0) return;
  const byId = new Map(nodes.map((node) => [node.nodeId, node]));
  const parentOf = (node: AXNode) => (node.parentId ? byId.get(node.parentId) : undefined);
  const around = new Set<AXNode>();
  for (const field of holding) {
    for (let at = parentOf(field); at && !around.has(at); at = parentOf(at)) around.add(at);
  }
  const texts: string[] = [];
  const near: boolean[] = [];
  const max: Array<number | null> = [];
  const put: Array<(text: string) => void> = [];
  const add = (text: unknown, close: boolean, set: (text: string) => void, long?: number) => {
    if (typeof text !== 'string' || text === '') return;
    texts.push(text);
    near.push(close);
    max.push(long ?? null);
    put.push(set);
  };
  /** Around a field, in the label that holds one, or named by other elements of the page. */
  const isNear = (node: AXNode) => {
    if (around.has(node)) return true;
    const attributes = dom.get(node.backendDOMNodeId ?? -1)?.attributes;
    if (attributes?.['aria-labelledby'] || attributes?.['aria-describedby']) return true;
    let at = parentOf(node);
    while (at && !around.has(at)) at = parentOf(at);
    return at?.role?.value === 'LabelText';
  };
  const lines = new Map<AXNode, string>();
  /** The words in a node, enough of them to tell a line from a page. */
  const textIn = (node: AXNode): string => {
    let text = lines.get(node);
    if (text === undefined) {
      text =
        node.role?.value === 'StaticText'
          ? String(node.name?.value ?? '')
          : (node.childIds ?? [])
              .map((id) => byId.get(id))
              .map((child) => (child ? textIn(child) : ''))
              .join(' ')
              .slice(0, 400);
      lines.set(node, text);
    }
    return text;
  };
  /** "Your PIN is <b>4821</b>" comes in two pieces: the line asks for it, the piece does not. */
  const lineAsks = (node: AXNode) => {
    if (node.role?.value !== 'StaticText') return false;
    let at = parentOf(node);
    for (let level = 0; at && level < 3; level += 1, at = parentOf(at)) {
      const line = textIn(at);
      if (line.length > 300) return false;
      if (WORD_RULE.form(line)) return true;
      if (at.role?.value === 'paragraph') return false;
    }
    return false;
  };
  for (const node of nodes) {
    const drawn = found?.drawn.get(node.backendDOMNodeId ?? -1);
    const part = node.role?.value === 'StaticText' ? node.name : node.value;
    if (typeof drawn === 'string' && part) part.value = drawn;
    const close = drawn !== undefined || isNear(node) || lineAsks(node);
    for (const part of [node.name, node.value])
      if (part) add(part.value, close, (text) => (part.value = text));
    const facts = node.backendDOMNodeId === undefined ? undefined : dom.get(node.backendDOMNodeId);
    if (!facts) continue;
    const { attributes, drag, options } = facts;
    add(attributes.title, close, (text) => (attributes.title = text));
    add(facts.iconHint, close, (text) => (facts.iconHint = text));
    add(facts.imgAlt, close, (text) => (facts.imgAlt = text));
    if (drag) {
      add(drag.text, close, (text) => (drag.text = text), TEXT_MAX);
      add(drag.context, close, (text) => (drag.context = text), CONTEXT_MAX);
    }
    options?.forEach((option, i) => add(option, close, (text) => (options[i] = text)));
  }
  const hidden = fields === null ? null : await hideHeld(ctx, frameKey, texts, near, max);
  put.forEach((set, i) => {
    if (hidden) set(hidden[i]);
    else if (near[i]) set('');
  });
}

/** Resolve a reference (BB-12), with the unique role and name fallback. */
async function resolveRef(ctx: Context, ref: unknown): Promise<Resolved> {
  if (typeof ref !== 'string') throw new OpFailure('Pass an @e reference from browser_snapshot.');
  const url = ctx.contents.getURL();
  const target = ctx.state.refs.get(ref);
  if (!target)
    throw new OpFailure(ctx.state.refs.staleReason(ref, url), { refs_invalidated: true });
  if (target.frameKey !== 'main' && ctx.request.tier === 'public') {
    // A reference taken before the chat's model became public names nothing in a closed frame.
    const frameUrl = ctx.state.frameUrls.get(target.frameKey);
    if (frameUrl === undefined || frameClosed(ctx, frameUrl)) {
      throw new OpFailure(
        `${target.ref} is in a part of the page this chat's model cannot read. Take a new browser_snapshot.`,
        { refs_invalidated: true }
      );
    }
  }
  const sessionId = sessionForFrame(ctx, target.frameKey);
  if (target.frameKey !== 'main' && !sessionId) {
    // A same-process child frame: its nodes are reached through the main session.
  }
  let objectId = await resolveNodeObject(ctx, target.frameKey, target.backendNodeId);
  let connected = false;
  if (objectId) {
    connected = await callOn<boolean>(
      ctx,
      objectId,
      sessionId,
      'function () { return this.isConnected === true; }'
    ).catch(() => false);
  }
  if (!objectId || !connected) {
    const tree = await ctx.state.cdp
      .send<{
        nodes: AXNode[];
      }>(
        'Accessibility.getFullAXTree',
        target.frameKey === 'main' || sessionId ? {} : { frameId: target.frameKey },
        sessionId
      )
      .catch(() => ({ nodes: [] as AXNode[] }));
    const shown = tree.nodes.filter((node) => !node.ignored && node.backendDOMNodeId !== undefined);
    // The reference keeps the name the snapshot showed, which holds no protected value.
    const names = await hideHeld(
      ctx,
      target.frameKey,
      shown.map((node) => String(node.name?.value ?? ''))
    );
    const candidates = shown.map((node, i) => ({
      backendNodeId: node.backendDOMNodeId as number,
      role: String(node.role?.value ?? ''),
      name: (names?.[i] ?? '').replace(/\s+/g, ' ').trim(),
    }));
    const match = fallbackMatch(target, candidates);
    if (!match.ok) {
      ctx.state.refs.forget(target.ref, url);
      throw new OpFailure(match.reason, { refs_invalidated: true });
    }
    ctx.state.refs.assign({ ...target, backendNodeId: match.backendNodeId });
    objectId = await resolveNodeObject(ctx, target.frameKey, match.backendNodeId);
    if (!objectId)
      throw new OpFailure(`${target.ref} no longer exists. Take a new browser_snapshot.`);
    target.backendNodeId = match.backendNodeId;
  }
  const offset = await frameOffset(ctx, target.frameKey);
  const resolved = { target, sessionId, objectId, offset, label: describeTarget(target) };
  if (!LOOKING_OPERATIONS.has(ctx.request.op)) await refuseApproval(ctx, resolved);
  return resolved;
}

/** What `browser_drag` names an end by (AD-17): a reference, a CSS selector, or visible text. */
type Locator = { ref: string } | { selector: string } | { text: string; scope: string | null };

function locatorOf(value: unknown): Locator | null {
  // An older daemon sends a bare reference.
  if (typeof value === 'string') return { ref: value };
  if (!value || typeof value !== 'object') return null;
  const record = value as Record<string, unknown>;
  if (typeof record.ref === 'string') return { ref: record.ref };
  if (typeof record.selector === 'string' && record.selector.trim())
    return { selector: record.selector.slice(0, 512) };
  if (typeof record.text === 'string' && record.text.trim()) {
    return {
      text: record.text.slice(0, 200),
      scope:
        typeof record.scope === 'string' && record.scope.trim() ? record.scope.slice(0, 512) : null,
    };
  }
  return null;
}

function describeLocator(locator: Exclude<Locator, { ref: string }>): string {
  if ('selector' in locator) return `the CSS selector ${JSON.stringify(locator.selector)}`;
  const text = `the text ${JSON.stringify(locator.text)}`;
  return locator.scope ? `${text} inside ${JSON.stringify(locator.scope)}` : text;
}

/** A reference, or the one visible element a selector or text names, resolved like a reference. */
async function resolveTarget(ctx: Context, value: unknown): Promise<Resolved> {
  const locator = locatorOf(value);
  if (!locator)
    throw new OpFailure('Pass an @e reference, a CSS selector, or text= and the visible text.');
  if ('ref' in locator) return resolveRef(ctx, locator.ref);
  return resolveLocator(ctx, locator);
}

/**
 * AD-17: find the one visible element a selector or a text locator names, in the main document
 * (never inside a frame: an element there is reached by its @e reference), and resolve it the
 * way a reference resolves, so every check a reference gets applies to it unchanged. It keeps
 * the reference the node already has, or gets a new one, so the result can name it.
 */
async function resolveLocator(
  ctx: Context,
  locator: Exclude<Locator, { ref: string }>
): Promise<Resolved> {
  await refuseValueSelector(ctx, 'selector' in locator ? locator.selector : locator.scope);
  if ('text' in locator && (await pageShows(ctx, locator.text, true)) === 'held')
    throw new OpFailure(locatorProblem(locator, describeLocator(locator), { problem: 'none' }));
  const world = await worldFor(ctx, 'main');
  const args =
    'selector' in locator
      ? ['selector', locator.selector, null]
      : ['text', locator.text, locator.scope];
  const found = await ctx.state.cdp.send<{
    result: { type?: string; subtype?: string; value?: unknown; objectId?: string };
    exceptionDetails?: { text?: string };
  }>('Runtime.callFunctionOn', {
    functionDeclaration: LOCATE_FUNCTION,
    executionContextId: world,
    arguments: args.map((value) => ({ value })),
    returnByValue: false,
  });
  const what = describeLocator(locator);
  if (found.exceptionDetails) throw new OpFailure(`The page could not look for ${what}.`);
  if (found.result.subtype !== 'node' || !found.result.objectId) {
    let report: LocatorReport = {};
    try {
      report = JSON.parse(String(found.result.value ?? '{}'));
    } catch {
      report = {};
    }
    throw new OpFailure(locatorProblem(locator, what, report));
  }
  const objectId = found.result.objectId;
  const described = await ctx.state.cdp.send<{ node: { backendNodeId: number } }>(
    'DOM.describeNode',
    { objectId }
  );
  const backendNodeId = described.node.backendNodeId;
  const label = await callOn<{ role: string; name: string; field: boolean }>(
    ctx,
    objectId,
    undefined,
    DESCRIBE_TARGET_FUNCTION
  ).catch(() => ({ role: 'element', name: '', field: true }));
  // The rule judges a field by the browser's name for it, and a refusal calls it by that name.
  const name = label.field
    ? await nameOf(ctx, { objectId, sessionId: undefined, frameKey: 'main' })
    : label.name;
  const existing = ctx.state.refs.find('main', backendNodeId);
  const target =
    existing ??
    (() => {
      const ref = ctx.state.refs.assign({
        backendNodeId,
        frameKey: 'main',
        role: label.role,
        name,
        unique: false,
      });
      return ctx.state.refs.get(ref)!;
    })();
  const resolved: Resolved = {
    target,
    sessionId: undefined,
    objectId,
    offset: { x: 0, y: 0 },
    label: describeTarget(target),
  };
  await refuseApproval(ctx, resolved);
  return resolved;
}

/** Why a locator did not name exactly one element, as `LOCATE_FUNCTION` reports it. */
type LocatorReport = {
  problem?: string;
  count?: number;
  hidden?: number;
  near?: string[];
  frames?: number;
};

function locatorProblem(
  locator: Exclude<Locator, { ref: string }>,
  what: string,
  report: LocatorReport
): string {
  const problem = locatorProblemText(locator, what, report);
  const frames = typeof report.frames === 'number' ? report.frames : 0;
  if (frames <= 0 || report.problem === 'several' || report.problem === 'syntax') return problem;
  // A selector cannot look into a frame (`iframe#result #zone` finds nothing), so say where its
  // content is reached.
  return `${problem} A selector or text looks only in the page itself, not inside its ${frames === 1 ? 'frame' : `${frames} frames`}: name an element in a frame by its @e reference from browser_snapshot.`;
}

function locatorProblemText(
  locator: Exclude<Locator, { ref: string }>,
  what: string,
  report: LocatorReport
): string {
  const hidden = report.hidden ?? 0;
  const near = (report.near ?? []).filter((place) => typeof place === 'string').slice(0, 5);
  switch (report.problem) {
    case 'syntax':
      return 'selector' in locator
        ? `${JSON.stringify(locator.selector)} is not a valid CSS selector. For an element by its words, pass text= and the visible text; or use an @e reference.`
        : `The page could not look for ${what}.`;
    case 'scope-syntax':
      return `${JSON.stringify((locator as { scope: string | null }).scope)} (before >>) is not a valid CSS selector.`;
    case 'scope-none':
      return `No visible element matches ${JSON.stringify((locator as { scope: string | null }).scope)} (before >>)${hidden ? `; ${hidden} match but are hidden` : ''}.`;
    case 'several': {
      const where = near.length ? ` (in ${near.join(', ')})` : '';
      const example =
        'text' in locator && near[0]?.startsWith('#')
          ? `, as in "${near[0]} >> text=${locator.text}"`
          : '';
      return `${report.count} visible elements match ${what}${where}. Name exactly one: narrow the selector, put a CSS scope before the text${example}, or use an @e reference.`;
    }
    default:
      return `No visible element matches ${what}${hidden ? ` (${hidden} match but are hidden)` : ''}. Take a browser_snapshot, or browser_read for the page's words.`;
  }
}

/**
 * What the rule says about one element, `name` being the accessibility tree's name for it. No
 * answer counts as protected (BB-13 step 2).
 */
async function protectedAt(
  ctx: Context,
  objectId: string,
  sessionId: string | undefined,
  name = ''
): Promise<FieldAnswer> {
  try {
    const answer = await callOn<ProtectedField | null | undefined>(
      ctx,
      objectId,
      sessionId,
      CHECK_PROTECTED_FUNCTION,
      [name]
    );
    return answer === undefined ? 'unknown' : answer;
  } catch (error) {
    if (ctx.signal.aborted) throw error;
    return 'unknown';
  }
}

function protectedFailure(
  act: ProtectedAct,
  label: string,
  field: ProtectedField | 'unknown',
  before = ''
): OpFailure {
  return new OpFailure(`${before}${protectedRefusal(act, label, field)}`, {
    error_kind: 'protected_field',
  });
}

/** Refuse an act on a field only the person fills in. */
async function refuseProtected(ctx: Context, node: Resolved, act: ProtectedAct): Promise<void> {
  const field = await protectedAt(ctx, node.objectId, node.sessionId, node.target.name);
  if (field) throw protectedFailure(act, node.target.name, field);
}

/** What `PAGE_SHOWS_FUNCTION` says about a text of the page itself; no answer is a "no". */
async function pageShows(
  ctx: Context,
  text: string,
  loose: boolean
): Promise<'yes' | 'no' | 'held'> {
  const answer = await ctx.state.cdp
    .send<{ result: { value?: 'yes' | 'no' | 'held' } }>('Runtime.callFunctionOn', {
      functionDeclaration: PAGE_SHOWS_FUNCTION,
      executionContextId: await worldFor(ctx, 'main'),
      arguments: [{ value: text }, { value: loose }],
      returnByValue: true,
    })
    .catch(() => null);
  return answer?.result.value ?? 'no';
}

/**
 * `[value^="4"]` asks what a field holds one character at a time, so it finds nothing while a
 * protected field is filled in. The refusal says nothing about the value.
 */
async function refuseValueSelector(ctx: Context, selector: string | null): Promise<void> {
  if (!selector || !/\[[^\]]*(?:value|\\)/i.test(selector)) return;
  const filled = await ctx.state.cdp
    .send<{ result: { value?: boolean } }>('Runtime.evaluate', {
      expression: `${PROTECTED_FIELD_WORLD}.scan().fields.some((field) => !field.empty)`,
      contextId: await worldFor(ctx, 'main'),
      returnByValue: true,
    })
    .catch(() => ({ result: { value: true } }));
  if (filled.result.value !== false)
    throw new OpFailure(
      'A selector cannot ask for the value of a field while this page holds a password, a code or a card number. Use an @e reference from browser_snapshot, or a selector without the value.'
    );
}

type FocusedElement = {
  objectId: string;
  sessionId: string | undefined;
  frameKey: string;
  backendNodeId: number;
  field: FieldAnswer;
};

const ACTIVE_ELEMENT = `(root) => {
  let el = root.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  return el || null;
}`;

/**
 * The element that would get the next key, with what the rule says about it: through open and
 * closed shadow roots and into frames. Null when nothing has the focus; `unknown` when the page
 * did not say, which a caller treats as protected.
 */
async function focusedElement(ctx: Context): Promise<FocusedElement | 'unknown' | null> {
  const { cdp } = ctx.state;
  try {
    let frameKey = 'main';
    for (let depth = 0; depth < 8; depth += 1) {
      const sessionId = sessionForFrame(ctx, frameKey);
      const contextId = await worldFor(ctx, frameKey);
      const active = await cdp.send<{ result: { objectId?: string } }>(
        'Runtime.evaluate',
        { expression: `(${ACTIVE_ELEMENT})(document)`, contextId, returnByValue: false },
        sessionId
      );
      let objectId = active.result.objectId;
      if (!objectId) return null;
      let node: DomNode;
      for (;;) {
        node = (await cdp.send<{ node: DomNode }>('DOM.describeNode', { objectId }, sessionId))
          .node;
        const shut = (node.shadowRoots ?? []).find((root) => root.shadowRootType === 'closed');
        if (!shut) break;
        const root = await resolveNodeObject(ctx, frameKey, shut.backendNodeId);
        if (!root) return 'unknown';
        const inside: { result: { objectId?: string } } = await cdp.send(
          'Runtime.callFunctionOn',
          {
            objectId: root,
            functionDeclaration: `function () { return (${ACTIVE_ELEMENT})(this); }`,
            returnByValue: false,
          },
          sessionId
        );
        if (!inside.result.objectId) break;
        objectId = inside.result.objectId;
      }
      if (/^i?frame$/i.test(node.nodeName)) {
        if (!node.frameId) return 'unknown';
        frameKey = node.frameId;
        continue;
      }
      return {
        objectId,
        sessionId,
        frameKey,
        backendNodeId: node.backendNodeId,
        field: await protectedAt(ctx, objectId, sessionId),
      };
    }
    return 'unknown';
  } catch (error) {
    if (ctx.signal.aborted) throw error;
    return 'unknown';
  }
}

/** The browser's name for an element, as a snapshot has it, for a field no reference named. */
async function nameOf(
  ctx: Context,
  element: { objectId: string; sessionId: string | undefined; frameKey: string }
): Promise<string> {
  const tree = await ctx.state.cdp
    .send<{
      nodes: AXNode[];
    }>(
      'Accessibility.getPartialAXTree',
      { objectId: element.objectId, fetchRelatives: false },
      element.sessionId
    )
    .catch(() => ({ nodes: [] as AXNode[] }));
  const name = String(tree.nodes[0]?.name?.value ?? '');
  return hideHeldIn(ctx, element.frameKey, name.replace(/\s+/g, ' ').trim(), true);
}

/** Nothing more is sent to the page once the operation was stopped or ran out of time. */
function stopIfAborted(ctx: Context): void {
  if (ctx.signal.aborted) throw abortError(ctx.signal);
}

async function insertText(ctx: Context, text: string): Promise<void> {
  stopIfAborted(ctx);
  await untilDialog(ctx, ctx.state.cdp.send('Input.insertText', { text }));
}

/**
 * Inserts the text into the field that has the focus, and nowhere else. A page can move the focus
 * the moment the text comes in: the watch in the page takes the focus out of a protected field
 * before anything lands there, and the focus is read again after, across frames.
 */
async function insertInto(ctx: Context, at: FocusedElement, text: string): Promise<void> {
  const watched = await callOn<boolean>(ctx, at.objectId, at.sessionId, WATCH_INSERT_FUNCTION, [
    true,
  ]);
  if (watched !== true) throw protectedFailure('type', await nameOf(ctx, at), 'unknown');
  await insertText(ctx, text);
  if (ctx.state.dialog) return;
  const after = await ctx.state.cdp
    .send<{ result: { type?: string; subtype?: string; value?: unknown; objectId?: string } }>(
      'Runtime.callFunctionOn',
      {
        objectId: at.objectId,
        functionDeclaration: WATCH_INSERT_FUNCTION,
        arguments: [{ value: false }],
        returnByValue: false,
      },
      at.sessionId
    )
    .catch(() => null);
  // The text went where it was meant to go, or the page is another one now.
  if (!after || after.result.value === 'arrived') return;
  const { objectId } = after.result;
  const to = objectId
    ? { ...at, objectId, field: await protectedAt(ctx, objectId, at.sessionId) }
    : await focusedElement(ctx);
  if (to === null || to === 'unknown' || !to.field) return;
  if (!objectId && to.backendNodeId === at.backendNodeId) return;
  throw protectedFailure('type', await nameOf(ctx, to), to.field, MOVED_FOCUS);
}

const MOVED_FOCUS = 'The page moved the text to another field while it was typed. ';

/** The value of an ordinary field now, or null for a protected one and for anything else. */
const READ_VALUE_FUNCTION = `function () {
  if (${PROTECTED_FIELD_WORLD}.check(this)) return null;
  const el = this.nodeType === 1 ? this : this.parentElement;
  if (!el) return null;
  const value = typeof el.value === 'string' ? el.value : el.isContentEditable ? el.innerText : null;
  return value === null ? null : value.slice(0, 20000);
}`;

/** What an ordinary field holds after the agent wrote in it, for the result's sentence. */
async function readBack(ctx: Context, element: { objectId: string; sessionId?: string }) {
  if (ctx.state.dialog) return null;
  return callOn<string | null>(ctx, element.objectId, element.sessionId, READ_VALUE_FUNCTION).catch(
    () => null
  );
}

function quoteValue(value: string): string {
  const line = value.replace(/\s+/g, ' ').trim();
  return JSON.stringify(line.length > 120 ? `${line.slice(0, 119)}…` : line);
}

async function factsOf(ctx: Context, node: Resolved): Promise<ElementFacts> {
  return callOn<ElementFacts>(ctx, node.objectId, node.sessionId, ELEMENT_FACTS_FUNCTION);
}

async function viewportOf(
  ctx: Context,
  sessionId?: string
): Promise<{ width: number; height: number; scrollX: number; scrollY: number }> {
  const metrics = await ctx.state.cdp.send<{
    cssLayoutViewport?: { clientWidth: number; clientHeight: number; pageX: number; pageY: number };
    layoutViewport?: { clientWidth: number; clientHeight: number; pageX: number; pageY: number };
  }>('Page.getLayoutMetrics', {}, sessionId);
  const viewport = metrics.cssLayoutViewport ?? metrics.layoutViewport;
  return {
    width: viewport?.clientWidth ?? 0,
    height: viewport?.clientHeight ?? 0,
    scrollX: viewport?.pageX ?? 0,
    scrollY: viewport?.pageY ?? 0,
  };
}

/** BB-13 steps 4 to 6: scroll into view, visible and enabled, stable, not covered. */
async function actionablePoint(
  ctx: Context,
  node: Resolved,
  facts: ElementFacts,
  needsEnabled: boolean
): Promise<{ x: number; y: number }> {
  await ctx.state.cdp
    .send(
      'DOM.scrollIntoViewIfNeeded',
      { backendNodeId: node.target.backendNodeId },
      node.sessionId
    )
    .catch(() => undefined);
  let quads: number[][] = [];
  try {
    quads = (
      await ctx.state.cdp.send<{ quads: number[][] }>(
        'DOM.getContentQuads',
        { backendNodeId: node.target.backendNodeId },
        node.sessionId
      )
    ).quads;
  } catch {
    quads = [];
  }
  const check = checkElement(
    facts,
    boxOfQuads(quads),
    needsEnabled,
    `${node.target.ref} ${node.label}`
  );
  if (!check.ok) throw new OpFailure(check.reason);
  for (let attempt = 0; ; attempt += 1) {
    const boxes = await callOn<{ first: Box; second: Box } | null>(
      ctx,
      node.objectId,
      node.sessionId,
      STABLE_BOX_FUNCTION,
      [],
      true
    );
    if (boxes && isStable(boxes.first, boxes.second)) break;
    if (attempt >= 3) {
      throw new OpFailure(
        `${node.target.ref} ${node.label} is still moving (an animation?). Wait and try again.`
      );
    }
    await delay(120, ctx.signal);
    quads = (
      await ctx.state.cdp.send<{ quads: number[][] }>(
        'DOM.getContentQuads',
        { backendNodeId: node.target.backendNodeId },
        node.sessionId
      )
    ).quads;
  }
  const viewport = await viewportOf(ctx, node.sessionId);
  const point = clickPoint(quads, viewport);
  if (!point) {
    throw new OpFailure(
      `${node.target.ref} ${node.label} is outside the visible page and could not be scrolled into view.`
    );
  }
  const cover = await coverAt(ctx, node, point, viewport);
  if (cover) {
    throw new OpFailure(
      `${node.target.ref} ${node.label} is covered by ${cover}. Close or dismiss it first.`
    );
  }
  return { x: point.x + node.offset.x, y: point.y + node.offset.y };
}

/**
 * BB-13 step 6: what covers `node` at `point` (in its own frame's viewport), or null when the
 * point is on it. `DOM.getNodeForLocation` takes document coordinates, so the frame's scroll
 * offset is added to the viewport point the quads give.
 */
async function coverAt(
  ctx: Context,
  node: Resolved,
  point: Point,
  viewport: { scrollX: number; scrollY: number }
): Promise<string | null> {
  const hit = await ctx.state.cdp
    .send<{ backendNodeId: number }>(
      'DOM.getNodeForLocation',
      {
        x: Math.round(point.x + viewport.scrollX),
        y: Math.round(point.y + viewport.scrollY),
        includeUserAgentShadowDOM: false,
        ignorePointerEventsNone: true,
      },
      node.sessionId
    )
    .catch(() => null);
  if (!hit) return null;
  const hitObject = await resolveNodeObject(ctx, node.target.frameKey, hit.backendNodeId);
  if (!hitObject) return null;
  const inside = await callOn<boolean>(ctx, node.objectId, node.sessionId, CONTAINS_FUNCTION, [
    { objectId: hitObject },
  ]).catch(() => true);
  if (inside) return null;
  const said = await callOn<string>(ctx, hitObject, node.sessionId, DESCRIBE_COVER_FUNCTION).catch(
    () => ''
  );
  return (await hideHeldIn(ctx, node.target.frameKey, said)) || 'another element';
}

/** BB-13 step 7: flash the target, drawn by the inspector overlay without touching the DOM. */
async function highlight(ctx: Context, node: Resolved): Promise<() => Promise<void>> {
  try {
    await ctx.state.cdp.send('Overlay.enable', {}, node.sessionId);
    await ctx.state.cdp.send(
      'Overlay.highlightNode',
      {
        backendNodeId: node.target.backendNodeId,
        highlightConfig: {
          contentColor: { r: 232, g: 112, b: 80, a: 0.22 },
          borderColor: { r: 232, g: 112, b: 80, a: 0.95 },
        },
      },
      node.sessionId
    );
    await delay(HIGHLIGHT_MS, ctx.signal);
  } catch (error) {
    if (ctx.signal.aborted) throw error;
  }
  return async () => {
    const hidden = ctx.state.cdp
      .send('Overlay.hideHighlight', {}, node.sessionId)
      .catch(() => undefined);
    // A page waiting in a dialog does this once the dialog is answered.
    if (!ctx.state.dialog) await hidden;
  };
}

async function dispatchMouse(
  ctx: Context,
  type: 'mouseMoved' | 'mousePressed' | 'mouseReleased' | 'mouseWheel',
  point: { x: number; y: number },
  extra: Record<string, unknown> = {}
): Promise<void> {
  // A button that went down always comes up, also after a stop.
  if (type !== 'mouseReleased') stopIfAborted(ctx);
  await ctx.state.cdp.send('Input.dispatchMouseEvent', {
    type,
    x: point.x,
    y: point.y,
    button: type === 'mouseMoved' || type === 'mouseWheel' ? 'none' : 'left',
    clickCount: type === 'mousePressed' || type === 'mouseReleased' ? 1 : 0,
    ...extra,
  });
}

/** Wait for `work`, or for a dialog the work opened (a page blocks in `alert()`). */
async function untilDialog(ctx: Context, work: Promise<unknown>): Promise<void> {
  let wake: () => void = () => undefined;
  const opened = new Promise<void>((resolve) => {
    wake = resolve;
  });
  ctx.state.dialogWaiters.add(wake);
  try {
    await raceAbort(Promise.race([work.then(() => undefined), opened]), ctx.signal);
  } finally {
    ctx.state.dialogWaiters.delete(wake);
  }
}

/** The same, with what the work answered; undefined when a dialog came first. */
async function answerOrDialog<T>(ctx: Context, work: Promise<T>): Promise<T | undefined> {
  let answer: T | undefined;
  await untilDialog(
    ctx,
    work.then((value) => {
      answer = value;
    })
  );
  return answer;
}

function dialogFailure(dialog: NonNullable<TabState['dialog']>): OpFailure {
  return new OpFailure(
    `A ${dialog.type} dialog is open and the page is waiting for it. Answer it with browser_dialog first.`,
    { dialog: { type: dialog.type, message: dialog.message } }
  );
}

/** Whether `this` is an option of an open list, menu or calendar, which leaving a field closes. */
const IN_POPUP_FUNCTION = `function () {
  const el = this.nodeType === 1 ? this : this.parentElement;
  return !!el && !!el.closest('[role=listbox],[role=menu],[role=grid],[role=tree],[role=option],[role=menuitem],[popover],.ui-datepicker,.ui-autocomplete');
}`;

const HAS_FOCUS_FUNCTION = `function () {
  return this.isConnected && this.getRootNode().activeElement === this;
}`;

const FOCUS_FUNCTION = 'function () { if (typeof this.focus === "function") this.focus(); }';

const IS_SHOWN_FUNCTION = `function () {
  const box = this.getBoundingClientRect();
  return this.isConnected && box.width > 0 && box.height > 0 && getComputedStyle(this).visibility !== 'hidden';
}`;

/**
 * How long a press on `this` waits for what the page says about `field`, which loses the focus to
 * it. Not at all for a suggestion or a calendar day, which close with their field. Shortly for a
 * button in the field's own small box (its Apply button, a suggestion drawn as a plain button).
 */
const PRESS_WAIT_FUNCTION = `function (field, wait) {
  const el = this.nodeType === 1 ? this : this.parentElement;
  if (!el || (${IN_POPUP_FUNCTION}).call(el)) return 0;
  const control = el.closest('button,input,select,summary,label,a[href],[role=button],[role=link]');
  let box = field && field.parentElement;
  for (let level = 0; box && level < 4; level += 1) {
    if (/^(form|table|tr|body|html|dialog)$/.test(box.localName)) break;
    if (box.querySelectorAll('input:not([type=hidden]),textarea,select').length > 1) break;
    if (box.contains(el)) return control ? Math.min(wait, 30) : 0;
    box = box.parentElement;
  }
  return wait;
}`;

type PageElement = {
  objectId: string;
  sessionId: string | undefined;
  frameKey: string;
  backendNodeId: number;
};

/** The field the agent wrote in last, when it still has the focus and `node` is another one. */
async function fieldLeft(ctx: Context, node: Resolved): Promise<PageElement | null> {
  const { edited } = ctx.state;
  if (!edited) return null;
  const same =
    edited.frameKey === node.target.frameKey && edited.backendNodeId === node.target.backendNodeId;
  if (same) return null;
  const objectId = await resolveNodeObject(ctx, edited.frameKey, edited.backendNodeId).catch(
    () => null
  );
  const field = objectId
    ? { ...edited, objectId, sessionId: sessionForFrame(ctx, edited.frameKey) }
    : null;
  if (field && (await hasFocus(ctx, field))) return field;
  ctx.state.edited = null;
  return null;
}

async function hasFocus(ctx: Context, field: PageElement): Promise<boolean> {
  if (field.frameKey !== 'main') {
    // A frame's document keeps its active element when the focus goes to the page around it.
    const now = await focusedElement(ctx);
    if (now === null || now === 'unknown') return false;
    return now.frameKey === field.frameKey && now.backendNodeId === field.backendNodeId;
  }
  return callOn<boolean>(ctx, field.objectId, field.sessionId, HAS_FOCUS_FUNCTION).catch(
    () => false
  );
}

/**
 * Go on from the field the agent wrote in last to `node`, the way the Tab key does, and give the
 * page the moment it takes to check the value it just lost. A message about it ("the value is out
 * of range") then covers the next field, which is said instead of writing under it.
 */
async function moveOnTo(
  ctx: Context,
  node: Resolved,
  facts: ElementFacts,
  needsEnabled: boolean
): Promise<void> {
  await actionablePoint(ctx, node, facts, needsEnabled);
  const left = await fieldLeft(ctx, node);
  if (!left) return;
  await focusNode(ctx, node);
  if (await hasFocus(ctx, left)) return;
  ctx.state.edited = null;
  await untilDialog(ctx, delay(LEAVE_FIELD_MS, ctx.signal));
  if (ctx.state.dialog) throw dialogFailure(ctx.state.dialog);
  await actionablePoint(ctx, node, facts, needsEnabled);
}

/**
 * Press the mouse on `node` and let it go. When that takes the focus from the field the agent
 * wrote in, the page's check of the value runs between the two, as it does under a person's hand:
 * what it opens is seen before the button comes up, so nothing is saved over a bad value.
 *
 * Answers `hidden` when the target went away with the field's focus and `moved` when it is no
 * longer under the pointer; the click then did not reach it.
 */
async function pressAt(
  ctx: Context,
  node: Resolved,
  point: Point,
  left: PageElement | null
): Promise<'clicked' | 'hidden' | 'moved'> {
  const { state } = ctx;
  await dispatchMouse(ctx, 'mouseMoved', point);
  const wait = left
    ? await callOn<number>(ctx, node.objectId, node.sessionId, PRESS_WAIT_FUNCTION, [
        left.frameKey === node.target.frameKey ? { objectId: left.objectId } : null,
        LEAVE_FIELD_MS,
      ]).catch(() => LEAVE_FIELD_MS)
    : 0;
  let outcome: 'clicked' | 'hidden' | 'moved' = 'clicked';
  const shown = () =>
    callOn<boolean>(ctx, node.objectId, node.sessionId, IS_SHOWN_FUNCTION).catch(() => false);
  // Off the target the button comes up without a click on it.
  const letGo = (at: Point) => dispatchMouse(ctx, 'mouseReleased', at);
  try {
    await untilDialog(ctx, dispatchMouse(ctx, 'mousePressed', point));
    if (left && wait > 0 && !state.dialog && !(await hasFocus(ctx, left))) {
      state.edited = null;
      const until = Date.now() + wait;
      while (outcome === 'clicked' && !state.dialog && Date.now() < until) {
        await untilDialog(ctx, delay(10, ctx.signal));
        if (state.dialog) break;
        const local = localTo(node, point);
        if (!(await shown())) outcome = 'hidden';
        else if (await coverAt(ctx, node, local, await viewportOf(ctx, node.sessionId)))
          // It can go away between the two questions, and then nothing covers it.
          outcome = (await shown()) ? 'moved' : 'hidden';
      }
    }
  } catch (error) {
    void letGo({ x: 0, y: 0 }).catch(() => undefined);
    throw error;
  }
  if (state.dialog) {
    // The page answers nothing until its dialog is answered.
    void letGo({ x: 0, y: 0 }).catch(() => undefined);
    throw dialogFailure(state.dialog);
  }
  await untilDialog(ctx, letGo(point));
  return outcome;
}

/** The value of the field the agent wrote in, to see whether a suggestion was taken. */
const readField = (ctx: Context, field: PageElement) =>
  callOn<string | null>(ctx, field.objectId, field.sessionId, READ_VALUE_FUNCTION).catch(
    () => null
  );

/** Click `node` at `point`, once, whatever the page does as the field before it loses the focus. */
async function clickNode(
  ctx: Context,
  node: Resolved,
  facts: ElementFacts,
  point: Point
): Promise<void> {
  const left = await fieldLeft(ctx, node);
  const held = left ? await readField(ctx, left) : null;
  const outcome = await pressAt(ctx, node, point, left);
  if (outcome === 'clicked' || ctx.state.dialog) return;
  if (outcome === 'hidden' && left) {
    // A list that closes soon after its field loses the focus: a person's click is quicker. It
    // may have taken the choice as the button went down.
    if ((await readField(ctx, left)) !== held) return;
    await answerOrDialog(ctx, callOn(ctx, left.objectId, left.sessionId, FOCUS_FUNCTION));
    for (let tries = 0; tries < 10 && !ctx.state.dialog; tries += 1) {
      const shown = await callOn<boolean>(ctx, node.objectId, node.sessionId, IS_SHOWN_FUNCTION);
      if (shown) break;
      await delay(30, ctx.signal);
    }
    if (ctx.state.dialog) throw dialogFailure(ctx.state.dialog);
  }
  // The message a page opens is named here as what covers the target.
  await pressAt(ctx, node, await actionablePoint(ctx, node, facts, true), null);
}

async function pressStroke(ctx: Context, stroke: KeyStroke): Promise<void> {
  stopIfAborted(ctx);
  const base = {
    key: stroke.key,
    code: stroke.code,
    windowsVirtualKeyCode: stroke.keyCode,
    nativeVirtualKeyCode: stroke.keyCode,
    modifiers: stroke.modifiers,
  };
  await ctx.state.cdp.send('Input.dispatchKeyEvent', {
    ...base,
    type: stroke.text ? 'keyDown' : 'rawKeyDown',
    text: stroke.text,
    unmodifiedText: stroke.text,
    ...(stroke.commands ? { commands: stroke.commands } : {}),
  });
  await ctx.state.cdp.send('Input.dispatchKeyEvent', { ...base, type: 'keyUp' });
}

function withDownloads(ctx: Context): () => void {
  const { window, request, info, state } = ctx;
  state.download = null;
  setAgentDownloadRoute(window, info.viewId, {
    dir: request.grant === 'act' && request.downloadDir ? request.downloadDir : null,
    onDone: (download) => {
      state.download = download;
    },
  });
  return () => setAgentDownloadRoute(window, info.viewId, null);
}

/** After an action: let a navigation start and settle, and a download finish (BB-05, BB-13). */
async function afterAction(ctx: Context, navigationsBefore: number): Promise<boolean> {
  const navigated = await settleNavigation(
    ctx.contents,
    ctx.state,
    navigationsBefore,
    SETTLE_START_MS,
    ctx.deadline - 1_000,
    ctx.signal
  ).catch((error) => {
    if (ctx.signal.aborted) throw error;
    return false;
  });
  // A download the action started: wait for it while the deadline allows.
  while (ctx.state.download?.state === 'progressing' && Date.now() < ctx.deadline - 1_000) {
    await delay(100, ctx.signal);
  }
  return navigated;
}

// --- Operations ---------------------------------------------------------------------------

/**
 * BB-17: every navigation the agent chooses needs the act grant, because the address is text the
 * agent wrote and a page that injected instructions could have it carry page content off. The
 * daemon admits these under act already; this answers the same if one ever arrives without it,
 * and nothing happens.
 */
function withoutActGrant(ctx: Context, what: string): BrowserAgentResult | null {
  if (ctx.request.grant === 'act') return null;
  return {
    ok: false,
    detail: `${what} needs the permission to act on websites`,
    data: { needs_act_grant: true },
  };
}

async function opOpen(ctx: Context): Promise<BrowserAgentResult> {
  const url = String(ctx.request.args.url ?? '');
  const refused = withoutActGrant(ctx, `opening ${hostOf(url)}`);
  if (refused) return refused;
  const before = ctx.state.mainNavigations;
  const navigation = await navigateAgentBrowserTab(
    ctx.window,
    ctx.info.viewId,
    url,
    ctx.request.tier
  );
  if (!navigation.ok) {
    throw new OpFailure(navigation.reason, { load: navigation.blocked ? 'blocked' : 'failed' });
  }
  await settleNavigation(ctx.contents, ctx.state, before, 3_000, ctx.deadline - 1_000, ctx.signal);
  // L1: the outcome of the load itself, not of the request to load. A refused or failed load
  // still commits Chromium's error page at the address, so the address alone proves nothing.
  const load = agentBrowserTabLoad(ctx.window, ctx.info.viewId);
  if (load.state === 'blocked') {
    throw new OpFailure(
      `${hostOf(url)} was not opened: the browser's network policy refused it. ${load.reason}`,
      { load: 'blocked', navigated: true, refs_invalidated: true }
    );
  }
  if (load.state === 'failed') {
    throw new OpFailure(`${hostOf(url)} did not load: ${load.reason}`, {
      load: 'failed',
      navigated: true,
      refs_invalidated: true,
    });
  }
  return {
    ok: true,
    detail: `opened ${hostOf(ctx.contents.getURL() || url)}`,
    data: { navigated: true, refs_invalidated: true, load: 'loaded' },
  };
}

async function opNavigate(ctx: Context): Promise<BrowserAgentResult> {
  const action = String(ctx.request.args.action) as 'back' | 'forward' | 'reload' | 'stop';
  if (action !== 'stop') {
    const refused = withoutActGrant(ctx, action === 'reload' ? 'reloading' : `going ${action}`);
    if (refused) return refused;
  }
  const before = ctx.state.mainNavigations;
  if (!controlAgentBrowserTab(ctx.window, ctx.info.viewId, action)) {
    throw new OpFailure(
      action === 'back'
        ? 'There is no earlier page in this tab.'
        : action === 'forward'
          ? 'There is no later page in this tab.'
          : 'The tab could not do that.'
    );
  }
  if (action === 'stop') return { ok: true, detail: 'stopped loading' };
  const navigated = await settleNavigation(
    ctx.contents,
    ctx.state,
    before,
    2_000,
    ctx.deadline - 1_000,
    ctx.signal
  );
  return {
    ok: true,
    detail: `went ${action === 'reload' ? 'and reloaded' : action}`,
    data: { navigated, refs_invalidated: navigated },
  };
}

/**
 * The chat's websites and applications as its model may know them (context.md 3.6, 4.1): a
 * page closed to it by the rule is named by its host only, a hidden one by its id only, an
 * application by `application <id>`. The other kinds of tab are in the panel's own list.
 */
function tabInfos(
  window: BrowserWindow,
  request: Pick<BrowserAgentRequest, 'sessionId' | 'tier' | 'provider'>
): BrowserAgentTabInfo[] {
  const current = currentTabs.get(sessionKey(window, request.sessionId));
  const out: BrowserAgentTabInfo[] = [];
  for (const tab of agentBrowserTabs(window, request.sessionId)) {
    if (!tab.tab) continue;
    const use = agentMayUse(window, tab.viewId, request.sessionId, request.tier, request.provider);
    if (use === 'gone') continue;
    const opened_by = tab.openedBy;
    const active = tab.viewId === current;
    if (use === 'hidden') {
      out.push({ tab: tab.tab, title: '', url: '', active, opened_by, closed: 'hidden' });
    } else if (use === 'yes') {
      out.push({ tab: tab.tab, title: tab.title, url: tab.url, active, opened_by });
    } else {
      out.push({
        tab: tab.tab,
        title: '',
        url: tab.appId ? `application ${tab.appId}` : use === 'local' ? '' : (tab.site ?? ''),
        active,
        opened_by,
        closed: use,
      });
    }
  }
  return out;
}

/** With a public model, whether a frame at this address is closed to the model (context.md 4.4). */
function frameClosed(ctx: Context, frameUrl: string): boolean {
  return agentFrameClosed(
    ctx.window,
    ctx.info.viewId,
    ctx.request.sessionId,
    ctx.request.tier,
    frameUrl
  );
}

/**
 * Refuse an act on or inside an application's own approval (context.md 4.6): only the person
 * answers what the application's own agent asks.
 */
async function refuseApproval(ctx: Context, node: Resolved): Promise<void> {
  if (!ctx.info.appId) return;
  const inside = await callOn<boolean>(
    ctx,
    node.objectId,
    node.sessionId,
    `function () {
      let el = this.nodeType === 1 ? this : this.parentElement;
      while (el) {
        if (el.closest && el.closest('[data-br-approval]')) return true;
        const root = el.getRootNode && el.getRootNode();
        el = root && root.host ? root.host : null;
      }
      return false;
    }`
  ).catch(() => true);
  if (inside) throw new OpFailure(APPROVAL_REFUSAL, { error_kind: 'application_approval' });
}

/** The same for keys while the keyboard focus is in an application's approval. */
async function refuseFocusInApproval(ctx: Context): Promise<void> {
  if (!ctx.info.appId) return;
  const world = await worldFor(ctx, 'main');
  const result = await ctx.state.cdp
    .send<{ result: { value?: boolean } }>('Runtime.evaluate', {
      expression: `(() => {
        let el = document.activeElement;
        while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
        while (el) {
          if (el.closest && el.closest('[data-br-approval]')) return true;
          const root = el.getRootNode && el.getRootNode();
          el = root && root.host ? root.host : null;
        }
        return false;
      })()`,
      contextId: world,
      returnByValue: true,
    })
    .catch(() => ({ result: { value: true } }));
  if (result.result.value !== false) {
    throw new OpFailure(APPROVAL_REFUSAL, { error_kind: 'application_approval' });
  }
}

/** Collect every frame's accessibility tree and DOM facts. */
async function collectFrames(ctx: Context): Promise<Map<string, SnapshotFrame>> {
  const frames = new Map<string, SnapshotFrame>();
  const cdp = ctx.state.cdp;
  const { facts: mainDom, closed } = await domFacts(ctx, undefined);
  const tree = await cdp.send<{ frameTree: FrameTreeNode }>('Page.getFrameTree');
  const mainId = tree.frameTree.frame.id;
  const visit = async (node: FrameTreeNode) => {
    const isMain = node.frame.id === mainId;
    const key = isMain ? 'main' : node.frame.id;
    if (!isMain && cdp.frameSessions.has(node.frame.id)) return;
    // With a public model a frame of a site the rule closes is left out, with what it holds.
    if (!isMain && frameClosed(ctx, node.frame.url)) return;
    const ax = await cdp
      .send<{
        nodes: AXNode[];
      }>('Accessibility.getFullAXTree', isMain ? {} : { frameId: node.frame.id })
      .catch(() => null);
    if (!isMain) ctx.state.frameUrls.set(key, node.frame.url);
    if (ax) {
      const found = await protectedFields(
        ctx,
        key,
        closed.filter((field) => (field.frameId ?? mainId) === node.frame.id),
        ax.nodes
      );
      await hideHeldInTree(ctx, key, ax.nodes, found, mainDom);
      frames.set(key, {
        frameKey: key,
        url: node.frame.url,
        title: isMain ? ctx.contents.getTitle() : (node.frame.name ?? ''),
        nodes: ax.nodes,
        dom: mainDom,
        fields: found && found.fields,
      });
    }
    for (const child of node.childFrames ?? []) await visit(child);
  };
  await visit(tree.frameTree);
  // Out-of-process frames (cross-site iframes) through their own sessions, one level deep.
  for (const [frameId, sessionId] of cdp.frameSessions) {
    const childTree = await cdp
      .send<{ frameTree: FrameTreeNode }>('Page.getFrameTree', {}, sessionId)
      .catch(() => null);
    if (!childTree || frameClosed(ctx, childTree.frameTree.frame.url)) continue;
    ctx.state.frameUrls.set(frameId, childTree.frameTree.frame.url);
    const ax = await cdp
      .send<{ nodes: AXNode[] }>('Accessibility.getFullAXTree', {}, sessionId)
      .catch(() => null);
    if (!ax) continue;
    const dom = await domFacts(ctx, sessionId);
    const found = await protectedFields(ctx, frameId, dom.closed, ax.nodes);
    await hideHeldInTree(ctx, frameId, ax.nodes, found, dom.facts);
    frames.set(frameId, {
      frameKey: frameId,
      url: childTree?.frameTree.frame.url ?? '',
      title: '',
      nodes: ax.nodes,
      dom: dom.facts,
      fields: found && found.fields,
    });
  }
  return frames;
}

/** By backend node id: the protected fields of a frame, and where it draws what they hold. */
type FrameFields = {
  fields: Map<number, FieldAnswer>;
  /** What to read there instead; null for a text that only has the value in it. */
  drawn: Map<number, string | null>;
};

const TYPED_ROLES = new Set(['textbox', 'searchbox', 'spinbutton', 'combobox']);

/**
 * The protected fields of one frame, for a snapshot: the whole document's by one scan, and each
 * field inside a closed shadow root on its own, which also makes the rule watch that root from now
 * on. A field whose name in the accessibility tree asks for a secret is asked about once more with
 * that name, which the page's own rule may not have found. Null when the frame did not answer.
 */
async function protectedFields(
  ctx: Context,
  frameKey: string,
  closed: ClosedField[],
  nodes: AXNode[]
): Promise<FrameFields | null> {
  const { cdp } = ctx.state;
  const sessionId = sessionForFrame(ctx, frameKey);
  const fields = new Map<number, FieldAnswer>();
  try {
    for (const { backendNodeId } of closed) {
      const element = await resolveNodeObject(ctx, frameKey, backendNodeId);
      const field = element ? await protectedAt(ctx, element, sessionId) : 'unknown';
      if (field) fields.set(backendNodeId, field);
    }
    for (const node of nodes) {
      const name = String(node.name?.value ?? '');
      const asks = node.backendDOMNodeId !== undefined && WORD_RULE.label(name);
      if (!asks || !TYPED_ROLES.has(String(node.role?.value ?? ''))) continue;
      const element = await resolveNodeObject(ctx, frameKey, node.backendDOMNodeId!);
      if (element) await protectedAt(ctx, element, sessionId, name);
    }
    const contextId = await worldFor(ctx, frameKey);
    const scan = await cdp.send<{ result: { objectId?: string } }>(
      'Runtime.evaluate',
      {
        expression: `(() => { const rule = ${PROTECTED_FIELD_WORLD}; return { ...rule.scan(), ...rule.drawn() }; })()`,
        contextId,
        returnByValue: false,
      },
      sessionId
    );
    const objectId = scan.result.objectId;
    if (!objectId) return null;
    const { answers, says } = await callOn<{
      answers: ProtectedField[];
      says: Array<string | null>;
    }>(
      ctx,
      objectId,
      sessionId,
      'function () { return { answers: this.fields, says: this.says }; }'
    );
    if (!Array.isArray(answers) || !Array.isArray(says)) return null;
    /** One list of nodes by backend id, with what was answered about each. */
    const byNode = async <T>(list: 'elements' | 'nodes', about: T[], into: Map<number, T>) => {
      if (about.length === 0) return true;
      const held = await cdp.send<{ result: { objectId?: string } }>(
        'Runtime.callFunctionOn',
        {
          objectId,
          functionDeclaration: `function () { return this.${list}; }`,
          returnByValue: false,
        },
        sessionId
      );
      const items = await itemsOf(cdp, held.result.objectId!, sessionId);
      if (items.length !== about.length) return false;
      for (const [index, item] of items.entries()) {
        const described = await cdp.send<{ node: { backendNodeId: number } }>(
          'DOM.describeNode',
          { objectId: item },
          sessionId
        );
        into.set(described.node.backendNodeId, about[index]);
      }
      return true;
    };
    const drawn = new Map<number, string | null>();
    if (!(await byNode<FieldAnswer>('elements', answers, fields))) return null;
    if (!(await byNode('nodes', says, drawn))) return null;
    return { fields, drawn };
  } catch (error) {
    if (ctx.signal.aborted) throw error;
    return null;
  }
}

type FrameTreeNode = {
  frame: { id: string; url: string; name?: string };
  childFrames?: FrameTreeNode[];
};

type DomNode = {
  nodeId?: number;
  backendNodeId: number;
  nodeType: number;
  nodeName: string;
  localName?: string;
  nodeValue?: string;
  attributes?: string[];
  children?: DomNode[];
  shadowRoots?: DomNode[];
  contentDocument?: DomNode;
  frameId?: string;
  shadowRootType?: string;
};

const ICON_CLASS =
  /^(?:fa[srlbd]?|bi|icon|glyphicon|mdi|ti|ri|lucide|octicon|material-icons)[-_](.+)$/i;
const HINTED_TAGS = new Set(['a', 'button', 'summary', 'select', 'input']);

function attrs(node: DomNode): Record<string, string> {
  const out: Record<string, string> = {};
  const list = node.attributes ?? [];
  for (let i = 0; i + 1 < list.length; i += 2) out[list[i].toLowerCase()] = list[i + 1];
  return out;
}

/** Short hints from an element's subtree: an image's alt, an icon's name, a select's options. */
function subtreeHints(node: DomNode): Pick<DomFacts, 'imgAlt' | 'iconHint' | 'options'> {
  const out: Pick<DomFacts, 'imgAlt' | 'iconHint' | 'options'> = {};
  const options: string[] = [];
  const stack: Array<{ node: DomNode; depth: number }> = [{ node, depth: 0 }];
  while (stack.length > 0) {
    const { node: current, depth } = stack.pop()!;
    if (current.nodeType === 1) {
      const tag = (current.localName ?? current.nodeName).toLowerCase();
      const a = attrs(current);
      if (!out.imgAlt && tag === 'img' && a.alt) out.imgAlt = a.alt;
      if (!out.iconHint) {
        if (a['data-icon']) out.iconHint = a['data-icon'];
        else if ((tag === 'svg' || tag === 'i' || tag === 'span') && a['aria-label'])
          out.iconHint = a['aria-label'];
        else {
          for (const token of (a.class ?? '').split(/\s+/)) {
            const match = ICON_CLASS.exec(token);
            if (match && !/^(solid|regular|light|brands|icon|lg|sm|xs|fw|\dx)$/i.test(match[1])) {
              out.iconHint = match[1];
              break;
            }
          }
        }
        if (!out.iconHint && tag === 'title' && depth > 0) {
          const text = (current.children ?? [])
            .map((child) => child.nodeValue ?? '')
            .join('')
            .trim();
          if (text) out.iconHint = text;
        }
      }
      if (tag === 'option' && options.length < 60) {
        const text = (current.children ?? [])
          .map((child) => child.nodeValue ?? '')
          .join('')
          .trim();
        options.push(text || a.value || '');
      }
    }
    if (depth < 5) {
      // Reversed, so the stack visits children in document order (option order matters).
      const children = current.children ?? [];
      for (let i = children.length - 1; i >= 0; i -= 1)
        stack.push({ node: children[i], depth: depth + 1 });
    }
  }
  if (options.length > 0) out.options = options;
  return out;
}

async function domFacts(
  ctx: Context,
  sessionId: string | undefined
): Promise<{ facts: Map<number, DomFacts>; closed: ClosedField[] }> {
  const facts = new Map<number, DomFacts>();
  const document = await ctx.state.cdp
    .send<{ root: DomNode }>('DOM.getDocument', { depth: -1, pierce: true }, sessionId)
    .catch(() => null);
  if (!document) return { facts, closed: [] };
  // The same walk records the element tree the drag affordances are judged on (AD-17).
  const dragNodes = new Map<number, DragDomNode>();
  const order: number[] = [];
  const backendOf = new Map<number, number>();
  const stack: Array<{ node: DomNode; parent?: number }> = [{ node: document.root }];
  while (stack.length > 0) {
    const { node, parent } = stack.pop()!;
    if (node.nodeId !== undefined) backendOf.set(node.nodeId, node.backendNodeId);
    let here = parent;
    if (node.nodeType === 1) {
      const tag = (node.localName ?? node.nodeName).toLowerCase();
      const attributes = attrs(node);
      const entry: DomFacts = { tag, attributes };
      if (node.frameId) entry.frameId = node.frameId;
      if (HINTED_TAGS.has(tag) || attributes.role || attributes.tabindex !== undefined) {
        Object.assign(entry, subtreeHints(node));
      }
      facts.set(node.backendNodeId, entry);
      const parts: Array<string | number> = [];
      for (const child of node.children ?? []) {
        if (child.nodeType === 1) parts.push(child.backendNodeId);
        else if (child.nodeType === 3 && child.nodeValue) parts.push(child.nodeValue);
      }
      dragNodes.set(node.backendNodeId, {
        backendNodeId: node.backendNodeId,
        parent,
        tag,
        attributes,
        parts,
      });
      order.push(node.backendNodeId);
      here = node.backendNodeId;
    }
    // Pushed in reverse, so the stack visits in document order. A shadow root or a frame's
    // document starts a new tree: an inherited cursor does not cross into it.
    if (node.contentDocument) stack.push({ node: node.contentDocument });
    for (const root of [...(node.shadowRoots ?? [])].reverse()) stack.push({ node: root });
    const children = node.children ?? [];
    for (let i = children.length - 1; i >= 0; i -= 1)
      stack.push({ node: children[i], parent: here });
  }
  const cursor = new Set<number>();
  if (document.root.nodeId !== undefined) {
    const matched = await ctx.state.cdp
      .send<{ nodeIds: number[] }>(
        'DOM.getNodesForSubtreeByStyle',
        {
          nodeId: document.root.nodeId,
          computedStyles: DRAG_CURSORS.map((value) => ({ name: 'cursor', value })),
          pierce: true,
        },
        sessionId
      )
      .catch(() => ({ nodeIds: [] as number[] }));
    for (const nodeId of matched.nodeIds) {
      const backend = backendOf.get(nodeId);
      if (backend !== undefined) cursor.add(backend);
    }
  }
  for (const [backendNodeId, mark] of markDragAffordances(dragNodes, order, cursor)) {
    const entry = facts.get(backendNodeId);
    if (entry) entry.drag = mark;
  }
  return { facts, closed: fieldsInClosedRoots(document.root) };
}

async function opSnapshot(ctx: Context): Promise<BrowserAgentResult> {
  const args = ctx.request.args as {
    interactive_only?: boolean;
    max_depth?: number | null;
    scope?: { ref?: string; selector?: string } | null;
    include_urls?: boolean;
    max_chars?: number;
  };
  const frames = await collectFrames(ctx);
  let scope: { frameKey: string; backendNodeId: number } | undefined;
  if (args.scope?.ref) {
    const node = await resolveRef(ctx, args.scope.ref);
    scope = { frameKey: node.target.frameKey, backendNodeId: node.target.backendNodeId };
  } else if (args.scope?.selector) {
    await refuseValueSelector(ctx, args.scope.selector);
    const doc = await ctx.state.cdp.send<{ root: { nodeId: number } }>('DOM.getDocument', {
      depth: 0,
    });
    const found = await ctx.state.cdp
      .send<{
        nodeId: number;
      }>('DOM.querySelector', { nodeId: doc.root.nodeId, selector: args.scope.selector })
      .catch(() => ({ nodeId: 0 }));
    if (!found.nodeId)
      throw new OpFailure(`Nothing on the page matches ${JSON.stringify(args.scope.selector)}.`);
    const described = await ctx.state.cdp.send<{ node: { backendNodeId: number } }>(
      'DOM.describeNode',
      {
        nodeId: found.nodeId,
      }
    );
    scope = { frameKey: 'main', backendNodeId: described.node.backendNodeId };
  }
  const maxChars = Math.min(40_000, Math.max(1_000, Number(args.max_chars) || 12_000));
  const result = buildSnapshot(
    frames,
    {
      interactiveOnly: args.interactive_only !== false,
      maxDepth: typeof args.max_depth === 'number' ? args.max_depth : undefined,
      includeUrls: args.include_urls === true,
      maxChars,
      scope,
    },
    (target) => ctx.state.refs.assign(target)
  );
  if (result.scopeMissing)
    throw new OpFailure('That element is not in the accessibility tree (it may be hidden).');
  const title = await hideHeldIn(ctx, 'main', ctx.contents.getTitle());
  const owner = ctx.info.openedBy === 'agent' ? 'opened by Biorouter' : 'opened by the person';
  const header = [
    `Page: ${title.replace(/\s+/g, ' ').slice(0, 300)}  ${agentBrowserTab(ctx.window, ctx.info.viewId)?.url ?? ''}`,
    `Tab ${tabName(ctx.info)}, ${owner}. References last until this page navigates.`,
  ].join('\n');
  const fitted = fitText(`${header}\n${result.text}`, maxChars + header.length + 1);
  return {
    ok: true,
    detail: `took a snapshot with ${result.refCount} references`,
    data: { snapshot: fitted.text, truncated: result.truncated || fitted.cut },
  };
}

async function opRead(ctx: Context): Promise<BrowserAgentResult> {
  const maxChars = Math.min(40_000, Math.max(500, Number(ctx.request.args.max_chars) || 20_000));
  let value: { text: string; truncated: boolean } | undefined;
  if (typeof ctx.request.args.ref === 'string') {
    const node = await resolveRef(ctx, ctx.request.args.ref);
    value = await callOn(ctx, node.objectId, node.sessionId, READ_AS_MARKDOWN_FUNCTION, [maxChars]);
  } else {
    const executionContextId = await worldFor(ctx, 'main');
    const result = await ctx.state.cdp.send<{
      result: { value?: { text: string; truncated: boolean } };
      exceptionDetails?: { text?: string };
    }>('Runtime.callFunctionOn', {
      functionDeclaration: READ_AS_MARKDOWN_FUNCTION,
      executionContextId,
      arguments: [{ value: maxChars }],
      returnByValue: true,
    });
    if (result.exceptionDetails) throw new OpFailure('The page text could not be read.');
    value = result.result.value;
  }
  const fitted = fitText(value?.text ?? '', maxChars);
  return {
    ok: true,
    detail: `read ${fitted.text.length} characters`,
    data: { content: fitted.text, truncated: Boolean(value?.truncated) || fitted.cut },
  };
}

async function opScreenshot(ctx: Context): Promise<BrowserAgentResult> {
  const cdp = ctx.state.cdp;
  let params: Record<string, unknown> = { format: 'png' };
  let what = 'the visible page';
  if (typeof ctx.request.args.ref === 'string') {
    const node = await resolveRef(ctx, ctx.request.args.ref);
    // Looking never moves a page the person opened; the clip reaches beyond the viewport.
    if (ctx.info.openedBy === 'agent') {
      await cdp
        .send(
          'DOM.scrollIntoViewIfNeeded',
          { backendNodeId: node.target.backendNodeId },
          node.sessionId
        )
        .catch(() => undefined);
    }
    const quads = await cdp.send<{ quads: number[][] }>(
      'DOM.getContentQuads',
      { backendNodeId: node.target.backendNodeId },
      node.sessionId
    );
    const box = boxOfQuads(quads.quads);
    if (!box || box.width < 1 || box.height < 1)
      throw new OpFailure(`${node.target.ref} has no size on the page.`);
    const metrics = await cdp.send<{ cssVisualViewport: { pageX: number; pageY: number } }>(
      'Page.getLayoutMetrics'
    );
    params = {
      format: 'png',
      captureBeyondViewport: true,
      clip: {
        x: box.x + node.offset.x + metrics.cssVisualViewport.pageX,
        y: box.y + node.offset.y + metrics.cssVisualViewport.pageY,
        width: Math.min(box.width, 4_000),
        height: Math.min(box.height, FULL_PAGE_MAX_CSS_HEIGHT),
        scale: 1,
      },
    };
    what = node.label;
  } else if (ctx.request.args.full_page === true) {
    const metrics = await cdp.send<{ cssContentSize: { width: number; height: number } }>(
      'Page.getLayoutMetrics'
    );
    params = {
      format: 'png',
      captureBeyondViewport: true,
      clip: {
        x: 0,
        y: 0,
        width: Math.min(metrics.cssContentSize.width, 4_000),
        height: Math.min(metrics.cssContentSize.height, FULL_PAGE_MAX_CSS_HEIGHT),
        scale: 1,
      },
    };
    what =
      metrics.cssContentSize.height > FULL_PAGE_MAX_CSS_HEIGHT
        ? `the page's first ${FULL_PAGE_MAX_CSS_HEIGHT} CSS pixels`
        : 'the whole page';
  }
  const pageRevision = () =>
    ctx.copy ? ctx.copy.revision : panelPageRevision(ctx.window, ctx.info.viewId);
  const size = ctx.copy
    ? { width: ctx.copy.width, height: ctx.copy.height }
    : panelPageSize(ctx.window, ctx.info.viewId);
  const revision = pageRevision();
  // Protected fields draw nothing in any picture, the agent's own tabs included, and with a
  // public model a frame of a closed site is hidden (context.md 4.4).
  const picture =
    size && size.width >= 1 && size.height >= 1
      ? await guardedPicture(cdp, {
          tier: ctx.request.tier,
          closedFrame: (frameUrl) => frameClosed(ctx, frameUrl),
          deadlineMs: Math.max(0, Math.min(6_000, ctx.deadline - Date.now() - 500)),
          params,
        })
      : null;
  if (!picture || revision !== pageRevision()) {
    throw new OpFailure(
      `${tabName(ctx.info)} could not be pictured safely. Read its text or structure instead.`,
      { error_kind: 'no_capture' }
    );
  }
  let png: Buffer = Buffer.from(picture);
  if (ctx.deps.resizePng) {
    png =
      ctx.request.args.full_page === true
        ? ctx.deps.resizePng(png, 1_200, 16_000)
        : ctx.deps.resizePng(png, VIEWPORT_LONG_SIDE, VIEWPORT_LONG_SIDE);
  }
  const path = await ctx.deps.writeScreenshot(png);
  return { ok: true, detail: `captured ${what}`, data: { screenshot_path: path } };
}

async function opScroll(ctx: Context): Promise<BrowserAgentResult> {
  const direction = ctx.request.args.direction as 'up' | 'down' | 'left' | 'right' | null;
  const ref = ctx.request.args.ref as string | null;
  let node: Resolved | null = null;
  if (ref) {
    node = await resolveRef(ctx, ref);
    await ctx.state.cdp
      .send(
        'DOM.scrollIntoViewIfNeeded',
        { backendNodeId: node.target.backendNodeId },
        node.sessionId
      )
      .catch(() => undefined);
    if (!direction)
      return { ok: true, detail: `scrolled ${node.target.ref} ${node.label} into view` };
  }
  const viewport = await viewportOf(ctx);
  const amount =
    Number(ctx.request.args.amount) ||
    Math.round(
      (direction === 'left' || direction === 'right' ? viewport.width : viewport.height) * 0.8
    );
  let point = { x: viewport.width / 2, y: viewport.height / 2 };
  if (node) {
    const quads = await ctx.state.cdp.send<{ quads: number[][] }>(
      'DOM.getContentQuads',
      { backendNodeId: node.target.backendNodeId },
      node.sessionId
    );
    const inner = clickPoint(quads.quads, await viewportOf(ctx, node.sessionId));
    if (inner) point = { x: inner.x + node.offset.x, y: inner.y + node.offset.y };
  }
  const deltaX = direction === 'left' ? -amount : direction === 'right' ? amount : 0;
  const deltaY = direction === 'up' ? -amount : direction === 'down' ? amount : 0;
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    await dispatchMouse(ctx, 'mouseWheel', point, { deltaX, deltaY });
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
  }
  await delay(250, ctx.signal);
  return {
    ok: true,
    detail: `scrolled ${direction} ${amount} px${node ? ` inside ${node.label}` : ''}`,
  };
}

async function opHover(ctx: Context): Promise<BrowserAgentResult> {
  const node = await resolveRef(ctx, ctx.request.args.ref);
  const facts = await factsOf(ctx, node);
  const point = await actionablePoint(ctx, node, facts, false);
  const hide = await highlight(ctx, node);
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    await dispatchMouse(ctx, 'mouseMoved', point);
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
    await hide();
  }
  await delay(200, ctx.signal);
  return { ok: true, detail: `hovered ${node.label}` };
}

function globToRegExp(pattern: string): RegExp {
  const escaped = pattern.replace(/[.+?^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*');
  return new RegExp(escaped);
}

async function opWait(ctx: Context): Promise<BrowserAgentResult> {
  const args = ctx.request.args as {
    text?: string | null;
    ref?: string | null;
    state?: string | null;
    url?: string | null;
    load?: string | null;
    time_ms?: number | null;
    timeout_ms?: number;
  };
  if (args.time_ms && !args.text && !args.ref && !args.url && !args.load) {
    await delay(Math.min(60_000, args.time_ms), ctx.signal);
    return { ok: true, detail: `waited ${args.time_ms} ms` };
  }
  const timeout = Math.min(60_000, Math.max(100, Number(args.timeout_ms) || 10_000));
  const until = Math.min(Date.now() + timeout, ctx.deadline - 500);
  const want = args.state ?? 'visible';
  const condition = async (): Promise<boolean> => {
    if (args.url) {
      const url = ctx.contents.getURL();
      if (!(url.includes(args.url) || globToRegExp(args.url).test(url))) return false;
    }
    if (args.load) {
      if (args.load === 'load' && ctx.contents.isLoading()) return false;
      if (args.load === 'domcontentloaded') {
        const ready = await readyState(ctx.state);
        if (ready === 'loading') return false;
      }
    }
    if (args.text && (await pageShows(ctx, args.text, false)) !== 'yes') return false;
    if (args.ref) {
      let node: Resolved | null = null;
      try {
        node = await resolveRef(ctx, args.ref);
      } catch {
        node = null;
      }
      if (want === 'detached') return node === null;
      if (!node) return false;
      const facts = await factsOf(ctx, node).catch(() => null);
      if (!facts) return want === 'hidden';
      const quads = await ctx.state.cdp
        .send<{
          quads: number[][];
        }>('DOM.getContentQuads', { backendNodeId: node.target.backendNodeId }, node.sessionId)
        .catch(() => ({ quads: [] as number[][] }));
      const visible = checkElement(facts, boxOfQuads(quads.quads), false, node.target.ref).ok;
      if (want === 'visible' && !visible) return false;
      if (want === 'hidden' && visible) return false;
      if (want === 'enabled' && facts.disabled) return false;
      if (want === 'disabled' && !facts.disabled) return false;
    }
    return true;
  };
  while (Date.now() < until) {
    // Each pass gets fresh isolated worlds: a navigation ends the old ones.
    ctx.worlds.clear();
    if (await condition().catch(() => false)) {
      return { ok: true, detail: 'the condition was met' };
    }
    await delay(250, ctx.signal);
  }
  throw new OpFailure(`Waited ${timeout} ms and the condition was not met.`);
}

async function opClick(ctx: Context): Promise<BrowserAgentResult> {
  const node = await resolveRef(ctx, ctx.request.args.ref);
  const facts = await factsOf(ctx, node);
  // A plain same-site link stays free on the agent's own tabs; on the person's every click is an
  // act (context.md 4.5), refused before this is reached.
  if (ctx.request.grant !== 'act' && !(ctx.info.openedBy === 'agent' && isPlainLinkClick(facts))) {
    // Nothing has happened: the daemon asks the person for the act grant and sends this again.
    return {
      ok: false,
      detail: `clicking ${node.label} needs the permission to act on websites`,
      data: { needs_act_grant: true },
    };
  }
  const point = await actionablePoint(ctx, node, facts, true);
  const hide = await highlight(ctx, node);
  const before = ctx.state.mainNavigations;
  const stopDownloads = withDownloads(ctx);
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    await clickNode(ctx, node, facts, point);
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
    await hide();
  }
  try {
    const navigated = ctx.state.dialog ? false : await afterAction(ctx, before);
    return {
      ok: true,
      detail: `clicked ${node.label}`,
      data: { navigated, refs_invalidated: navigated },
    };
  } finally {
    stopDownloads();
  }
}

/** Focus the element, or stop when leaving the field before it opened a dialog. */
async function focusNode(ctx: Context, node: Resolved): Promise<void> {
  await answerOrDialog(ctx, callOn(ctx, node.objectId, node.sessionId, FOCUS_FUNCTION));
  if (ctx.state.dialog) throw dialogFailure(ctx.state.dialog);
}

/**
 * The focused element just before input goes to it: `node`, something inside it or the editor
 * around it, and still an ordinary field. A page can move the focus the moment a field gets it.
 */
async function focusedFor(ctx: Context, node: Resolved): Promise<FocusedElement> {
  const focused = await focusedElement(ctx);
  if (focused === 'unknown') throw protectedFailure('type', node.target.name, 'unknown');
  if (focused?.field) {
    const same = focused.backendNodeId === node.target.backendNodeId;
    const name = same ? node.target.name : await nameOf(ctx, focused);
    throw protectedFailure('type', name, focused.field);
  }
  const related =
    focused !== null &&
    focused.frameKey === node.target.frameKey &&
    (focused.backendNodeId === node.target.backendNodeId ||
      (await callOn<boolean>(ctx, focused.objectId, focused.sessionId, CONTAINS_FUNCTION, [
        { objectId: node.objectId },
      ])) ||
      (await callOn<boolean>(ctx, node.objectId, node.sessionId, CONTAINS_FUNCTION, [
        { objectId: focused.objectId },
      ])));
  if (!related) {
    throw new OpFailure(
      `The page did not keep the focus in ${node.label}, so nothing was typed. A message or a dialog may have opened: take a browser_snapshot.`
    );
  }
  return focused;
}

/** Sets a value the browser would otherwise ask for with a picker, after asking the rule once more. */
const SET_VALUE_FUNCTION = `function (value) {
  if (${PROTECTED_FIELD_WORLD}.check(this)) return 'protected';
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  setter.call(this, value);
  this.dispatchEvent(new Event('input', { bubbles: true }));
  this.dispatchEvent(new Event('change', { bubbles: true }));
  return 'set';
}`;

/** "; the page shows ..." when the field does not hold what was written, else nothing. */
function changedNote(now: string | null, wrote: string): string {
  const same = (text: string) => text.replace(/\r\n?/g, '\n').trim();
  if (now === null || same(now) === same(wrote)) return '';
  if (now === '')
    return ', but the field is empty now: the page did not take the value. Check the format it asks for';
  return `, but the page changed it to ${quoteValue(now)}. Check that it is right`;
}

async function opFill(ctx: Context): Promise<BrowserAgentResult> {
  const node = await resolveRef(ctx, ctx.request.args.ref);
  const facts = await factsOf(ctx, node);
  await refuseProtected(ctx, node, 'type');
  const value = String(ctx.request.args.value ?? '');
  if (facts.tag === 'select') throw new OpFailure(`${node.label} is a select; use browser_select.`);
  const fillable =
    facts.tag === 'textarea' ||
    facts.editable ||
    (facts.tag === 'input' && !UNFILLABLE_INPUT_TYPES.has(facts.type));
  if (!fillable) {
    throw new OpFailure(
      `${node.label} is not a text field. Use browser_click for buttons, checkboxes and radio buttons.`
    );
  }
  if (facts.readOnly) throw new OpFailure(`${node.label} is read-only.`);
  await moveOnTo(ctx, node, facts, true);
  const hide = await highlight(ctx, node);
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    await focusNode(ctx, node);
    if (facts.tag === 'input' && SET_VALUE_INPUT_TYPES.has(facts.type)) {
      stopIfAborted(ctx);
      const set = await answerOrDialog(
        ctx,
        callOn<string>(ctx, node.objectId, node.sessionId, SET_VALUE_FUNCTION, [value])
      );
      if (set === 'protected') await refuseProtected(ctx, node, 'type');
    } else {
      await callOn(
        ctx,
        node.objectId,
        node.sessionId,
        `function () {
          if (typeof this.select === 'function' && (this.tagName === 'INPUT' || this.tagName === 'TEXTAREA')) { this.select(); return; }
          const range = document.createRange(); range.selectNodeContents(this);
          const selection = getSelection(); selection.removeAllRanges(); selection.addRange(range);
        }`
      );
      const at = await focusedFor(ctx, node);
      if (value) {
        await insertInto(ctx, at, value);
      } else {
        await untilDialog(
          ctx,
          pressStroke(ctx, { key: 'Backspace', code: 'Backspace', keyCode: 8, modifiers: 0 })
        );
      }
    }
    ctx.state.edited = {
      frameKey: node.target.frameKey,
      backendNodeId: node.target.backendNodeId,
    };
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
    await hide();
  }
  return {
    ok: true,
    detail: `filled ${node.label}${changedNote(await readBack(ctx, node), value)}`,
  };
}

/** Whether `this`, in the page's own document, still has the focus and is still ordinary. */
const STILL_ORDINARY_FUNCTION = `function () {
  if (!this.isConnected || this.getRootNode().activeElement !== this) return false;
  return !${PROTECTED_FIELD_WORLD}.check(this);
}`;

/** Whether the next character still goes where the last one went. */
async function stillThere(ctx: Context, at: FocusedElement): Promise<boolean> {
  // In a frame the focus can move to the page around it, which only the slow way sees.
  if (at.frameKey !== 'main') return false;
  return callOn<boolean>(ctx, at.objectId, at.sessionId, STILL_ORDINARY_FUNCTION).catch(
    () => false
  );
}

async function opType(ctx: Context): Promise<BrowserAgentResult> {
  const text = String(ctx.request.args.text ?? '');
  const characters = [...text];
  if (characters.includes('\t')) {
    throw new OpFailure(
      'browser_type cannot type a Tab. Type this field, then use browser_press Tab to go to the next one.'
    );
  }
  let label = 'the focused element';
  let node: Resolved | null = null;
  if (typeof ctx.request.args.ref === 'string') {
    node = await resolveRef(ctx, ctx.request.args.ref);
    const facts = await factsOf(ctx, node);
    await refuseProtected(ctx, node, 'type');
    await moveOnTo(ctx, node, facts, true);
    await focusNode(ctx, node);
    label = node.label;
  } else {
    await refuseFocusInApproval(ctx);
  }
  let at = await focusedElement(ctx);
  if (at === 'unknown') throw protectedFailure('type', node?.target.name ?? '', 'unknown');
  if (at?.field) throw protectedFailure('type', await nameOf(ctx, at), at.field);
  if (!node && at && at.frameKey !== 'main') {
    throw new OpFailure(
      'The focused element is inside a frame. Pass ref so the field can be checked before typing.'
    );
  }
  const before = ctx.state.mainNavigations;
  const first = at;
  let typed = 0;
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    for (const char of characters) {
      stopIfAborted(ctx);
      if (typed > 0 && at && !(await stillThere(ctx, at))) {
        const now = await focusedElement(ctx);
        const soFar = `Typed ${typed} of ${characters.length} characters into ${label}, then stopped: `;
        if (now === null) {
          throw new OpFailure(
            `${soFar}the page took the focus away. Take a browser_snapshot before going on.`
          );
        }
        if (now === 'unknown' || now.field) {
          const name = now === 'unknown' ? '' : await nameOf(ctx, now);
          throw protectedFailure(
            'type',
            name,
            now === 'unknown' ? now : now.field!,
            `${soFar}the focus moved on. `
          );
        }
        at = now;
      }
      const stroke = strokeForCharacter(char);
      if (stroke.keyCode === 0) await insertText(ctx, char);
      else await untilDialog(ctx, pressStroke(ctx, stroke));
      typed += 1;
      if (ctx.state.dialog) break;
    }
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
  }
  const navigated = ctx.state.dialog ? false : await afterAction(ctx, before);
  let shows = '';
  if (first && !navigated) {
    ctx.state.edited = { frameKey: first.frameKey, backendNodeId: first.backendNodeId };
    const now = await readBack(ctx, first);
    if (now !== null) shows = `; it holds ${quoteValue(now)} now`;
  }
  const count = typed === characters.length ? `${typed}` : `${typed} of ${characters.length}`;
  return {
    ok: true,
    detail: `typed ${count} characters into ${label}${shows}`,
    data: { navigated, refs_invalidated: navigated },
  };
}

/** Whether a key may go to the focused element: any key to an ordinary one, else only a move. */
async function refuseKeyInProtected(ctx: Context, stroke: KeyStroke): Promise<void> {
  const focused = await focusedElement(ctx);
  if (focused === null || (focused !== 'unknown' && !focused.field)) return;
  const facts =
    focused === 'unknown'
      ? null
      : await callOn<ElementFacts>(
          ctx,
          focused.objectId,
          focused.sessionId,
          ELEMENT_FACTS_FUNCTION
        ).catch(() => null);
  // Nothing known about the field: only the keys that change none.
  if (facts ? onlyMoves(stroke, facts) : onlyMoves(stroke, { tag: 'select', type: '' })) return;
  throw protectedFailure(
    'press',
    focused === 'unknown' ? '' : await nameOf(ctx, focused),
    focused === 'unknown' ? focused : focused.field!
  );
}

async function opPress(ctx: Context): Promise<BrowserAgentResult> {
  const parsed = parseChord(String(ctx.request.args.key ?? ''), process.platform);
  if (!parsed.ok) throw new OpFailure(parsed.error);
  if (typeof ctx.request.args.ref === 'string') {
    const node = await resolveRef(ctx, ctx.request.args.ref);
    const facts = await factsOf(ctx, node);
    await moveOnTo(ctx, node, facts, false);
    await focusNode(ctx, node);
  } else {
    await refuseFocusInApproval(ctx);
  }
  const before = ctx.state.mainNavigations;
  const stopDownloads = withDownloads(ctx);
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    await refuseKeyInProtected(ctx, parsed.stroke);
    await untilDialog(ctx, pressStroke(ctx, parsed.stroke));
  } catch (error) {
    stopDownloads();
    throw error;
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
  }
  try {
    const navigated = ctx.state.dialog ? false : await afterAction(ctx, before);
    return {
      ok: true,
      detail: `pressed ${String(ctx.request.args.key)}`,
      data: { navigated, refs_invalidated: navigated },
    };
  } finally {
    stopDownloads();
  }
}

async function opSelect(ctx: Context): Promise<BrowserAgentResult> {
  const node = await resolveRef(ctx, ctx.request.args.ref);
  const facts = await factsOf(ctx, node);
  if (facts.tag !== 'select') {
    throw new OpFailure(
      `${node.label} is not a select element. Click it, then click the option you want.`
    );
  }
  await refuseProtected(ctx, node, 'select');
  await moveOnTo(ctx, node, facts, true);
  const values = (ctx.request.args.values as unknown[]).map(String).slice(0, 100);
  const hide = await highlight(ctx, node);
  let outcome: { chosen?: string[]; missing?: string; refused?: true } | undefined;
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    stopIfAborted(ctx);
    outcome = await answerOrDialog(
      ctx,
      callOn(
        ctx,
        node.objectId,
        node.sessionId,
        `function (values) {
        if (${PROTECTED_FIELD_WORLD}.check(this)) return { refused: true };
        const options = Array.from(this.options);
        const chosen = [];
        const picks = this.multiple ? values : values.slice(0, 1);
        const matches = [];
        for (const wanted of picks) {
          const option = options.find((o) => o.value === wanted) || options.find((o) => (o.label || o.textContent || '').trim() === wanted.trim());
          if (!option) return { missing: wanted };
          matches.push(option);
        }
        if (this.multiple) for (const o of options) o.selected = false;
        for (const option of matches) { option.selected = true; chosen.push((option.label || option.textContent || '').trim()); }
        this.dispatchEvent(new Event('input', { bubbles: true }));
        this.dispatchEvent(new Event('change', { bubbles: true }));
        return { chosen };
      }`,
        [values]
      )
    );
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
    await hide();
  }
  if (!outcome) {
    // The page asked something while it handled the choice, so its answer is not here yet.
    return {
      ok: true,
      detail: `chose ${values.map((v) => JSON.stringify(v)).join(', ')} in ${node.label}; the page opened a dialog about it`,
    };
  }
  if (outcome.refused) await refuseProtected(ctx, node, 'select');
  if (outcome.missing !== undefined) {
    throw new OpFailure(`${node.label} has no option ${JSON.stringify(outcome.missing)}.`);
  }
  const chosen = (await hideHeld(ctx, node.target.frameKey, outcome.chosen ?? [])) ?? [];
  return {
    ok: true,
    detail: `chose ${chosen.map((v) => JSON.stringify(v)).join(', ')} in ${node.label}`,
  };
}

const WORD_RULE = protectedWordRule(PROTECTED_WORDS);

/** A page's own prompt that asks for a password or code: its message is the only label it has. */
function asksForSecret(dialog: { type: string; message: string }): boolean {
  if (dialog.type !== 'prompt') return false;
  return Boolean(WORD_RULE.label(dialog.message) ?? WORD_RULE.description(dialog.message));
}

async function opDialog(ctx: Context): Promise<BrowserAgentResult> {
  const dialog = ctx.state.dialog;
  if (!dialog) throw new OpFailure('No dialog is open on this page.');
  const accept = ctx.request.args.accept === true;
  const promptText =
    typeof ctx.request.args.prompt_text === 'string' ? ctx.request.args.prompt_text : undefined;
  if (accept && promptText && asksForSecret(dialog)) {
    throw new OpFailure(
      'This dialog asks for a password or code, which only the person enters. Dismiss it with browser_dialog accept=false, or ask the person to answer it in the panel.',
      { error_kind: 'protected_field' }
    );
  }
  await ctx.state.cdp.send(
    'Page.handleJavaScriptDialog',
    { accept, ...(promptText !== undefined ? { promptText } : {}) },
    dialog.sessionId
  );
  ctx.state.dialog = null;
  const before = ctx.state.mainNavigations;
  const navigated = await afterAction(ctx, before);
  return {
    ok: true,
    detail: `${accept ? 'accepted' : 'dismissed'} the ${dialog.type} dialog`,
    data: { navigated, refs_invalidated: navigated },
  };
}

/**
 * Where a drag drops on `node`, without scrolling so the source stays where it was picked up:
 * inside its visible part, past the middle in the direction of travel from `from` (main
 * viewport coordinates), as `dropPointIn` decides. Null when no part of it is visible.
 */
async function dropPoint(
  ctx: Context,
  node: Resolved,
  from: Point
): Promise<{
  point: Point;
  local: Point;
  viewport: Awaited<ReturnType<typeof viewportOf>>;
} | null> {
  const quads = await ctx.state.cdp
    .send<{
      quads: number[][];
    }>('DOM.getContentQuads', { backendNodeId: node.target.backendNodeId }, node.sessionId)
    .catch(() => ({ quads: [] as number[][] }));
  const viewport = await viewportOf(ctx, node.sessionId);
  const local = dropPointIn(quads.quads, viewport, {
    x: from.x - node.offset.x,
    y: from.y - node.offset.y,
  });
  if (!local) return null;
  return { point: { x: local.x + node.offset.x, y: local.y + node.offset.y }, local, viewport };
}

/** Elements that host another document or a plugin, whose content a hit test cannot see. */
const FRAME_TAGS: ReadonlySet<string> = new Set(['iframe', 'frame', 'object', 'embed']);

function frameRefusal(where: string, act: 'drag' | 'drop'): string {
  const advice =
    act === 'drop'
      ? 'Drop on an @e reference inside the frame instead'
      : 'Drag an @e reference inside the frame instead';
  return `${where} is over a frame, whose content the browser cannot check before a ${act}. ${advice} (browser_snapshot lists them under the frame's line).`;
}

/**
 * A drag end (AD-17) must be an element the browser can check: never a protected field (a drop
 * types the dragged text into it, and dragging from one carries its value), and never a frame,
 * which hosts another document the checks cannot see into. A selector or text resolves in the
 * main document, so `iframe#pay` names the frame element itself, and its drop point would land
 * on whatever the frame shows there.
 */
async function refuseDragEnd(
  ctx: Context,
  facts: ElementFacts,
  node: Resolved,
  act: 'drag' | 'drop'
): Promise<void> {
  await refuseProtected(ctx, node, act);
  if (FRAME_TAGS.has(facts.tag)) {
    const advice =
      act === 'drop'
        ? 'Drop on an @e reference inside it instead'
        : 'Drag an @e reference inside it instead';
    throw new OpFailure(
      `${node.label} is a frame, whose content the browser cannot check before a ${act}. ${advice} (browser_snapshot lists them under the frame's line).`
    );
  }
}

/** The frame `node` lives in (the page's own when null), as a hit test reports a node's frame. */
async function frameIdOf(ctx: Context, node: Resolved | null): Promise<string | null> {
  if (node?.sessionId) return mainFrameId(ctx, node.sessionId).catch(() => null);
  if (node && node.target.frameKey !== 'main') return node.target.frameKey;
  return mainFrameId(ctx).catch(() => null);
}

/**
 * AD-17: what a drag presses or drops on at `local` must be something the browser can check.
 * `local` is in the viewport of `node`'s frame, or of the page when `node` is null (a drop at a
 * point). The point is hit tested (`DOM.getNodeForLocation`, `DOM.describeNode`, no page
 * script) and refused when it lands on a protected field, on a frame element, or on content of another frame than `node`'s: a container named as a drag end
 * (`#login-form`) gets a drop point past its middle, which may be the password field inside it.
 * `where` names the point in a refusal.
 */
async function refuseUncheckablePoint(
  ctx: Context,
  node: Resolved | null,
  local: Point,
  where: string,
  act: 'drag' | 'drop'
): Promise<void> {
  const sessionId = node?.sessionId;
  const viewport = await viewportOf(ctx, sessionId);
  const hit = await ctx.state.cdp
    .send<{ backendNodeId: number; frameId?: string }>(
      'DOM.getNodeForLocation',
      {
        x: Math.round(local.x + viewport.scrollX),
        y: Math.round(local.y + viewport.scrollY),
        includeUserAgentShadowDOM: false,
        ignorePointerEventsNone: true,
      },
      sessionId
    )
    .catch(() => null);
  // Fail closed: a point the browser cannot inspect might be a protected field or a frame.
  if (!hit) throw new OpFailure(uncheckablePointRefusal(where, act));
  const frame = await frameIdOf(ctx, node);
  const described = await ctx.state.cdp
    .send<{
      node: { nodeName?: string };
    }>('DOM.describeNode', { backendNodeId: hit.backendNodeId }, sessionId)
    .catch(() => null);
  if (!described) throw new OpFailure(uncheckablePointRefusal(where, act));
  const tag = (described?.node.nodeName ?? '').toLowerCase();
  if ((hit.frameId && frame && hit.frameId !== frame) || FRAME_TAGS.has(tag))
    throw new OpFailure(frameRefusal(where, act));
  const element = await resolveNodeObject(ctx, node?.target.frameKey ?? 'main', hit.backendNodeId);
  if (!element) throw new OpFailure(uncheckablePointRefusal(where, act));
  const field = await protectedAt(ctx, element, sessionId);
  if (field) {
    const frameKey = node?.target.frameKey ?? 'main';
    const name = await nameOf(ctx, { objectId: element, sessionId, frameKey });
    throw protectedFailure(act, name || where, field);
  }
}

/** The refusal for a drag point the browser could not inspect. */
function uncheckablePointRefusal(where: string, act: 'drag' | 'drop'): string {
  return `${where} could not be checked for a protected field or a frame, so the browser did not ${act} there. Take a new snapshot and name the ${act === 'drag' ? 'item' : 'drop target'} by an @e reference.`;
}

/** `point` (main viewport coordinates) in the viewport of `node`'s own frame. */
function localTo(node: Resolved, point: Point): Point {
  return { x: point.x - node.offset.x, y: point.y - node.offset.y };
}

/** Remembers where the source sits, in the isolated world (the page cannot see it). */
const REMEMBER_PLACE_FUNCTION = `function () {
  globalThis.__biorouterDragPlace = { parent: this.parentNode, prev: this.previousElementSibling, next: this.nextElementSibling };
}`;

/** Whether the page moved the source, and where it is now. */
const PLACE_NOW_FUNCTION = `function () {
  const was = globalThis.__biorouterDragPlace;
  if (!was) return null;
  if (!this.isConnected) return { state: 'gone' };
  if (this.parentNode === was.parent && this.previousElementSibling === was.prev && this.nextElementSibling === was.next) return { state: 'same' };
  ${NAMING}
  const label = (el) => {
    if (!el) return null;
    const implicit = { li: 'listitem', ul: 'list', ol: 'list', tr: 'row', td: 'cell', section: 'region' };
    const tag = el.tagName.toLowerCase();
    const role = (el.getAttribute('role') || implicit[tag] || tag).slice(0, 40);
    const name = without([el.getAttribute('aria-label') || wordsOf(el)])[0].slice(0, 60);
    return name ? '[' + role + '] "' + name.replace(/"/g, "'") + '"' : '[' + role + ']';
  };
  return { state: 'moved', after: label(this.previousElementSibling), into: this.parentNode === was.parent ? null : label(this.parentElement) };
}`;

/**
 * AD-17: drag one element and drop it on another or at a point, with page events only (the
 * gesture is `performDrag` in `drag.ts`). Each end is an @e reference or, in the main document,
 * the one visible element a CSS selector or text names (`resolveTarget`). The source passes
 * BB-13's checks (visible, enabled, stable, not covered); the destination must be visible
 * together with it and not covered at the drop point. Neither end may be a protected field or a
 * frame, and neither the press point nor the drop point
 * may land on such a field, on a frame, or in another frame than its end's
 * (`refuseUncheckablePoint`); the drop point is judged again just before a native drop, where
 * the page may have moved things since.
 */
async function opDrag(ctx: Context): Promise<BrowserAgentResult> {
  if (ctx.request.grant !== 'act') {
    return {
      ok: false,
      detail: 'dragging on a web page needs the permission to act',
      data: { needs_act_grant: true },
    };
  }
  const source = await resolveTarget(ctx, ctx.request.args.from);
  const sourceFacts = await factsOf(ctx, source);
  await refuseDragEnd(ctx, sourceFacts, source, 'drag');
  const from = await actionablePoint(ctx, source, sourceFacts, true);
  await refuseUncheckablePoint(
    ctx,
    source,
    localTo(source, from),
    `The press point on ${source.label}`,
    'drag'
  );
  let to: Point;
  let targetLabel: string;
  let locateTarget: (() => Promise<Point | null>) | undefined;
  let checkDrop: (at: Point) => Promise<void>;
  let hideTarget: () => Promise<void> = async () => undefined;
  if (ctx.request.args.to) {
    const target = await resolveTarget(ctx, ctx.request.args.to);
    if (
      target.target.frameKey === source.target.frameKey &&
      target.target.backendNodeId === source.target.backendNodeId
    ) {
      throw new OpFailure(
        `${source.label} is both the thing to drag and the place to drop it. Name a different destination.`
      );
    }
    await refuseDragEnd(ctx, await factsOf(ctx, target), target, 'drop');
    const drop = await dropPoint(ctx, target, from);
    if (!drop)
      throw new OpFailure(
        `${target.label} is not visible together with ${source.label}; scroll so both show, or drop at a point with to_x and to_y.`
      );
    const where = `The drop point on ${target.label}`;
    await refuseUncheckablePoint(ctx, target, drop.local, where, 'drop');
    const cover = await coverAt(ctx, target, drop.local, drop.viewport);
    if (cover) {
      throw new OpFailure(
        `${target.target.ref} ${target.label} is covered by ${cover} where the drop would land. Close or dismiss it first.`
      );
    }
    to = drop.point;
    targetLabel = target.label;
    checkDrop = (at) => refuseUncheckablePoint(ctx, target, localTo(target, at), where, 'drop');
    // Found again once the source is picked up; a new point that fails the checks is not taken.
    locateTarget = async () => {
      const again = await dropPoint(ctx, target, from);
      if (!again) return null;
      return refuseUncheckablePoint(ctx, target, again.local, where, 'drop').then(
        () => again.point,
        () => null
      );
    };
    hideTarget = await highlight(ctx, target);
  } else {
    const point = ctx.request.args.point as { x: number; y: number } | null;
    if (!point) throw new OpFailure('Pass to, or to_x and to_y.');
    const viewport = await viewportOf(ctx);
    if (point.x >= viewport.width || point.y >= viewport.height)
      throw new OpFailure(
        `(${point.x}, ${point.y}) is outside the visible page (${viewport.width} by ${viewport.height} CSS pixels).`
      );
    const where = `(${point.x}, ${point.y})`;
    await refuseUncheckablePoint(ctx, null, point, where, 'drop');
    to = { x: point.x, y: point.y };
    targetLabel = where;
    checkDrop = (at) => refuseUncheckablePoint(ctx, null, at, where, 'drop');
  }
  await callOn(ctx, source.objectId, source.sessionId, REMEMBER_PLACE_FUNCTION).catch(
    () => undefined
  );
  const hideSource = await highlight(ctx, source);
  const before = ctx.state.mainNavigations;
  let mechanism: string;
  try {
    await raceAbort(beginAgentInput(ctx.window, ctx.info.viewId), ctx.signal);
    const steps = Number(ctx.request.args.steps);
    mechanism = await performDrag(ctx.state.cdp, {
      from,
      to,
      steps: Number.isFinite(steps) && steps >= 1 ? steps : null,
      locateTarget,
      checkDrop,
      signal: ctx.signal,
    });
  } finally {
    endAgentInput(ctx.window, ctx.info.viewId);
    await hideSource();
    await hideTarget();
  }
  const navigated = await afterAction(ctx, before);
  let outcome = 'take a new snapshot to see whether the page accepted the drop';
  if (!navigated) {
    const place = await callOn<{
      state: 'gone' | 'same' | 'moved';
      after?: string | null;
      into?: string | null;
    } | null>(ctx, source.objectId, source.sessionId, PLACE_NOW_FUNCTION).catch(() => null);
    if (place?.state === 'moved') {
      const [into, after] = (await hideHeld(ctx, source.target.frameKey, [
        place.into ?? '',
        place.after ?? '',
      ])) ?? ['', ''];
      const where = into
        ? `into ${into}${after ? `, after ${after}` : ''}`
        : after
          ? `after ${after}`
          : place.into || place.after
            ? 'to another place'
            : 'to the start of its list';
      outcome = `the page moved it ${where}`;
    } else if (place?.state === 'same') {
      outcome =
        'it is still in the same place in the page (a drop zone may copy rather than move); take a new snapshot to see whether the page accepted the drop';
    } else if (place?.state === 'gone') {
      outcome = 'the page replaced it; take a new snapshot to see the result';
    }
  }
  return {
    ok: true,
    detail: `dragged ${source.label} to ${targetLabel} with ${mechanism}; ${outcome}`,
    data: { navigated, refs_invalidated: true },
  };
}

const PAGE_MUTATING_OPERATIONS = new Set([
  'open',
  'navigate',
  'screenshot',
  'scroll',
  'hover',
  'click',
  'fill',
  'type',
  'press',
  'select',
  'dialog',
  'drag',
]);

const OPERATIONS: Record<string, (ctx: Context) => Promise<BrowserAgentResult>> = {
  open: opOpen,
  navigate: opNavigate,
  snapshot: opSnapshot,
  read: opRead,
  screenshot: opScreenshot,
  scroll: opScroll,
  hover: opHover,
  wait: opWait,
  click: opClick,
  fill: opFill,
  type: opType,
  press: opPress,
  select: opSelect,
  dialog: opDialog,
  drag: opDrag,
};

/** What the operation's tab looks like now, for every result (BB-09). */
function tabFacts(ctx: Context, before: Set<string>): NonNullable<BrowserAgentResult['data']> {
  const info = agentBrowserTab(ctx.window, ctx.info.viewId);
  const opened = agentBrowserTabs(ctx.window, ctx.request.sessionId)
    .filter((tab) => !before.has(tab.viewId))
    .map((tab) => ({
      tab: tab.tab ?? 'a new tab',
      url: tab.hidden ? '' : tab.appId ? `application ${tab.appId}` : (tab.site ?? ''),
    }));
  const dialog = ctx.state.dialog;
  return {
    tab: info?.tab ?? ctx.info.tab ?? '',
    opened_by: info?.openedBy ?? ctx.info.openedBy,
    url: info?.url ?? '',
    title: info?.title ?? '',
    opened_tabs: opened,
    dialog: dialog
      ? {
          type: dialog.type,
          message: dialog.message,
          default_prompt: asksForSecret(dialog) ? undefined : dialog.defaultPrompt || undefined,
        }
      : null,
    download: ctx.state.download,
    person_interacted: (info?.personInputAt ?? 0) > ctx.startedAt,
  };
}

/**
 * The tab an operation runs on (context.md 3.6). `browser_open` uses the current tab only when
 * the agent opened it, else a new one: it never replaces a person's page. A named tab (`tab`)
 * becomes the current one. Without a name: the current tab, else the tab in front when it is a
 * page, else the newest tab the agent opened.
 */
function pickTab(window: BrowserWindow, request: BrowserAgentRequest): AgentTabInfo {
  const key = sessionKey(window, request.sessionId);
  const currentId = currentTabs.get(key);
  let current = currentId ? agentBrowserTab(window, currentId) : null;
  if (current && current.contents.isDestroyed()) current = null;
  const ownTabs = () =>
    agentBrowserTabs(window, request.sessionId).filter((tab) => tab.openedBy === 'agent');
  if (request.op === 'open') {
    if (request.args.new_tab === true || !current || current.openedBy !== 'agent') {
      const created = createAgentBrowserTab(window, request.sessionId);
      if (!created) throw new OpFailure('The browser could not open a tab in this window.');
      currentTabs.set(key, created.viewId);
      return created;
    }
    return current;
  }
  const named =
    request.tab ??
    (request.op === 'tabs' && typeof request.args.tab === 'string' ? request.args.tab : undefined);
  if (named) {
    const found = agentBrowserTabByPanelId(window, request.sessionId, named);
    if (!found) {
      throw new OpFailure(`${named} is not a web page or application here.`, {
        error_kind: 'needs_copy',
        tab: named,
      });
    }
    currentTabs.set(key, found.viewId);
    return found;
  }
  if (!current && request.front) {
    current = agentBrowserTabByPanelId(window, request.sessionId, request.front);
  }
  if (!current) {
    const own = ownTabs();
    current = own[own.length - 1] ?? null;
  }
  if (!current) {
    throw new OpFailure('No browser tab is open in this chat yet. Use browser_open first.', {
      error_kind: 'no_tab',
    });
  }
  currentTabs.set(key, current.viewId);
  return current;
}

/**
 * A call that names no tab works on the tab it worked on last; before there is one, on the tab in
 * front of the chat's panel, whatever it holds (a figure there is worked on in a copy), and only
 * then on the agent's newest tab.
 */
function withDefaultTab(window: BrowserWindow, request: BrowserAgentRequest): BrowserAgentRequest {
  if (request.tab || !request.front || request.op === 'open' || request.op === 'tabs') {
    return request;
  }
  const currentId = currentTabs.get(sessionKey(window, request.sessionId));
  const current = currentId ? agentBrowserTab(window, currentId) : null;
  if (current && !current.contents.isDestroyed()) return request;
  return { ...request, tab: request.front };
}

/** What a copy can do: it is a document, never a place to open, leave or answer a dialog in. */
const COPY_OPERATIONS = new Set([
  'snapshot',
  'read',
  'screenshot',
  'wait',
  'scroll',
  'hover',
  'click',
  'fill',
  'type',
  'press',
  'select',
  'drag',
]);

/**
 * One operation in a private copy (context.md 4.7). The copy sits in an off-screen window of its
 * own, so nothing the person sees moves; the act question is the same one, as on the person's
 * own tabs. A copy that was dropped or replaced meanwhile gives "That tab changed".
 */
async function runOnCopy(
  window: BrowserWindow,
  request: BrowserAgentRequest,
  copy: PanelCopy,
  deps: DriverDeps
): Promise<BrowserAgentResult> {
  const tab = copy.tab;
  if (!COPY_OPERATIONS.has(request.op)) {
    return {
      ok: false,
      detail: `${tab} is a document, not a website: only browser_snapshot, reading and acting on its elements work in it.`,
      data: { tab },
    };
  }
  if (PERSON_TAB_ACTS.has(request.op) && request.grant !== 'act') {
    return {
      ok: false,
      detail: `${request.op} in ${tab} needs the permission to act on websites`,
      data: { needs_act_grant: true, tab },
    };
  }
  const contents = copy.window.webContents;
  const controller = new AbortController();
  const deadlineMs = Math.min(120_000, Math.max(1_000, request.deadlineMs || 30_000));
  const deadline = Date.now() + deadlineMs;
  const timer = setTimeout(() => controller.abort(new Error('timeout')), deadlineMs);
  inFlight.set(request.requestId, { controller, contents, target: contents });
  const info: AgentTabInfo = {
    viewId: `panel-copy:${tab}`,
    tab,
    contents,
    visible: true,
    url: '',
    title: contents.getTitle().slice(0, 512),
    isLoading: false,
    personInputAt: 0,
    openedBy: 'person',
    hidden: false,
    appId: null,
    appPrivateModel: null,
    site: null,
  };
  const state = stateFor(contents);
  const ctx: Context = {
    window,
    request,
    contents,
    info,
    state,
    signal: controller.signal,
    deadline,
    startedAt: Date.now(),
    deps,
    worlds: new Map(),
    copy,
  };
  const run = async (): Promise<BrowserAgentResult> => {
    await raceAbort(attachTab(state), controller.signal);
    return raceAbort(OPERATIONS[request.op](ctx), controller.signal);
  };
  try {
    const queued = state.queue.then(run, run);
    state.queue = queued.catch(() => undefined);
    const result = await queued;
    const now = panelBench().get(window, request.sessionId, tab);
    if (!now || now.revision !== copy.revision) {
      return { ok: false, detail: STALE_COPY, data: { tab, refs_invalidated: true } };
    }
    return {
      ...result,
      detail: `${result.detail} (${COPY_NOTE})`,
      data: { ...result.data, tab, url: '', title: info.title },
    };
  } catch (error) {
    const failure = error instanceof OpFailure ? error : null;
    return {
      ok: false,
      detail: failure
        ? failure.message
        : controller.signal.aborted
          ? 'The operation was canceled.'
          : `The browser could not do that: ${error instanceof Error ? error.message : String(error)}`,
      data: { tab, ...(failure?.extra ?? {}) },
    };
  } finally {
    clearTimeout(timer);
    inFlight.delete(request.requestId);
  }
}

/** The refusal for a page the rule closed, with nothing taken from it. */
function refusal(use: Exclude<AgentUse, 'yes'>, info: AgentTabInfo): BrowserAgentResult {
  return {
    ok: false,
    detail: closedSentence(use, tabName(info), info.appId !== null),
    data: { tab: info.tab ?? '', error_kind: `page_${use}` },
  };
}

/**
 * Run one operation from the daemon (BB-10). Never throws: every outcome is a result the model
 * can read.
 */
export async function runAgentBrowserOperation(
  window: BrowserWindow,
  asked: BrowserAgentRequest,
  deps: DriverDeps
): Promise<BrowserAgentResult> {
  if (!BROWSER_AGENT_OPS.has(asked.op)) {
    return { ok: false, detail: `${String(asked.op)} is not a browser operation.` };
  }
  const request = withDefaultTab(window, asked);
  // The daemon spoke for this chat: a private frame or another provider empties its answers.
  siteAnswersHeard(request.sessionId, request.tier, request.provider);
  if (request.op === 'tabs' && String(request.args.action ?? 'list') === 'list') {
    const tabs = tabInfos(window, request);
    return {
      ok: true,
      detail: tabs.length
        ? `${tabs.length} tab${tabs.length === 1 ? '' : 's'}`
        : 'no web pages are open in this chat',
      data: { tabs },
    };
  }
  const tabsAction = request.op === 'tabs' ? String(request.args.action ?? 'list') : null;
  const acting = tabsAction === 'close' || !LOOKING_OPERATIONS.has(request.op);
  // A figure, report, sheet or HTML file is worked on in its private copy (context.md 4.7).
  if (
    request.tab &&
    request.op !== 'tabs' &&
    !agentBrowserTabByPanelId(window, request.sessionId, request.tab)
  ) {
    const copy = panelBench().get(window, request.sessionId, request.tab);
    if (copy) return runOnCopy(window, request, copy, deps);
    if (
      !LOOKING_OPERATIONS.has(request.op) &&
      panelBench().wasDropped(window, request.sessionId, request.tab)
    ) {
      return { ok: false, detail: STALE_COPY, data: { tab: request.tab, refs_invalidated: true } };
    }
  }
  if (acting && !request.onScreen) {
    return { ok: false, detail: NOT_ON_SCREEN, data: { error_kind: 'chat_not_on_screen' } };
  }
  const controller = new AbortController();
  const deadlineMs = Math.min(120_000, Math.max(1_000, request.deadlineMs || 30_000));
  const deadline = Date.now() + deadlineMs;
  const timer = setTimeout(() => controller.abort(new Error('timeout')), deadlineMs);
  const running: {
    controller: AbortController;
    contents: WebContents | null;
    target: WebContents | null;
  } = {
    controller,
    contents: null,
    target: null,
  };
  const abortDetail = () => {
    const reason = abortError(controller.signal).message;
    if (reason === 'timeout') {
      return `The operation timed out after ${Math.round(deadlineMs / 1000)} s. The page may have changed: take a browser_snapshot before acting again, and never repeat a click, fill or submit blindly.`;
    }
    if (reason === 'closed')
      return 'The person closed this tab to you while it ran. Go on without it.';
    return 'The operation was canceled.';
  };
  inFlight.set(request.requestId, running);
  let info: AgentTabInfo | null = null;
  const ruleOf = (target: AgentTabInfo) =>
    agentMayUse(window, target.viewId, request.sessionId, request.tier, request.provider);
  const finish = (result: BrowserAgentResult, target: AgentTabInfo | null): BrowserAgentResult => {
    // An application's address, port and token never leave (context.md 4.6).
    if (target?.appId) {
      const raw = target.contents.isDestroyed() ? '' : target.contents.getURL();
      try {
        const origin = new URL(raw).origin;
        if (origin && origin !== 'null') return redactApplication(result, origin, target.appId);
      } catch {
        // No address to hide.
      }
    }
    return result;
  };
  try {
    info = pickTab(window, request);
    running.target = info.contents;
    const contents = info.contents;
    // Before anything: the one rule (context.md 4.1). `open` in a tab of the agent's own is the
    // act that loads it, so only a hidden mark stops it here; the whole rule is asked once the
    // page is there, below.
    const opensOwn = request.op === 'open' && info.openedBy === 'agent';
    const first = ruleOf(info);
    if (first !== 'yes' && (!opensOwn || first === 'hidden')) {
      return finish(refusal(first, info), info);
    }
    if (acting && info.appId) {
      if (request.op === 'navigate' && String(request.args.action) !== 'reload') {
        return finish(
          {
            ok: false,
            detail: `${tabName(info)} is an application. browser_navigate can only reload it.`,
            data: { tab: info.tab ?? '' },
          },
          info
        );
      }
      // Two models meet here: what is typed goes to the application's own model (4.6).
      if (request.tier === 'private' && info.appPrivateModel !== true) {
        return finish(
          { ok: false, detail: APP_PUBLIC_MODEL_REFUSAL, data: { tab: info.tab ?? '' } },
          info
        );
      }
    }
    // On a tab the person opened, everything that moves the page asks for the act grant.
    if (info.openedBy === 'person' && PERSON_TAB_ACTS.has(request.op) && request.grant !== 'act') {
      return finish(
        {
          ok: false,
          detail: `${request.op === 'scroll' ? 'scrolling' : `${request.op} on`} ${tabName(info)} needs the permission to act on websites`,
          data: { needs_act_grant: true, tab: info.tab ?? '' },
        },
        info
      );
    }
    if (request.op === 'tabs') {
      running.contents = contents;
      if (tabsAction === 'close') {
        if (info.openedBy !== 'agent') {
          return finish(
            {
              ok: false,
              detail: `${tabName(info)} is the person's tab; only they can close it.`,
              data: { tab: info.tab ?? '' },
            },
            info
          );
        }
        await raceAbort(settleWindowDictationBeforeAgentFocus(window), controller.signal);
        closeAgentBrowserTab(window, info.viewId);
        const key = sessionKey(window, request.sessionId);
        if (currentTabs.get(key) === info.viewId) currentTabs.delete(key);
        return finish(
          {
            ok: true,
            detail: `closed tab ${tabName(info)}`,
            data: { tabs: tabInfos(window, request) },
          },
          info
        );
      }
      // Switching makes it the tab the next calls act on; the person's view does not move.
      currentTabs.set(sessionKey(window, request.sessionId), info.viewId);
      return finish(
        {
          ok: true,
          detail: `switched to tab ${tabName(info)}`,
          data: {
            tabs: tabInfos(window, request),
            tab: info.tab ?? '',
            opened_by: info.openedBy,
            url: info.url,
            title: info.title,
          },
        },
        info
      );
    }
    // Acting brings the tab forward, without keyboard focus, so the person sees what is done.
    // Looking never does: a page behind another tab is read where it is (context.md 4.5).
    const shownInfo = acting ? await waitShown(window, info.viewId, controller.signal) : info;
    if (opensOwn && ruleOf(shownInfo) === 'hidden') {
      return finish(refusal('hidden', shownInfo), shownInfo);
    }
    const state = stateFor(contents);
    if (state.dialog && request.op !== 'dialog') {
      throw dialogFailure(state.dialog);
    }
    const before = new Set(agentBrowserTabs(window, request.sessionId).map((tab) => tab.viewId));
    const run = async (): Promise<BrowserAgentResult> => {
      if (Date.now() >= deadline) controller.abort(new Error('timeout'));
      controller.signal.throwIfAborted();
      // A queued cancel must never stop the navigation owned by the current entry.
      running.contents = contents;
      const ctx: Context = {
        window,
        request,
        contents,
        info: shownInfo,
        state,
        signal: controller.signal,
        deadline,
        startedAt: Date.now(),
        deps,
        worlds: new Map(),
        copy: null,
      };
      reportAgentActivity(window, shownInfo.viewId, true);
      const blocksGuestDictation = acting && PAGE_MUTATING_OPERATIONS.has(request.op);
      try {
        if (blocksGuestDictation)
          await raceAbort(beginAgentInput(window, shownInfo.viewId), controller.signal);
        // Inside the deadline: attaching waits for the tab's renderer.
        await raceAbort(attachTab(state), controller.signal);
        const result = await raceAbort(OPERATIONS[request.op](ctx), controller.signal);
        return { ...result, data: { ...tabFacts(ctx, before), ...result.data } };
      } catch (error) {
        const failure = error instanceof OpFailure ? error : null;
        const reason = controller.signal.aborted
          ? abortDetail()
          : failure
            ? failure.message
            : `The browser could not do that: ${error instanceof Error ? error.message : String(error)}`;
        if (!failure && !controller.signal.aborted)
          log.warn('[BiorouterBrowser] agent operation failed:', errorKind(error));
        return {
          ok: false,
          detail: reason,
          data: { ...tabFacts(ctx, before), ...(failure?.extra ?? {}) },
        };
      } finally {
        if (blocksGuestDictation) endAgentInput(window, shownInfo.viewId);
        reportAgentActivity(window, shownInfo.viewId, false);
      }
    };
    const queued = state.queue.then(run, run);
    state.queue = queued.catch(() => undefined);
    let result: BrowserAgentResult;
    try {
      result = await raceAbort(queued, controller.signal);
    } catch (error) {
      // Once running, let the operation finish its abort cleanup and include
      // the tab facts it collected. Queued callers can return immediately.
      if (running.contents && controller.signal.aborted) result = await queued;
      else throw error;
    }
    // Again before anything taken from the page is handed back: a page that was hidden, whose
    // site was declined, or that moved somewhere the model may not read gives nothing.
    const after = ruleOf(shownInfo);
    if (after === 'gone' && opensOwn && !result.ok) {
      // A load that failed or was refused left no page: its reason is all there is to give.
      return finish(
        {
          ok: false,
          detail: result.detail,
          data: {
            tab: shownInfo.tab ?? '',
            load: result.data?.load,
            error_kind: result.data?.error_kind,
          },
        },
        shownInfo
      );
    }
    if (after !== 'yes') return finish(refusal(after, shownInfo), shownInfo);
    return finish(result, shownInfo);
  } catch (error) {
    const failure = error instanceof OpFailure ? error : null;
    const detail = failure
      ? failure.message
      : controller.signal.aborted
        ? abortDetail()
        : `The browser could not do that: ${error instanceof Error ? error.message : String(error)}`;
    if (!info) return { ok: false, detail, data: { ...(failure?.extra ?? {}) } };
    // The rule once more, on the page as it is now: it can have been hidden, declined or left
    // while the call waited, and then its address, title and dialog stay with the person.
    const now = agentBrowserTab(window, info.viewId) ?? info;
    const use = ruleOf(now);
    if (use !== 'yes') {
      if (request.op !== 'open' || now.openedBy !== 'agent' || use === 'hidden') {
        return finish(refusal(use, now), now);
      }
      // Its own tab, where the page before this one may be closed to it: why the load failed, and
      // nothing of that page.
      return finish(
        {
          ok: false,
          detail,
          data: {
            tab: now.tab ?? '',
            opened_by: now.openedBy,
            load: failure?.extra?.load,
            error_kind: failure?.extra?.error_kind,
          },
        },
        now
      );
    }
    return finish(
      {
        ok: false,
        detail,
        data: {
          tab: now.tab ?? '',
          opened_by: now.openedBy,
          url: now.url,
          title: now.title,
          ...(failure?.extra ?? {}),
        },
      },
      now
    );
  } finally {
    clearTimeout(timer);
    inFlight.delete(request.requestId);
  }
}

/**
 * A picture of a page for `panelAgent.page` (context.md 3.6, 4.4): asked under the rule before
 * and after, in the page's own queue, with protected fields and closed frames kept out. The page
 * is never brought forward, loaded or resized; a view with no size gives `no_capture`.
 */
export async function picturePanelPage(
  window: BrowserWindow,
  viewId: string,
  request: { sessionId: string; tier: 'private' | 'public'; provider: string; deadlineMs?: number }
): Promise<
  | { ok: true; png: Buffer; title: string; url: string | null; sourceRevision: string }
  | { ok: false; why: Exclude<AgentUse, 'yes'> | 'loading' | 'no_capture' }
> {
  const rule = () => agentMayUse(window, viewId, request.sessionId, request.tier, request.provider);
  const first = rule();
  if (first !== 'yes') return { ok: false, why: first };
  const info = agentBrowserTab(window, viewId);
  if (!info) return { ok: false, why: 'gone' };
  if (info.contents.isLoadingMainFrame()) return { ok: false, why: 'loading' };
  const size = panelPageSize(window, viewId);
  if (!size || size.width < 1 || size.height < 1) return { ok: false, why: 'no_capture' };
  const revision = panelPageRevision(window, viewId);
  const state = stateFor(info.contents);
  const deadlineMs = Math.min(10_000, Math.max(1_000, request.deadlineMs ?? 6_000));
  const take = async () => {
    await attachTab(state);
    return guardedPicture(state.cdp, {
      tier: request.tier,
      closedFrame: (frameUrl) =>
        agentFrameClosed(window, viewId, request.sessionId, request.tier, frameUrl),
      deadlineMs,
    });
  };
  const queued = state.queue.then(take, take);
  state.queue = queued.catch(() => undefined);
  const picture = await queued.catch(() => null);
  const after = rule();
  if (after !== 'yes') return { ok: false, why: after };
  if (revision !== panelPageRevision(window, viewId)) return { ok: false, why: 'loading' };
  if (!picture) return { ok: false, why: 'no_capture' };
  const now = agentBrowserTab(window, viewId);
  return {
    ok: true,
    png: Buffer.from(picture),
    title: now?.title ?? '',
    url: now?.appId ? null : (now?.url ?? ''),
    sourceRevision: revision ?? '',
  };
}
