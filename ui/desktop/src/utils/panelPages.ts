/**
 * What a chat's agent may see and do in the side panel's pages (context.md 4), and the
 * person's side of it (panel.md 20).
 *
 * `main.ts` calls `registerPanelPages` once, with the one function that tells the app's own
 * renderer from a page: every handler registered here answers only that renderer. Pages have no
 * preload, so no page can call these; the renderer copies `tier` and `provider` from the daemon's
 * frame unchanged (`panelCommands.ts`, `browserCommands.ts`).
 */
import { ipcMain, type BrowserWindow, type IpcMainInvokeEvent } from 'electron';
import { randomBytes } from 'node:crypto';
import { promises as fs } from 'node:fs';
import path from 'node:path';
import { picturePanelPage } from '../browser/agent/driver';
import { agentCaptureDir } from './biorouterPaths';
import {
  answerEmbeddedBrowserSite,
  bindEmbeddedBrowser,
  chatMovedToProvider,
  embeddedBrowserSelection,
  embeddedBrowserStill,
  panelAgentPages,
  panelAgentPageText,
  panelPageViewId,
  siteAnswersHeard,
  type AgentTier,
  type PanelPageAnswer,
} from './embeddedBrowser';
import { panelBench, type PanelCopyDoc } from './panelBench';

export interface PanelPagesDeps {
  browserOwnerWindow(event: IpcMainInvokeEvent): BrowserWindow | null;
}

/** Every channel this registers, each answering only the window's own renderer. */
export const PANEL_PAGES_CHANNELS = [
  'embedded-browser:bind',
  'embedded-browser:answer-site',
  'embedded-browser:chat-moved',
  'embedded-browser:selection',
  'embedded-browser:still',
  'panel-agent:pages',
  'panel-agent:page',
  'panel-agent:copy',
  'panel-agent:save-picture',
] as const;

const PANEL_TAB = /^p-[1-9][0-9]{0,6}$/;
/** A picture the daemon reads is at most this large. */
const MAX_PICTURE_BYTES = 32 * 1024 * 1024;
const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function text(value: unknown, max = 200): value is string {
  return typeof value === 'string' && value.length > 0 && value.length <= max;
}

function panelTab(value: unknown): value is string {
  return text(value, 16) && PANEL_TAB.test(value);
}

function tierOf(value: unknown): AgentTier | null {
  return value === 'private' || value === 'public' ? value : null;
}

/** The chat, tier and provider of an agent request, or null: refused, never read as a default. */
export function agentFrame(
  payload: unknown
): { sessionId: string; tier: AgentTier; provider: string; p: Record<string, unknown> } | null {
  if (!payload || typeof payload !== 'object') return null;
  const p = payload as Record<string, unknown>;
  const tier = tierOf(p.tier);
  if (!text(p.sessionId) || !tier || !text(p.provider)) return null;
  return { sessionId: p.sessionId, tier, provider: p.provider, p };
}

/**
 * The folder the daemon reads pictures from, kept as main's own `ensureAgentCaptureDir` keeps
 * it: 0700, never a link, files older than a day and any link inside removed.
 */
async function ensureCaptureDir(dir = agentCaptureDir()): Promise<string> {
  await fs.mkdir(dir, { recursive: true, mode: 0o700 });
  const stat = await fs.lstat(dir);
  if (stat.isSymbolicLink() || !stat.isDirectory()) {
    throw new Error('The capture folder is not a plain folder.');
  }
  await fs.chmod(dir, 0o700);
  const now = Date.now();
  for (const name of await fs.readdir(dir).catch(() => [] as string[])) {
    const file = path.join(dir, name);
    const info = await fs.lstat(file).catch(() => null);
    if (!info) continue;
    if (info.isSymbolicLink() || now - info.mtimeMs > 24 * 60 * 60 * 1000) {
      await fs.unlink(file).catch(() => undefined);
    }
  }
  return dir;
}

/** Write a PNG where the daemon reads pictures, 0600. `dir` is for tests (a temp folder). */
export async function writePanelPicture(png: Buffer, dir?: string): Promise<string> {
  const folder = await ensureCaptureDir(dir);
  const file = path.join(folder, `browser-shot-${randomBytes(6).toString('hex')}.png`);
  await fs.writeFile(file, png, { mode: 0o600, flag: 'wx' });
  return file;
}

