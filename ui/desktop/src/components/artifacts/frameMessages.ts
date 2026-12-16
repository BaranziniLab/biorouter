import { PREVIEW_SCROLL_MESSAGE_TYPE, PREVIEW_SIZE_MESSAGE_TYPE } from '../../utils/previewSize';
import { QUICK_LOOKS, type QuickLook } from './quickLooks';

/**
 * The one listener for what artifact frames say (artifacts.md 1).
 *
 * A frame's document is not trusted: it is whatever a tool, a file or a model
 * wrote. So a message counts only when its `source` is the `contentWindow` of a
 * frame `ArtifactFrame` registered, and each kind is checked here before a
 * handler sees it. Anything else is dropped in silence. Two messages are ever
 * posted INTO a frame: `biorouter-figure-do` (below) and the rendered review's
 * request (`renderedHtmlReview.ts`); neither carries a look, a size or text.
 */

/** A figure's own report that it could not be drawn, as it reaches the repair rule of its chat. */
export interface ArtifactRenderError {
  artifactTitle: string;
  message: string;
  detail?: string;
  href?: string;
}

/**
 * A missing bundled library is a host failure. The figure already shows a recovery message, so no
 * repair turn is started for it.
 */
export const LIBRARY_UNAVAILABLE_REASON = 'library-unavailable';

export type FigureAbility = 'table' | 'source' | 'copy' | 'svg' | 'png';
export interface FigureState {
  can: FigureAbility[];
  shows: 'plot' | 'table';
  zoomed: boolean;
  /** The quick looks that change something in it, when the figure says. */
  looks?: QuickLook[];
}
/** A height of a report no figure stands across, and how many figures come above and below it. */
export interface ReportCut {
  at: number;
  hidden: number;
  shown: number;
}
export type FigureAction = 'table' | 'plot' | 'reset';
export type FigureFileKind = 'copy' | 'svg' | 'png';

export interface FrameHandlers {
  place: 'chat' | 'panel';
  /** A local .html file: its edits mark the panel's tab unsaved. */
  review: boolean;
  /** The title a render error names. */
  title: string;
  onHeight?: (px: number) => void;
  onError?: (error: ArtifactRenderError) => void;
  onDirty?: () => void;
  /** Present only for a current figure in a live chat. */
  onDraft?: (text: string) => void;
  onFigureState?: (state: FigureState) => void;
  onCuts?: (cuts: ReportCut[]) => void;
  onScroll?: (at: { top: number; left: number }) => void;
}

interface Entry {
  frame: HTMLIFrameElement;
  handlers: FrameHandlers;
  lastDraft?: { at: number; text: string };
  lastError?: string;
  scroll?: { at: number; pending?: { top: number; left: number }; timer?: number };
}

const registry = new WeakMap<Window, Entry>();
let registered = 0;
let listening = false;

const MAX_HEIGHT = 20_000;
const SCROLL_EVERY_MS = 100;
const RENDER_ERROR_TEXT_LIMIT = 2000;
const ABILITIES: readonly FigureAbility[] = ['table', 'source', 'copy', 'svg', 'png'];

/** Waiting `figureFile` requests, by id. */
const waiting = new Map<
  string,
  { from: Window; kind: 'text' | 'svg' | 'png'; done: (data: string | null) => void }
>();
let asked = 0;
export const FIGURE_FILE_WAIT_MS = 8000;
const FILE_LIMIT = { text: 2_000_000, svg: 10_000_000, png: 10_000_000 } as const;

function clamp(value: string) {
  return value.length > RENDER_ERROR_TEXT_LIMIT
    ? `${value.slice(0, RENDER_ERROR_TEXT_LIMIT)}…`
    : value;
}

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' ? (value as Record<string, unknown>) : null;
}

/**
 * Registers a frame's handlers under its current `contentWindow`. Registering the
 * same frame again keeps what it already said (its last draft and error), so a
 * document that reloads itself gains nothing by it. Returns the way to forget it.
 */
export function registerFrame(frame: HTMLIFrameElement, handlers: FrameHandlers): () => void {
  const view = frame.contentWindow;
  if (!view) return () => {};
  const known = registry.get(view);
  if (known && known.frame === frame) {
    known.handlers = handlers;
  } else {
    if (!known) registered += 1;
    registry.set(view, { frame, handlers });
  }
  listen();
  return () => {
    const entry = registry.get(view);
    if (entry?.frame !== frame) return;
    if (entry.scroll?.timer !== undefined) window.clearTimeout(entry.scroll.timer);
    registry.delete(view);
    registered -= 1;
    if (registered <= 0) stopListening();
  };
}

