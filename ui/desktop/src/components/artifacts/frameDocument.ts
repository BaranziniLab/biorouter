import { useMemo, type SyntheticEvent } from 'react';
import {
  THEME_FAMILIES,
  useResolvedTheme,
  useThemeFamily,
  type ThemeFamily,
} from '../../contexts/ThemeContext';
import { FONT_SIZE_SCALE, useFontSize } from '../../hooks/useFontSize';
import { injectArtifactBrowserCsp } from '../../utils/artifactSecurity';
import { withPreviewActivityTracking } from '../../utils/previewActivity';
import { supportsPreviewGesture } from '../../utils/previewInteraction';
import { withPreviewSizeReporting, type PreviewScrollPosition } from '../../utils/previewSize';
import { sandboxFontStyles } from './previewFonts';
import fieldItalic from '../../../public/fonts/files/schibsted-grotesk-latin-wght-italic.woff2?url&inline';
import { renderedHtmlId, renderedHtmlInstall } from './renderedHtmlReview';

/**
 * The document an artifact frame shows, built in one place (artifacts.md 1, 2).
 *
 * Every HTML artifact the app frames goes through `buildFrameDocument`, and the
 * page that reaches Open in browser goes through `withFrameHost` with place
 * `page`. The order is fixed:
 *
 *   1. `prepareFrameHtml`: offline library substitution and historical repair in
 *      the main process, unless the caller already did it. Never twice.
 *   2. `withFrameHost`: what the host tells the document (below).
 *   3. A local .html file only: activity tracking and the rendered text review.
 *   4. The panel's runtime (size, selection, centring, scroll), then the one
 *      policy, `injectArtifactBrowserCsp`. There is no second policy.
 *
 * What the host tells a document, written as the first nodes of `<head>`:
 *
 *   window.__BR_VIZ_HOST_THEME__  = 'light' | 'dark'
 *   window.__BR_VIZ_HOST_FAMILY__ = 'parchment' | 'alma-mater' | 'roche-limit'
 *   window.__BR_VIZ_HOST_SCALE__  = 1 | 1.07 | 1.15   (the Text size)
 *   window.__BR_VIZ_HOST_PLACE__  = 'chat' | 'panel' | 'page'
 *   window.__BR_VIZ_HOST_ASK__    = true               (a live chat only)
 *   window.__BR_VIZ_HOST_LOOK__   = ['larger' | 'fewer' | 'other', ...]  (quick looks)
 *
 * Each value is checked here, so an unknown one is left out and the document
 * falls back to its own default. Nothing about the look or the size is ever sent
 * as a message: a change rebuilds the document.
 */

export type FrameMode = 'light' | 'dark';
export type FramePlace = 'chat' | 'panel' | 'page';
export type QuickLook = 'larger' | 'fewer' | 'other';
export const QUICK_LOOKS: readonly QuickLook[] = ['larger', 'fewer', 'other'];

/** The three values every place reads the same way, so a chat and its panel never differ. */
export interface FrameLook {
  mode: FrameMode;
  family: ThemeFamily;
  scale: number;
}

export interface FrameHost extends FrameLook {
  place: FramePlace;
  /** A live chat: the figure may offer words that write in the composer. */
  ask?: boolean;
  /** The quick looks a person chose for this figure. */
  quick?: readonly QuickLook[];
  /** The host already shows a trusted title, so the document's own is hidden. */
  hideTitle?: boolean;
}

/**
 * Which drawing code a document carries.
 *
 * `figure` is the shared runtime Rust writes through `{{FIGURE}}`: it reads every
 * host value and paints its own ground. `legacy` is the older `{{COMMON}}`
 * runtime of figures and reports stored before it: it reads the theme only and
 * draws a white card. `none` is any other page, which keeps a white ground.
 */
export type FrameRuntime = 'figure' | 'legacy' | 'none';

