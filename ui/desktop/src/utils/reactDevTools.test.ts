import { describe, expect, it, vi } from 'vitest';
import type { Session } from 'electron';
import {
  installReactDevTools,
  reactDevToolsReference,
  resolveDevtoolsInstaller,
} from './reactDevTools';

const REACT = { id: 'fmkadmapgofadopljbjfkapdkoienihi' };
const session = {} as Session;

/** The CommonJS module object `electron-devtools-installer` 4.0.0 exports. */
function commonJsModule(install: unknown) {
  return {
    __esModule: true,
    default: install,
    installExtension: install,
    REACT_DEVELOPER_TOOLS: REACT,
  };
}

describe('resolveDevtoolsInstaller', () => {
  const install = vi.fn(async () => undefined);

  it('finds the function behind every shape a bundler hands over', () => {
    // The Vite main build: the default import is the whole module object (the launch crash).
    expect(resolveDevtoolsInstaller(commonJsModule(install))).toBe(install);
    // A bundler that honours `__esModule`: the default import is the function itself.
    expect(resolveDevtoolsInstaller(install)).toBe(install);
    // A namespace import wrapped once more by an interop helper.
    expect(resolveDevtoolsInstaller({ default: commonJsModule(install) })).toBe(install);
    // Only the named export.
    expect(resolveDevtoolsInstaller({ installExtension: install })).toBe(install);
  });

  it('answers null, not a throw, when no shape holds a function', () => {
    expect(resolveDevtoolsInstaller({})).toBeNull();
    expect(resolveDevtoolsInstaller({ default: { default: {} } })).toBeNull();
    expect(resolveDevtoolsInstaller(null)).toBeNull();
    expect(resolveDevtoolsInstaller(undefined)).toBeNull();
    const cycle: { default?: unknown } = {};
    cycle.default = cycle;
    expect(resolveDevtoolsInstaller(cycle)).toBeNull();
  });

  it('reads React Developer Tools from the same module', () => {
    expect(reactDevToolsReference(commonJsModule(install))).toBe(REACT);
    expect(reactDevToolsReference({ default: commonJsModule(install) })).toBe(REACT);
    expect(reactDevToolsReference({ default: install })).toBeNull();
  });
});

describe('installReactDevTools', () => {
  it('installs into the window session and logs one line', async () => {
    const install = vi.fn(async () => ({ name: 'React Developer Tools' }));
    const log = { info: vi.fn() };

    await installReactDevTools(commonJsModule(install), session, log);

    expect(install).toHaveBeenCalledWith(REACT, {
      loadExtensionOptions: { allowFileAccess: true },
      session,
    });
    expect(log.info.mock.calls).toEqual([['added react dev tools']]);
  });

  it('logs one line and resolves when the installer throws synchronously', async () => {
    const install = vi.fn(() => {
      throw new TypeError('installExtension is not a function');
    });
    const log = { info: vi.fn() };

    await expect(installReactDevTools(commonJsModule(install), session, log)).resolves.toBe(
      undefined
    );
    expect(log.info).toHaveBeenCalledTimes(1);
    expect(log.info.mock.calls[0][0]).toBe('failed to install react dev tools:');
  });

  it('logs one line and resolves when the install rejects', async () => {
    const install = vi.fn(async () => {
      throw new Error('offline');
    });
    const log = { info: vi.fn() };

    await expect(installReactDevTools(commonJsModule(install), session, log)).resolves.toBe(
      undefined
    );
    expect(log.info).toHaveBeenCalledTimes(1);
    expect(log.info.mock.calls[0][0]).toBe('failed to install react dev tools:');
  });

  it('logs one line and calls nothing when the module offers no installer', async () => {
    const log = { info: vi.fn() };

    await installReactDevTools({ REACT_DEVELOPER_TOOLS: REACT }, session, log);

    expect(log.info).toHaveBeenCalledTimes(1);
  });

  /** What `main.ts` passes: the real module, as this test runner loads it. */
  it('resolves the installed package itself', async () => {
    const real = await import('electron-devtools-installer');
    expect(resolveDevtoolsInstaller(real)).toBeTypeOf('function');
    expect(reactDevToolsReference(real)?.id).toBeTypeOf('string');
  });
});

describe('main.ts', () => {
  it('asks for the dev tools only through the guarded helper, and only when not packaged', async () => {
    const { readFileSync } = await import('node:fs');
    const { join } = await import('node:path');
    const source = readFileSync(join(process.cwd(), 'src', 'main.ts'), 'utf8');
    // The default import was bound to the module object by the main build; nothing may call it.
    expect(source).not.toMatch(/import\s+installExtension\b/);
    expect(source).not.toMatch(/\binstallExtension\s*\(/);
    const call = source.indexOf('installReactDevTools(devtoolsInstaller');
    expect(call).toBeGreaterThan(-1);
    const guard = source.lastIndexOf('if (!app.isPackaged) {', call);
    expect(guard).toBeGreaterThan(-1);
    expect(source.slice(guard, call)).not.toContain('}');
  });
});