/** The handlers a window is registered with, for tests and for `acceptFrameDraft`. */
function entryOf(frame: HTMLIFrameElement): Entry | undefined {
  const view = frame.contentWindow;
  const entry = view ? registry.get(view) : undefined;
  return entry?.frame === frame ? entry : undefined;
}

function listen() {
  if (listening) return;
  listening = true;
  window.addEventListener('message', dispatch);
}

function stopListening() {
  registered = 0;
  if (!listening) return;
  listening = false;
  window.removeEventListener('message', dispatch);
}

function isInert(frame: HTMLIFrameElement) {
  return frame.inert || frame.closest('[inert]') !== null;
}

/**
 * Whether a draft a frame posted may be written into the composer, and the text
 * if so (artifacts.md 7). Every condition must hold: the frame is registered,
 * not inert, and its host takes drafts (a current figure in a live chat); the
 * person is in it right now (focus on the frame, the window focused, a user
 * activation still active, which a click in a child frame gives its ancestors);
 * the message is `{v: 1, text}` with 1 to 2,000 characters; a second has passed
 * since the frame's last accepted draft and the text is not the one it added
 * last. Anything else answers null, and nothing is said.
 */
export function acceptFrameDraft(
  frame: HTMLIFrameElement,
  data: unknown,
  last: { at: number; text: string } | undefined,
  now: number
): string | null {
  const entry = entryOf(frame);
  if (!entry || !entry.handlers.onDraft || entry.handlers.place !== 'chat') return null;
  if (!frame.isConnected || isInert(frame)) return null;
  const doc = frame.ownerDocument;
  if (doc.activeElement !== frame || !doc.hasFocus()) return null;
  const activation = (
    doc.defaultView?.navigator as Navigator & {
      userActivation?: { isActive?: boolean };
    }
  )?.userActivation;
  if (activation?.isActive !== true) return null;
  const message = record(data);
  if (!message || message.v !== 1 || typeof message.text !== 'string') return null;
  const text = message.text;
  if (text.length < 1 || text.length > 2000 || !text.trim()) return null;
  if (last && (now - last.at < 1000 || last.text === text)) return null;
  return text;
}

function figureState(data: Record<string, unknown>): FigureState | null {
  if (data.v !== 1) return null;
  const can = Array.isArray(data.can)
    ? ABILITIES.filter((word) => (data.can as unknown[]).includes(word))
    : [];
  const { looks } = data;
  return {
    can,
    shows: data.shows === 'table' ? 'table' : 'plot',
    zoomed: data.zoomed === true,
    ...(Array.isArray(looks) && { looks: QUICK_LOOKS.filter((look) => looks.includes(look)) }),
  };
}

const MAX_CUTS = 200;

const count = (value: unknown): value is number =>
  Number.isInteger(value) && (value as number) >= 0 && (value as number) <= MAX_CUTS;

/**
 * A report says, at each place, how many figures are below it and how many above. One of an older
 * chat says only the first: there, one figure is taken to stand above the first place.
 */
function reportCuts(data: Record<string, unknown>): ReportCut[] | null {
  if (data.v !== 1 || !Array.isArray(data.cuts) || data.cuts.length > MAX_CUTS) return null;
  const places = data.cuts.filter(Array.isArray);
  const counted = places.length > 0 && places.every((place) => place.length > 2);
  if (!counted && places.some((place) => place.length > 2)) return null;
  const cuts: ReportCut[] = [];
  for (const [at, hidden, said] of places) {
    const last = cuts[cuts.length - 1];
    if (!Number.isFinite(at) || at < 1 || at > MAX_HEIGHT || (last && at <= last.at)) return null;
    if (!count(hidden)) return null;
    const shown = counted ? said : (cuts[0]?.hidden ?? hidden) + 1 - hidden;
    if (!count(shown) || (last && (hidden > last.hidden || shown < last.shown))) return null;
    cuts.push({ at, hidden, shown });
  }
  return cuts;
}

function renderError(data: Record<string, unknown>, title: string): ArtifactRenderError | null {
  const payload = record(data.payload);
  if (payload?.reason === LIBRARY_UNAVAILABLE_REASON) return null;
  const text = (value: unknown) => (typeof value === 'string' ? clamp(value) : undefined);
  return {
    artifactTitle: title,
    message: text(payload?.message) ?? 'This visualization could not be rendered.',
    detail: text(payload?.detail),
    href: text(payload?.href),
  };
}