export function frameRuntime(html: string): FrameRuntime {
  if (html.includes('__BR_VIZ_STYLE__')) return 'figure';
  if (/\bBioRouterViz\b/.test(html)) return 'legacy';
  return 'none';
}

/**
 * A theme the document locked for itself (`render_dashboard` with `theme`), which
 * wins over the host's. Only an assignment of a literal counts: the report's
 * runtime spells the name to pass its own theme down to its panels.
 */
export function lockedTheme(html: string): FrameMode | null {
  const locked = /window\.__BR_VIZ_THEME__\s*=\s*["'](light|dark)["']/.exec(html);
  return locked ? (locked[1] as FrameMode) : null;
}

/** The mode the document draws in, which the frame's `color-scheme` must equal. */
export function documentMode(html: string, mode: FrameMode): FrameMode {
  return lockedTheme(html) ?? mode;
}

const SCALES = new Set(Object.values(FONT_SIZE_SCALE));

function checkedHost(host: FrameHost) {
  return {
    mode: host.mode === 'dark' ? 'dark' : 'light',
    family: (THEME_FAMILIES as readonly string[]).includes(host.family) ? host.family : 'parchment',
    scale: SCALES.has(host.scale) ? host.scale : 1,
    place: host.place === 'chat' || host.place === 'panel' ? host.place : 'page',
    quick: QUICK_LOOKS.filter((name) => host.quick?.includes(name)),
  } as const;
}

/**
 * The card a stored figure or report drew around itself, its page ground and,
 * when the host shows the title, its title. Only for the `legacy` runtime: a
 * `figure` document makes itself transparent and keeps the 8px rim a focus edge
 * needs, which this would undo.
 */
export const HOST_CHROME_CSS =
  'html,body{margin:0!important;padding:0!important}' +
  '.viz-root,.container{max-width:none!important;width:auto!important;margin:0!important;' +
  'padding:0!important;border:0!important;border-radius:0!important;box-shadow:none!important;' +
  'background:transparent!important}' +
  '.header{padding:0!important;text-align:left!important;background:transparent!important;' +
  'color:inherit!important}';
const TRANSPARENT_GROUND_CSS = 'html,body{background:transparent!important}';
// A report keeps the margins it has always had.
const PANEL_GUTTER_CSS = 'body:not(:has(.report)){padding:24px!important}';
// `.container>h1` is the title of the stored kinds that had no header, and a
// single donut named itself. Several donuts in one figure keep their names.
const HIDDEN_TITLE_CSS =
  '.header h1,.container>h1,.chart-wrapper:only-child>.chart-title,.fig>h1,.report-title' +
  '{display:none!important}';
// A report frames its own figures, whose documents name no scheme. A frame whose
// scheme differs from its document's is painted opaque white.
const NESTED_FRAME_CSS = 'iframe{color-scheme:normal!important}';
// The figure runtime clips its body so a frame sized to it never shows a scroll
// bar in the chat. The panel's frame is the panel's height, so a tall figure
// scrolls inside it there, and no row around it makes up for its 8px rim, so it
// gets the margin a stored figure has.
const FIGURE_PANEL_CSS = 'html.fig-hosted body{overflow:visible!important;padding:24px!important}';
// Gene and species names are italic in a figure. Without its own face the
// browser slants the upright one, which is a different letter shape and width.
const FIGURE_ITALIC_CSS = `@font-face{font-family:"Schibsted Grotesk";font-style:italic;font-weight:400 700;src:url("${fieldItalic}") format("woff2")}`;

// A plain wheel over a frame in the chat scrolls the chat: no stored map or
// custom view may take it. Ctrl or Cmd with the wheel still reaches the page.
const WHEEL_GUARD =
  "window.addEventListener('wheel',function(e){if(!e.ctrlKey&&!e.metaKey)e.stopImmediatePropagation();},{capture:true,passive:true});";

function hostScript(host: ReturnType<typeof checkedHost>, ask: boolean): string {
  const lines = [
    `window.__BR_VIZ_HOST_THEME__=${JSON.stringify(host.mode)};`,
    `window.__BR_VIZ_HOST_FAMILY__=${JSON.stringify(host.family)};`,
    `window.__BR_VIZ_HOST_SCALE__=${host.scale};`,
    `window.__BR_VIZ_HOST_PLACE__=${JSON.stringify(host.place)};`,
  ];
  if (ask) lines.push('window.__BR_VIZ_HOST_ASK__=true;');
  if (host.quick.length) lines.push(`window.__BR_VIZ_HOST_LOOK__=${JSON.stringify(host.quick)};`);
  if (host.place === 'chat') lines.push(WHEEL_GUARD);
  return lines.join('');
}

function hostStyle(html: string, host: ReturnType<typeof checkedHost>, hideTitle: boolean) {
  const runtime = frameRuntime(html);
  const hosted = host.place !== 'page';
  let css = '';
  if (runtime === 'figure') {
    css += sandboxFontStyles(host.family, html);
    if (host.family !== 'alma-mater') css += FIGURE_ITALIC_CSS;
    if (host.place === 'panel') css += FIGURE_PANEL_CSS;
    if (hosted && hideTitle) css += HIDDEN_TITLE_CSS;
  } else if (runtime === 'legacy' && hosted) {
    const mode = documentMode(html, host.mode);
    css += `:root{color-scheme:${mode}}${NESTED_FRAME_CSS}${HOST_CHROME_CSS}`;
    // A report that locked the other mode keeps its own ground: its ink was
    // chosen for it, not for the panel behind it.
    if (mode === host.mode) css += TRANSPARENT_GROUND_CSS;
    if (host.place === 'panel') css += PANEL_GUTTER_CSS;
    if (hideTitle) css += HIDDEN_TITLE_CSS;
  }
  return css;
}

/** Puts markup at the very top of `<head>`, making a head where the document has none. */
function atHeadStart(html: string, markup: string): string {
  const head = /<head\b[^>]*>/i.exec(html);
  if (head) {
    const end = head.index + head[0].length;
    return `${html.slice(0, end)}${markup}${html.slice(end)}`;
  }
  const root = /<html\b[^>]*>/i.exec(html);
  if (root) {
    const end = root.index + root[0].length;
    return `${html.slice(0, end)}<head>${markup}</head>${html.slice(end)}`;
  }
  const doctype = /^\s*<!doctype\b[^>]*>/i.exec(html);
  const end = doctype?.[0].length ?? 0;
  return `${html.slice(0, end)}<head>${markup}</head>${html.slice(end)}`;
}

/** Writes the host values, the fonts and, for a stored figure, the chrome it loses. */
export function withFrameHost(html: string, host: FrameHost): string {
  const checked = checkedHost(host);
  const ask = Boolean(host.ask) && checked.place === 'chat';
  const css = hostStyle(html, checked, Boolean(host.hideTitle));
  const markup = `<script>${hostScript(checked, ask)}</script>${css ? `<style>${css}</style>` : ''}`;
  return atHeadStart(html, markup);
}

export interface FrameDocumentInput {
  /** Already through `prepareFrameHtml` (or the panel's loader). */
  html: string;
  host: FrameHost;
  /**
   * A local .html file: track edits (the panel keeps an edited page on a
   * refresh), and with a path and revision answer the agent's rendered review.
   */
  review?: { path?: string; revision?: string };
  /** Panel only: report the scroll position and start at `initial`. */
  scroll?: { initial?: PreviewScrollPosition };
}

export interface FrameDocument {
  /** The whole page, the same text the frame shows and a copy of it would get. */
  srcDoc: string;
  /** Set when the selection bridge runs ahead of every script of the document. */
  gesture?: string;
  /** A fresh element for a document without the gesture marker. */
  frameKey?: string;
  /** The rendered review's id, when the document answers one. */
  documentId?: string;
  runtime: FrameRuntime;
  /** The mode the document draws in, for the frame's `color-scheme`. */
  mode: FrameMode;
}

export function buildFrameDocument({
  html,
  host,
  review,
  scroll,
}: FrameDocumentInput): FrameDocument {
  let source = withFrameHost(html, host);
  let documentId: string | undefined;
  let install = '';
  if (review) {
    source = withPreviewActivityTracking(source);
    if (review.path && review.revision) {
      documentId = renderedHtmlId();
      install = renderedHtmlInstall(documentId);
    }
  }
  const id = renderedHtmlId();
  const gesture = supportsPreviewGesture(source) ? id : undefined;
  const runtime = frameRuntime(html);
  return {
    // A figure fills its frame, and its key hangs 8px past the plot's edge, which
    // the centring would read as a page to be moved.
    srcDoc: injectArtifactBrowserCsp(
      withPreviewSizeReporting(source, install, gesture, scroll, runtime !== 'figure')
    ),
    gesture,
    // A document without the marker gets a new WindowProxy each time.
    frameKey: gesture ? undefined : id,
    documentId,
    runtime,
    mode: documentMode(html, host.mode),
  };
}

const PREPARED_LIMIT = 8;
const prepared = new Map<string, { html: string; out: string }>();

function preparedKey(artifactKey: string, html: string) {
  return `${artifactKey}\u0000${html.length}`;
}

/** The prepared document when it is already known, without waiting. */
export function preparedFrameHtml(artifactKey: string, html: string): string | undefined {
  const hit = prepared.get(preparedKey(artifactKey, html));
  return hit && hit.html === html ? hit.out : undefined;
}

/**
 * Offline library substitution and historical repair (`offlineArtifact.ts`), in
 * the main process or `biorouter serve`'s bridge. A failure keeps the raw html,
 * as before. The newest eight results are kept, by artifact and length.
 */
export async function prepareFrameHtml(artifactKey: string, html: string): Promise<string> {
  const key = preparedKey(artifactKey, html);
  const hit = prepared.get(key);
  if (hit && hit.html === html) {
    prepared.delete(key);
    prepared.set(key, hit);
    return hit.out;
  }
  let out = html;
  try {
    const result = await window.electron?.prepareArtifactHtml?.({ html });
    if (typeof result?.html === 'string') out = result.html;
  } catch {
    // The raw document still draws whatever needs no substitution.
  }
  prepared.delete(key);
  prepared.set(key, { html, out });
  while (prepared.size > PREPARED_LIMIT) {
    const oldest = prepared.keys().next().value;
    if (oldest === undefined) break;
    prepared.delete(oldest);
  }
  return out;
}

export function resetPreparedFrameHtmlForTests() {
  prepared.clear();
}

/** The theme, family and Text size a frame is built with, read the same way everywhere. */
export function useFrameLook(): FrameLook {
  const mode = useResolvedTheme();
  const family = useThemeFamily();
  const { fontScale } = useFontSize();
  return useMemo(() => ({ mode, family, scale: fontScale }), [mode, family, fontScale]);
}

/**
 * Open in browser: the same host values with place `page`, so the page draws as
 * it does in the app, with its own ground and no chrome removed.
 */
export async function openInBrowser({
  html,
  title,
  look,
}: {
  html: string;
  title?: string;
  look: FrameLook;
}): Promise<{ ok: boolean }> {
  const page = withFrameHost(html, { ...look, place: 'page' });
  return window.electron.openArtifactInBrowser({ html: page, title, theme: look.mode });
}

/**
 * An iframe is held transparent until its document has loaded, then the
 * stylesheet fades it in. Written to the DOM rather than kept in state: the
 * frame is the thing that knows, and a rebuilt document keeps it shown.
 */
export function markFrameLoaded(event: SyntheticEvent<HTMLIFrameElement>) {
  event.currentTarget.dataset.loaded = 'true';
}
