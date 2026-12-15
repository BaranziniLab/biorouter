import { act, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import InAppTerminalDock from './InAppTerminalDock';
import { requestClearTerminal, resetClearTerminalRegistry } from '../utils/terminalFocus';

/** What the dock uses of xterm, with a selection to copy and the handler it was given. */
interface FakeTerminal {
  selection: string;
  onKey?: (event: KeyboardEvent) => boolean;
  clear: ReturnType<typeof vi.fn>;
}

const terminals = vi.hoisted(() => [] as FakeTerminal[]);

vi.mock('@xterm/xterm', () => ({
  Terminal: class {
    selection = '';
    onKey?: (event: KeyboardEvent) => boolean;
    clear = vi.fn();
    dispose = vi.fn();
    focus = vi.fn();
    loadAddon = vi.fn();
    onData = vi.fn(() => ({ dispose: vi.fn() }));
    write = vi.fn();
    writeln = vi.fn();
    getSelection = () => this.selection;
    // xterm types into a textarea of its own, which is where focus is.
    open = (host: HTMLElement) => host.appendChild(document.createElement('textarea'));
    attachCustomKeyEventHandler = (handler: (event: KeyboardEvent) => boolean) => {
      this.onKey = handler;
    };
    constructor(public options: object) {
      terminals.push(this);
    }
  },
}));

vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class {
    fit = vi.fn();
    proposeDimensions = vi.fn(() => ({ cols: 80, rows: 18 }));
  },
}));

const writeText = vi.fn(() => Promise.resolve());

async function dockOn(platform: string) {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: {
      ...window.electron,
      platform,
      createTerminalSession: vi.fn(() => Promise.resolve({ success: true, sessionId: 'shell' })),
      disposeTerminalSession: vi.fn(() => Promise.resolve()),
      resizeTerminalSession: vi.fn(() => Promise.resolve()),
      writeTerminalSession: vi.fn(() => Promise.resolve()),
      onTerminalData: vi.fn(() => vi.fn()),
      onTerminalExit: vi.fn(() => vi.fn()),
    },
  });
  await act(async () => {
    render(<InAppTerminalDock open workingDir="/work" onClose={vi.fn()} />);
  });
  return terminals[0];
}

/** Gives the press to the terminal: whether the shell gets it, and whether the browser still does. */
function press(terminal: FakeTerminal, init: globalThis.KeyboardEventInit, type = 'keydown') {
  const event = new KeyboardEvent(type, { cancelable: true, ...init });
  return { shell: terminal.onKey?.(event), browser: !event.defaultPrevented };
}

const C = { key: 'C', code: 'KeyC', ctrlKey: true, shiftKey: true };
const V = { key: 'V', code: 'KeyV', ctrlKey: true, shiftKey: true };
const ctrl = (key: string) => ({ key, code: `Key${key.toUpperCase()}`, ctrlKey: true });

beforeEach(() => {
  terminals.length = 0;
  writeText.mockClear();
  resetClearTerminalRegistry();
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: undefined });
});

describe.each(['win32', 'linux'])('copy and paste in the terminal on %s', (platform) => {
  it.each([
    ['Ctrl+Shift+C', C],
    ['Ctrl+Insert', { key: 'Insert', code: 'Insert', ctrlKey: true }],
  ])('%s copies the selection, and the shell does not see it', async (_name, keys) => {
    const terminal = await dockOn(platform);
    terminal.selection = 'cargo test';
    expect(press(terminal, keys)).toEqual({ shell: false, browser: false });
    expect(writeText).toHaveBeenCalledExactlyOnceWith('cargo test');
    // The key coming up is no second copy.
    press(terminal, keys, 'keyup');
    expect(writeText).toHaveBeenCalledTimes(1);
  });

  it('leaves the clipboard alone with nothing selected', async () => {
    const terminal = await dockOn(platform);
    expect(press(terminal, C).shell).toBe(false);
    expect(writeText).not.toHaveBeenCalled();
  });

  it.each([
    ['Ctrl+Shift+V', V],
    ['Shift+Insert', { key: 'Insert', code: 'Insert', shiftKey: true }],
  ])('%s is left to the browser, which pastes', async (_name, keys) => {
    const terminal = await dockOn(platform);
    expect(press(terminal, keys)).toEqual({ shell: false, browser: true });
  });

  it('sends Ctrl+C and Ctrl+V to the shell, with a selection or without', async () => {
    const terminal = await dockOn(platform);
    terminal.selection = 'cargo test';
    for (const key of ['c', 'v']) {
      expect(press(terminal, ctrl(key))).toEqual({ shell: true, browser: true });
    }
    expect(writeText).not.toHaveBeenCalled();
  });
});

describe('the terminal on macOS', () => {
  it('takes no key from the shell', async () => {
    const terminal = await dockOn('darwin');
    terminal.selection = 'cargo test';
    for (const keys of [C, V, ctrl('c')]) {
      expect(press(terminal, keys)).toEqual({ shell: true, browser: true });
    }
    expect(writeText).not.toHaveBeenCalled();
  });

  it('is cleared only while it has focus', async () => {
    const terminal = await dockOn('darwin');
    const elsewhere = document.body.appendChild(document.createElement('input'));
    elsewhere.focus();
    expect(requestClearTerminal()).toBe(false);
    expect(terminal.clear).not.toHaveBeenCalled();

    document.querySelector<HTMLElement>('[data-terminal-pane] textarea')?.focus();
    expect(requestClearTerminal()).toBe(true);
    expect(terminal.clear).toHaveBeenCalledTimes(1);
    elsewhere.remove();
  });
});