function onScrollMessage(entry: Entry, data: Record<string, unknown>) {
  const { onScroll, place } = entry.handlers;
  if (!onScroll || place !== 'panel') return;
  const top = data.top;
  const left = data.left;
  if (typeof top !== 'number' || typeof left !== 'number') return;
  if (!Number.isFinite(top) || !Number.isFinite(left) || top < 0 || left < 0) return;
  const at = { top, left };
  const state = (entry.scroll ??= { at: 0 });
  const now = Date.now();
  if (now - state.at >= SCROLL_EVERY_MS && state.timer === undefined) {
    state.at = now;
    onScroll(at);
    return;
  }
  // Within 100ms of the last one: keep the newest and deliver it when the
  // interval ends, so the place the frame stopped at is the one kept.
  state.pending = at;
  if (state.timer !== undefined) return;
  state.timer = window.setTimeout(
    () => {
      state.timer = undefined;
      const pending = state.pending;
      state.pending = undefined;
      if (!pending) return;
      state.at = Date.now();
      entry.handlers.onScroll?.(pending);
    },
    Math.max(0, SCROLL_EVERY_MS - (now - state.at))
  );
}

function dispatch(event: MessageEvent) {
  const source = event.source as Window | null;
  const entry = source ? registry.get(source) : undefined;
  if (!entry) return;
  const data = record(event.data);
  if (!data || typeof data.type !== 'string') return;
  const { handlers } = entry;
  switch (data.type) {
    case PREVIEW_SIZE_MESSAGE_TYPE: {
      const height = data.height;
      if (typeof height === 'number' && Number.isFinite(height) && height >= 1) {
        if (height <= MAX_HEIGHT) handlers.onHeight?.(height);
      }
      return;
    }
    case 'biorouter-viz-render-error': {
      if (!handlers.onError) return;
      const error = renderError(data, handlers.title);
      if (!error) return;
      const key = `${error.message}\n${error.detail ?? ''}`;
      if (entry.lastError === key) return;
      entry.lastError = key;
      handlers.onError(error);
      return;
    }
    case 'biorouter-artifact-dirty':
      if (handlers.review) handlers.onDirty?.();
      return;
    case 'biorouter-artifact-draft': {
      const now = Date.now();
      const text = acceptFrameDraft(entry.frame, data, entry.lastDraft, now);
      if (text === null) return;
      entry.lastDraft = { at: now, text };
      handlers.onDraft?.(text);
      return;
    }
    case 'biorouter-figure-state': {
      const state = figureState(data);
      if (state) handlers.onFigureState?.(state);
      return;
    }
    case 'biorouter-report-cuts': {
      const cuts = handlers.onCuts && reportCuts(data);
      if (cuts) handlers.onCuts?.(cuts);
      return;
    }
    case 'biorouter-figure-file': {
      if (data.v !== 1 || typeof data.id !== 'string') return;
      const request = waiting.get(data.id);
      if (!request || request.from !== source || request.kind !== data.kind) return;
      waiting.delete(data.id);
      request.done(trustedFigureFile(request.kind, data.data) ? (data.data as string) : null);
      return;
    }
    case PREVIEW_SCROLL_MESSAGE_TYPE:
      onScrollMessage(entry, data);
      return;
    // `ui-size-change` ratchets with the viewport; a report still uses it for its
    // own panels and an application for its figures, never the host.
    default:
      return;
  }
}

/** Tells a figure to show its table, its plot again, or its whole extent. */
export function figureDo(frame: HTMLIFrameElement, what: FigureAction): void {
  if (!entryOf(frame)) return;
  frame.contentWindow?.postMessage({ type: 'biorouter-figure-do', v: 1, do: what }, '*');
}

/**
 * Asks a figure for its data as text (`copy`) or a picture of itself, and
 * resolves with what came back, or null: after 8 seconds, from another frame,
 * for another kind, twice, too large, or refused by `trustedFigureFile`.
 */
export function figureFile(frame: HTMLIFrameElement, kind: FigureFileKind): Promise<string | null> {
  const view = frame.contentWindow;
  if (!view || !entryOf(frame)) return Promise.resolve(null);
  return new Promise((resolve) => {
    asked += 1;
    const id = `r${asked}`;
    const timer = window.setTimeout(() => {
      if (waiting.delete(id)) resolve(null);
    }, FIGURE_FILE_WAIT_MS);
    waiting.set(id, {
      from: view,
      kind: kind === 'copy' ? 'text' : kind,
      done: (data) => {
        window.clearTimeout(timer);
        resolve(data);
      },
    });
    view.postMessage({ type: 'biorouter-figure-do', v: 1, do: kind, id }, '*');
  });
}

