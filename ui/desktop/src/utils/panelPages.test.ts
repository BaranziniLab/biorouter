import {
  mkdtempSync,
  promises as fs,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({
  handlers: new Map<string, (event: unknown, payload: unknown) => Promise<unknown>>(),
  captureDir: '',
}));

vi.mock('electron', () => ({
  ipcMain: {
    handle: (channel: string, fn: (event: unknown, payload: unknown) => Promise<unknown>) =>
      h.handlers.set(channel, fn),
  },
}));
vi.mock('./biorouterPaths', () => ({ agentCaptureDir: () => h.captureDir }));
vi.mock('./embeddedBrowser', () => ({
  answerEmbeddedBrowserSite: vi.fn(),
  bindEmbeddedBrowser: vi.fn(),
  chatMovedToProvider: vi.fn(),
  embeddedBrowserSelection: vi.fn(async () => 'selected'),
  embeddedBrowserStill: vi.fn(async () => null),
  panelAgentPages: vi.fn(() => [{ tab: 'p-1' }]),
  panelAgentPageText: vi.fn(async () => ({ ok: true, text: 'page text' })),
  panelPageViewId: vi.fn(() => 'view-1'),
  siteAnswersHeard: vi.fn(),
}));
vi.mock('../browser/agent/driver', () => ({
  picturePanelPage: vi.fn(async () => ({
    ok: true,
    png: Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2]),
    title: 'Lab',
    url: 'https://lab.test/',
    sourceRevision: 'rev-1',
  })),
}));
vi.mock('./panelBench', () => ({
  panelBench: () => ({ put: vi.fn(async () => true), drop: vi.fn() }),
}));

import * as embedded from './embeddedBrowser';
import { picturePanelPage } from '../browser/agent/driver';
import { PANEL_PAGES_CHANNELS, registerPanelPages, writePanelPicture } from './panelPages';

/**
 * The panel's page channels (context.md 4.1, panel.md 20): only the window's own renderer is
 * answered, every payload is checked, and pictures are written where the daemon reads them, 0600
 * in a 0700 folder that is never a link.
 */

const window = { id: 'win' };
const own = { sender: 'renderer' };
const page = { sender: 'a page' };
let root = '';

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'panel-pages-'));
  h.captureDir = join(root, 'captures');
  h.handlers.clear();
  vi.clearAllMocks();
  registerPanelPages({
    browserOwnerWindow: (event) => ((event as unknown) === own ? (window as never) : null),
  });
});
afterEach(() => {
  rmSync(root, { recursive: true, force: true });
});

const call = (channel: string, payload: unknown, event: unknown = own) =>
  h.handlers.get(channel)!(event, payload);
const agent = (extra: Record<string, unknown> = {}) => ({
  sessionId: 'chat-a',
  tier: 'public',
  provider: 'claude_code',
  ...extra,
});
const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 9]);

