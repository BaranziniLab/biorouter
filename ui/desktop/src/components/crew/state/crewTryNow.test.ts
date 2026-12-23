import { EventEmitter } from 'node:events';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, render, renderHook } from '@testing-library/react';
import { createElement } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BROWSER_SURFACE_MARKER } from '../../../utils/surface';
import CrewApp from '../CrewApp';
import { useCrewOnlineSignal } from './crewTryNow';
import { CREW_AWAY_MS, installCrewTryNowSignals } from './crewTryNowMain';

const layout = vi.hoisted(() => ({ renders: 0 }));
vi.mock('../layout/CrewLayout', () => ({
  CrewLayout: () => {
    layout.renders += 1;
    return null;
  },
}));
vi.mock('../state/useCrewController', () => ({ useCrewController: () => ({}) }));
vi.mock('../../settings/capabilities/CapabilitiesSection', () => ({
  CapabilityDefault: () => null,
}));
vi.mock('../../ui/sidebar', () => ({ useSidebar: () => ({ setOpen: () => {} }) }));
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof' }),
}));

/** What each call of `fetch` asked for. */
function asked(request: ReturnType<typeof vi.fn>) {
  return request.mock.calls.map(([url, init]) => ({
    url: String(url),
    method: (init as RequestInit).method,
    why: (JSON.parse(String((init as RequestInit).body)) as { why: string }).why,
    proof: new Headers((init as RequestInit).headers).get('X-User-Action'),
  }));
}

const DAEMON = { baseUrl: 'http://127.0.0.1:4100', secretKey: 'secret', userActionKey: 'proof' };

function mainProcess(daemons = [DAEMON]) {
  const app = new EventEmitter();
  const powerMonitor = new EventEmitter();
  const clock = { now: 1_000_000 };
  // A request that never answers: nothing here may wait for it.
  const request = vi.fn(() => new Promise<Response>(() => {}));
  installCrewTryNowSignals({
    app,
    powerMonitor,
    daemons: () => daemons,
    request: request as unknown as typeof fetch,
    now: () => clock.now,
  });
  return { app, powerMonitor, clock, request };
}

describe('the main process tells the service to try now', () => {
  it('sends once per focus after a minute away and never waits', () => {
    const { app, clock, request } = mainProcess();

    // Opened: the first window in front is the person coming to Biorouter.
    app.emit('browser-window-focus');
    expect(asked(request)).toEqual([
      { url: `${DAEMON.baseUrl}/crew/try-now`, method: 'POST', why: 'app', proof: 'proof' },
    ]);

    // From one window to another, or back within the minute: nothing.
    app.emit('browser-window-blur');
    app.emit('browser-window-focus');
    app.emit('browser-window-focus');
    app.emit('browser-window-blur');
    clock.now += CREW_AWAY_MS - 1;
    app.emit('browser-window-focus');
    expect(request).toHaveBeenCalledTimes(1);

    // A minute away: once, although the first request never answered.
    app.emit('browser-window-blur');
    clock.now += CREW_AWAY_MS;
    app.emit('browser-window-focus');
    app.emit('browser-window-focus');
    expect(request).toHaveBeenCalledTimes(2);
  });

  it('sends when the computer wakes and when it is unlocked, with a limit of two seconds', () => {
    const timeout = vi.spyOn(AbortSignal, 'timeout');
    const { powerMonitor, request } = mainProcess();
    powerMonitor.emit('resume');
    powerMonitor.emit('unlock-screen');
    expect(asked(request).map((call) => call.why)).toEqual(['woke', 'unlocked']);
    expect(timeout.mock.calls).toEqual([[2_000], [2_000]]);
  });

  it('asks each service once, and none it holds no proof for', () => {
    const { powerMonitor, request } = mainProcess([
      DAEMON,
      { ...DAEMON },
      { ...DAEMON, baseUrl: 'http://127.0.0.1:4200', userActionKey: '' },
    ]);
    powerMonitor.emit('resume');
    expect(asked(request).map((call) => call.url)).toEqual([`${DAEMON.baseUrl}/crew/try-now`]);
  });

  it('keeps the minute away when no service was there to ask', () => {
    const daemons: (typeof DAEMON)[] = [];
    const { app, request } = mainProcess(daemons);
    app.emit('browser-window-focus');
    expect(request).not.toHaveBeenCalled();
    daemons.push(DAEMON);
    app.emit('browser-window-blur');
    app.emit('browser-window-focus');
    expect(request).toHaveBeenCalledTimes(1);
  });

  it('ignores a service that refuses or does not answer', async () => {
    const powerMonitor = new EventEmitter();
    installCrewTryNowSignals({
      app: new EventEmitter(),
      powerMonitor,
      daemons: () => [DAEMON],
      request: (() => Promise.reject(new Error('no service'))) as unknown as typeof fetch,
    });
    const unhandled = vi.fn();
    process.on('unhandledRejection', unhandled);
    powerMonitor.emit('resume');
    await new Promise((resolve) => setTimeout(resolve, 5));
    process.off('unhandledRejection', unhandled);
    expect(unhandled).not.toHaveBeenCalled();
  });

  // Against the source, as `main.menuBarIcon.test.ts` is: nothing can import `main.ts` here.
  it('is listening once the app is ready', () => {
    const main = readFileSync(join(__dirname, '../../../main.ts'), 'utf8');
    const ready = main.indexOf('async function appMain()');
    expect(ready).toBeGreaterThan(-1);
    expect(main.slice(ready)).toMatch(/^ {2}installCrewTryNowSignals\(\{ app, powerMonitor, /m);
  });
});

describe('a window tells the service to try now', () => {
  const request = vi.fn();
  beforeEach(() => {
    request.mockReset().mockReturnValue(new Promise<Response>(() => {}));
    vi.stubGlobal('fetch', request);
    vi.stubGlobal('electron', { getSecretKey: async () => 'secret' });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    delete document.documentElement.dataset.biorouterSurface;
  });

  /** Everything a window sent; the proof is read before a request leaves. */
  const sent = async (count: number) => {
    await vi.waitFor(() => expect(request).toHaveBeenCalledTimes(count));
    return asked(request);
  };

  it('sends when the Crew page opens', async () => {
    const page = createElement(MemoryRouter, null, createElement(CrewApp));
    const view = render(page);
    const [first] = await sent(1);
    expect(first).toMatchObject({ method: 'POST', why: 'crew', proof: 'proof' });
    expect(first.url).toMatch(/\/crew\/try-now$/);
    // Drawn without waiting for the answer, and once for the page, not once for each render.
    expect(layout.renders).toBeGreaterThan(0);
    view.rerender(createElement(MemoryRouter, null, createElement(CrewApp)));
    await act(async () => {});
    expect(request).toHaveBeenCalledTimes(1);
  });

  it('sends when the window comes online', async () => {
    const hook = renderHook(() => useCrewOnlineSignal());
    window.dispatchEvent(new Event('online'));
    expect(await sent(1)).toMatchObject([{ why: 'network', proof: 'proof' }]);
    hook.unmount();
    window.dispatchEvent(new Event('online'));
    await act(async () => {});
    expect(request).toHaveBeenCalledTimes(1);
  });

  it('sends nothing from a browser, where Crew needs the desktop app', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    renderHook(() => useCrewOnlineSignal());
    window.dispatchEvent(new Event('online'));
    await act(async () => {});
    expect(request).not.toHaveBeenCalled();
  });
});