const SVG_NAMESPACE = 'http://www.w3.org/2000/svg';
const SAFE_REFERENCE = /^\s*(#|data:image\/png[;,]|data:font\/woff2[;,])/i;
const URL_REFERENCE = /url\(\s*['"]?([^'")]*)/gi;
// Other ways CSS names a file: an image by string, and an imported sheet.
const OTHER_REFERENCE = /(?:image-set|cross-fade|\bimage|\bsrc)\(|@import/i;
const REFUSED_ELEMENTS = /^(script|foreignobject|iframe|object|embed)$/i;
const PNG_MAGIC = '\x89PNG\r\n\x1a\n';

/**
 * CSS with its escapes read, as a browser reads an escaped `u` in `url(`.
 * Comments stay: one cannot split a function's name, and dropping them would let
 * a string that holds the two ends of a comment hide an address between them.
 */
function plainCss(text: string) {
  return text.replace(
    /\\([0-9a-f]{1,6})\s?|\\([\s\S])/gi,
    (_match, code?: string, char?: string) => {
      const point = code ? parseInt(code, 16) : 0;
      return code ? (point <= 0x10ffff ? String.fromCodePoint(point) : '') : (char ?? '');
    }
  );
}

function referencesOnlyItself(text: string) {
  return [...plainCss(text).matchAll(URL_REFERENCE)].every((match) =>
    SAFE_REFERENCE.test(match[1])
  );
}

/**
 * A file from a frame is not trusted (hover.md 7). Text: a string within 2 MB.
 * PNG: a data URL within 10 MB whose first bytes are a PNG's. SVG: within 10 MB,
 * parses as SVG and nothing else, and has no doctype, style sheet instruction,
 * script, foreign content, nested document, event handler, animated link,
 * `@import`, or `href` or `url()` other than `#…`, `data:image/png` and
 * `data:font/woff2`. A refused file is the same as a failure.
 */
export function trustedFigureFile(kind: 'text' | 'svg' | 'png', data: unknown): boolean {
  if (typeof data !== 'string' || data.length > FILE_LIMIT[kind]) return false;
  if (kind === 'text') return true;
  if (kind === 'png') {
    if (!data.startsWith('data:image/png;base64,')) return false;
    try {
      return atob(data.slice(22, 34)).startsWith(PNG_MAGIC);
    } catch {
      return false;
    }
  }
  return trustedSvg(new DOMParser().parseFromString(data, 'image/svg+xml'));
}

function trustedSvg(doc: Document): boolean {
  if (doc.documentElement.localName !== 'svg') return false;
  // Around the root: a comment at most. A doctype or an `xml-stylesheet`
  // instruction can name a file.
  for (const node of Array.from(doc.childNodes)) {
    if (node !== doc.documentElement && node.nodeType !== Node.COMMENT_NODE) return false;
  }
  return [doc.documentElement, ...Array.from(doc.querySelectorAll('*'))].every(trustedSvgElement);
}

function trustedSvgElement(node: Element): boolean {
  // An element of another namespace is not drawing: XHTML's `img` loads a file
  // from inside an SVG, and a parser error is one too.
  if (node.namespaceURI !== SVG_NAMESPACE || REFUSED_ELEMENTS.test(node.localName)) return false;
  // An animation could turn a safe link into another one after this check.
  if (
    /^(set|animate)/i.test(node.localName) &&
    /href/i.test(node.getAttribute('attributeName') ?? '')
  ) {
    return false;
  }
  for (const { name, localName, value } of Array.from(node.attributes)) {
    if (/^on/i.test(localName) || localName === 'base') return false;
    if (/href$/i.test(name) && !SAFE_REFERENCE.test(value)) return false;
    if (!referencesOnlyItself(value)) return false;
    if (localName === 'style' && OTHER_REFERENCE.test(plainCss(value))) return false;
  }
  if (node.localName === 'style') {
    const css = node.textContent ?? '';
    return referencesOnlyItself(css) && !OTHER_REFERENCE.test(plainCss(css));
  }
  return true;
}

export function resetFrameMessagesForTests() {
  stopListening();
  waiting.clear();
  asked = 0;
}
