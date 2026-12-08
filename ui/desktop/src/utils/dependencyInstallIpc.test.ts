/**
 * `dep:install` runs main's own installer for a named tool, so only a Biorouter window's own page
 * may ask for it: a frame inside that page (an artifact, a preview) or a view attached to the
 * window is refused before anything is probed or run, as the other main-process handlers that
 * act on this computer refuse them.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

// Declared with `var` because `vi.mock` factories are hoisted above every `let`/`const`, and
// the factories below close over these.
var handlers: Record<string, (event: unknown, ...args: unknown[]) => unknown> = {};
var spawned: Array<{ cmd: string; args: string[] }> = [];
var probes = 0;
var windowOf: (sender: unknown) => unknown = () => null;

vi.mock('electron', () => ({
  app: { getVersion: () => '1.0.0', getPath: () => '/tmp' },
  ipcMain: {
    handle: (channel: string, handler: (event: unknown, ...args: unknown[]) => unknown) => {
      handlers[channel] = handler;
    },
  },
  BrowserWindow: {
    getAllWindows: () => [],
    fromWebContents: (sender: unknown) => windowOf(sender),
  },
}));
vi.mock('./logger', () => ({ default: { info: vi.fn(), warn: vi.fn(), error: vi.fn() } }));
vi.mock('../biorouterd', () => ({ getBiorouterCliBinaryPath: () => '/nonexistent/biorouter' }));

vi.mock('child_process', async () => {
  // Every version probe finds nothing: the tool asked for is not installed.
  const execFile = (
    _cmd: string,
    _args: string[],
    _opts: unknown,
    cb: (e: Error | null, stdout: string, stderr: string) => void
  ) => {
    probes += 1;
    cb(Object.assign(new Error('not found'), { code: 'ENOENT' }), '', '');
    return {};
  };
  // `dependencyChecker` uses `promisify(execFile)`; a mock defines `promisify.custom` as Node's
  // own execFile does, or the promise resolves with the bare stdout.
  const promisifyCustom = (await import('util')).promisify.custom;
  (execFile as unknown as Record<symbol, unknown>)[promisifyCustom] = (
    cmd: string,
    args: string[],
    opts: unknown
  ) =>
    new Promise((resolve, reject) => {
      execFile(cmd, args, opts, (e, stdout, stderr) =>
        e ? reject(e) : resolve({ stdout, stderr })
      );
    });
  const spawn = (cmd: string, args: string[]) => {
    spawned.push({ cmd, args });
    return { stdout: { on: () => {} }, stderr: { on: () => {} }, on: () => {} };
  };
  return { execFile, spawn, default: { execFile, spawn } };
});

import { registerDependencyIpcHandlers } from './dependencyChecker';

/** A Biorouter window and its own page, whose main frame is `mainFrame`. */
function appWindow() {
  const mainFrame = { name: 'main frame' };
  const page = { mainFrame, send: vi.fn() };
  const win = { isDestroyed: () => false, webContents: page };
  return { mainFrame, page, win };
}

function install(event: unknown, dep: string) {
  const handler = handlers['dep:install'];
  expect(handler, 'dep:install is registered').toBeTypeOf('function');
  return handler(event, dep) as Promise<{ started: true } | { error: string }>;
}

beforeEach(() => {
  spawned = [];
  probes = 0;
  windowOf = () => null;
  registerDependencyIpcHandlers();
});

describe('dep:install', () => {
  it('runs nothing for a frame inside the window, such as an artifact or a preview', async () => {
    const { page, win } = appWindow();
    windowOf = (sender) => (sender === page ? win : null);

    const answer = await install({ sender: page, senderFrame: { name: 'an iframe' } }, 'codex');

    expect(answer).toEqual({ error: 'Install it from the Biorouter window.' });
    expect(spawned).toEqual([]);
    expect(probes).toBe(0);
  });

  it('runs nothing for a view attached to the window, or for a sender with no window', async () => {
    const { win } = appWindow();
    const viewFrame = { name: 'view frame' };
    const view = { mainFrame: viewFrame };
    windowOf = (sender) => (sender === view ? win : null);

    expect(await install({ sender: view, senderFrame: viewFrame }, 'codex')).toEqual({
      error: 'Install it from the Biorouter window.',
    });

    const orphan = { mainFrame: viewFrame };
    expect(await install({ sender: orphan, senderFrame: viewFrame }, 'codex')).toEqual({
      error: 'Install it from the Biorouter window.',
    });
    expect(spawned).toEqual([]);
    expect(probes).toBe(0);
  });

  it("runs main's own installer for the window's own page", async () => {
    const { mainFrame, page, win } = appWindow();
    windowOf = (sender) => (sender === page ? win : null);

    const answer = await install({ sender: page, senderFrame: mainFrame }, 'codex');

    expect(answer).toEqual({ started: true });
    expect(spawned).toHaveLength(1);
    expect(spawned[0].args[spawned[0].args.length - 1]).toBe('npm install -g @openai/codex@latest');
    expect(page.send).toHaveBeenCalledWith('dependency-event', {
      type: 'install-start',
      dep: 'codex',
    });
  });
});