/** `panelAgent.page` (context.md 4.4): text or a guarded picture of one page, after the rule. */
async function readPage(window: BrowserWindow, payload: unknown): Promise<PanelPageAnswer> {
  const frame = agentFrame(payload);
  if (!frame || !panelTab(frame.p.tab)) return { ok: false, why: 'gone' };
  siteAnswersHeard(frame.sessionId, frame.tier, frame.provider);
  const tab = frame.p.tab;
  if (frame.p.what === 'text') {
    return panelAgentPageText(window, {
      sessionId: frame.sessionId,
      tier: frame.tier,
      provider: frame.provider,
      tab,
      maxChars: typeof frame.p.maxChars === 'number' ? frame.p.maxChars : undefined,
    });
  }
  if (frame.p.what !== 'capture') return { ok: false, why: 'gone' };
  const viewId = panelPageViewId(window, frame.sessionId, tab);
  if (!viewId) return { ok: false, why: 'gone' };
  const picture = await picturePanelPage(window, viewId, {
    sessionId: frame.sessionId,
    tier: frame.tier,
    provider: frame.provider,
  });
  if (!picture.ok) return { ok: false, why: picture.why };
  const file = await writePanelPicture(picture.png).catch(() => null);
  if (!file) return { ok: false, why: 'no_capture' };
  return {
    ok: true,
    title: picture.title,
    url: picture.url,
    sourceRevision: picture.sourceRevision,
    path: file,
  };
}

/** `embedded-browser:bind` from pageHost: whose page this is (panel.md 13.1). */
function bind(window: BrowserWindow, payload: unknown): undefined {
  const p = (payload ?? {}) as Record<string, unknown>;
  if (!text(p.viewId)) return undefined;
  const sessionId = p.sessionId === null ? null : text(p.sessionId) ? p.sessionId : undefined;
  const tab = p.tab === null ? null : panelTab(p.tab) ? p.tab : undefined;
  if (sessionId === undefined || tab === undefined || typeof p.hidden !== 'boolean')
    return undefined;
  if (p.openedBy !== 'person' && p.openedBy !== 'agent') return undefined;
  bindEmbeddedBrowser(window, p.viewId, { sessionId, tab, hidden: p.hidden, openedBy: p.openedBy });
  return undefined;
}

export function registerPanelPages(deps: PanelPagesDeps): void {
  const owned = <T>(
    channel: (typeof PANEL_PAGES_CHANNELS)[number],
    refused: T,
    handler: (window: BrowserWindow, payload: unknown) => T | Promise<T>
  ) => {
    ipcMain.handle(channel, async (event, payload: unknown) => {
      // Only the window's own renderer: a page, a popup or another window gets the refusal.
      const window = deps.browserOwnerWindow(event);
      if (!window) return refused;
      return handler(window, payload);
    });
  };

  // The person's side (panel.md 20): pageHost only.
  owned('embedded-browser:bind', undefined, bind);
  owned('embedded-browser:answer-site', undefined, (window, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    if (!text(p.viewId) || !text(p.site, 300)) return undefined;
    if (p.answer !== 'yes' && p.answer !== 'no') return undefined;
    const provider = text(p.provider) ? p.provider : null;
    answerEmbeddedBrowserSite(window, p.viewId, p.site, p.answer, provider);
    return undefined;
  });
  // Only takes answers away: nothing the window says here opens a page to a model.
  owned('embedded-browser:chat-moved', undefined, (_window, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    if (text(p.sessionId) && text(p.provider)) chatMovedToProvider(p.sessionId, p.provider);
    return undefined;
  });
  owned('embedded-browser:selection', null, (window, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    return text(p.viewId) ? embeddedBrowserSelection(window, p.viewId) : null;
  });
  owned('embedded-browser:still', null, (window, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    return text(p.viewId) ? embeddedBrowserStill(window, p.viewId) : null;
  });

  // The agent's side (context.md 4.1): panelCommands.ts and browserCommands.ts only.
  owned('panel-agent:pages', [] as ReturnType<typeof panelAgentPages>, (window, payload) => {
    const frame = agentFrame(payload);
    if (!frame) return [];
    siteAnswersHeard(frame.sessionId, frame.tier, frame.provider);
    return panelAgentPages(window, frame.sessionId, frame.tier, frame.provider);
  });
  owned<PanelPageAnswer>('panel-agent:page', { ok: false, why: 'gone' }, readPage);
  owned('panel-agent:copy', false, (window, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    if (!text(p.sessionId) || !panelTab(p.tab)) return false;
    if (p.doc === null) {
      panelBench().drop(window, { sessionId: p.sessionId, tab: p.tab });
      return true;
    }
    return panelBench().put(window, p.sessionId, p.tab, p.doc as PanelCopyDoc);
  });
  owned('panel-agent:save-picture', null as string | null, async (_window, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    // Bytes only: a typed array from any realm (structured clone), never a string or a path.
    const bytes = p.png;
    if (!text(p.sessionId) || !ArrayBuffer.isView(bytes) || bytes instanceof DataView) return null;
    const png = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    if (png.length > MAX_PICTURE_BYTES || !png.subarray(0, 8).equals(PNG_MAGIC)) return null;
    return writePanelPicture(png).catch(() => null);
  });
}