describe('registerPanelPages', () => {
  it('registers every channel, and answers no one but the window’s own renderer', async () => {
    expect([...h.handlers.keys()].sort()).toEqual([...PANEL_PAGES_CHANNELS].sort());
    expect(await call('panel-agent:pages', agent(), page)).toEqual([]);
    expect(await call('panel-agent:page', agent({ tab: 'p-1', what: 'text' }), page)).toEqual({
      ok: false,
      why: 'gone',
    });
    expect(await call('embedded-browser:selection', { viewId: 'v' }, page)).toBeNull();
    expect(
      await call('panel-agent:save-picture', { sessionId: 'chat-a', png: PNG }, page)
    ).toBeNull();
    expect(embedded.panelAgentPages).not.toHaveBeenCalled();
    expect(embedded.embeddedBrowserSelection).not.toHaveBeenCalled();
  });

  it('lists a chat’s pages after hearing its tier and provider', async () => {
    expect(await call('panel-agent:pages', agent())).toEqual([{ tab: 'p-1' }]);
    expect(embedded.siteAnswersHeard).toHaveBeenCalledWith('chat-a', 'public', 'claude_code');
    expect(embedded.panelAgentPages).toHaveBeenCalledWith(
      window,
      'chat-a',
      'public',
      'claude_code'
    );
  });

  it.each([
    ['no tier', { tier: undefined }],
    ['an unknown tier', { tier: 'institutional' }],
    ['no provider', { provider: undefined }],
    ['an empty provider', { provider: '' }],
    ['a provider over 200 characters', { provider: 'x'.repeat(201) }],
    ['no chat', { sessionId: undefined }],
  ])('refuses a request with %s rather than guess', async (_name, extra) => {
    expect(await call('panel-agent:pages', agent(extra))).toEqual([]);
    expect(embedded.siteAnswersHeard).not.toHaveBeenCalled();
  });

  it('reads a page’s text, and refuses a tab that is not a panel id', async () => {
    expect(
      await call('panel-agent:page', agent({ tab: 'p-3', what: 'text', maxChars: 500 }))
    ).toEqual({
      ok: true,
      text: 'page text',
    });
    expect(embedded.panelAgentPageText).toHaveBeenCalledWith(window, {
      sessionId: 'chat-a',
      tier: 'public',
      provider: 'claude_code',
      tab: 'p-3',
      maxChars: 500,
    });
    for (const tab of ['t1', 'p-0', 'p-01', '../p-1', 'p-12345678']) {
      expect(await call('panel-agent:page', agent({ tab, what: 'text' }))).toEqual({
        ok: false,
        why: 'gone',
      });
    }
  });

  it('pictures a page through the guard and writes it where the daemon reads it', async () => {
    const answer = (await call('panel-agent:page', agent({ tab: 'p-1', what: 'capture' }))) as {
      ok: true;
      path: string;
    };
    expect(picturePanelPage).toHaveBeenCalledWith(window, 'view-1', {
      sessionId: 'chat-a',
      tier: 'public',
      provider: 'claude_code',
    });
    expect(answer).toMatchObject({ ok: true, title: 'Lab', sourceRevision: 'rev-1' });
    expect(answer.path.startsWith(h.captureDir)).toBe(true);
    expect((await fs.stat(answer.path)).mode & 0o777).toBe(0o600);
    expect((await fs.stat(h.captureDir)).mode & 0o777).toBe(0o700);
  });

  it('passes the rule’s reason on when a picture is not allowed', async () => {
    vi.mocked(picturePanelPage).mockResolvedValueOnce({ ok: false, why: 'ask' });
    expect(await call('panel-agent:page', agent({ tab: 'p-1', what: 'capture' }))).toEqual({
      ok: false,
      why: 'ask',
    });
    expect(await fs.readdir(root)).toEqual([]);
  });

  it('saves a PNG for the renderer, and nothing that is not one', async () => {
    const file = (await call('panel-agent:save-picture', {
      sessionId: 'chat-a',
      png: PNG,
    })) as string;
    expect(file).toMatch(/browser-shot-[0-9a-f]{12}\.png$/);
    expect(await fs.readFile(file)).toEqual(PNG);
    expect(
      await call('panel-agent:save-picture', { sessionId: 'chat-a', png: Buffer.from('<svg/>') })
    ).toBeNull();
    expect(
      await call('panel-agent:save-picture', { sessionId: 'chat-a', png: 'base64' })
    ).toBeNull();
  });

  it('checks what pageHost binds and answers', async () => {
    await call('embedded-browser:bind', {
      viewId: 'v1',
      sessionId: 'chat-a',
      tab: 'p-2',
      hidden: false,
      openedBy: 'person',
    });
    await call('embedded-browser:bind', {
      viewId: 'v1',
      sessionId: null,
      tab: null,
      hidden: true,
      openedBy: 'agent',
    });
    await call('embedded-browser:bind', {
      viewId: 'v1',
      sessionId: 'chat-a',
      tab: 'x',
      hidden: false,
      openedBy: 'person',
    });
    await call('embedded-browser:bind', {
      viewId: 'v1',
      sessionId: 'chat-a',
      tab: 'p-2',
      hidden: 'no',
      openedBy: 'person',
    });
    await call('embedded-browser:bind', {
      viewId: 'v1',
      sessionId: 'chat-a',
      tab: 'p-2',
      hidden: false,
      openedBy: 'page',
    });
    expect(embedded.bindEmbeddedBrowser).toHaveBeenCalledTimes(2);
    await call('embedded-browser:answer-site', {
      viewId: 'v1',
      site: 'ucsf.edu',
      answer: 'yes',
      provider: 'codex',
    });
    await call('embedded-browser:answer-site', {
      viewId: 'v1',
      site: 'ucsf.edu',
      answer: 'always',
    });
    expect(embedded.answerEmbeddedBrowserSite).toHaveBeenCalledExactlyOnceWith(
      window,
      'v1',
      'ucsf.edu',
      'yes',
      'codex'
    );
  });

  it('takes a move to another provider as it is said, and nothing half said', async () => {
    await call('embedded-browser:chat-moved', { sessionId: 'chat-a', provider: 'versa_azure' });
    await call('embedded-browser:chat-moved', { sessionId: 'chat-a' });
    await call('embedded-browser:chat-moved', { sessionId: 7, provider: 'codex' });
    expect(embedded.chatMovedToProvider).toHaveBeenCalledExactlyOnceWith('chat-a', 'versa_azure');
  });
});

describe('writePanelPicture', () => {
  it('refuses a folder that is a link', async () => {
    const elsewhere = join(root, 'elsewhere');
    await fs.mkdir(elsewhere);
    const linked = join(root, 'linked');
    symlinkSync(elsewhere, linked);
    await expect(writePanelPicture(PNG, linked)).rejects.toThrow('not a plain folder');
    expect(await fs.readdir(elsewhere)).toEqual([]);
  });

  it('removes links and files older than a day before writing', async () => {
    const dir = join(root, 'captures');
    await fs.mkdir(dir, { mode: 0o755 });
    const old = join(dir, 'browser-shot-old.png');
    writeFileSync(old, 'x');
    const day = Date.now() / 1000 - 25 * 60 * 60;
    utimesSync(old, day, day);
    const fresh = join(dir, 'browser-shot-fresh.png');
    writeFileSync(fresh, 'x');
    symlinkSync(join(root, 'target'), join(dir, 'link.png'));
    const file = await writePanelPicture(PNG, dir);
    expect((await fs.readdir(dir)).sort()).toEqual(
      ['browser-shot-fresh.png', file.split('/').pop()].sort()
    );
    expect((await fs.stat(dir)).mode & 0o777).toBe(0o700);
  });
});
