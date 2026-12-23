import type { Session } from 'electron';
import type { ExtensionReference, InstallExtensionOptions } from 'electron-devtools-installer';
import { errorKind } from './logText';

/**
 * React Developer Tools for an unpackaged (development) app, installed so a failure can never
 * stop the app starting.
 *
 * Why this is a module of its own: `main.ts` did
 * `import installExtension, { REACT_DEVELOPER_TOOLS } from 'electron-devtools-installer'`, and
 * the Vite main-process build binds that default import to the whole CommonJS module object
 * (`const installExtension = require("electron-devtools-installer")`), whose function is its
 * `.default`. Calling the object threw "installExtension is not a function" while the first
 * window was being created, so every unpackaged launch of that build died with no window (and,
 * launched straight from Electron, hung behind an invisible error dialog;
 * `docs/desktop-ui/launching-the-dev-gui.md`, failure 5). The installer's `.catch` covered a
 * rejected promise, never that synchronous throw.
 *
 * The installer is resolved here from whatever shape the bundler hands over, and the call is
 * wrapped so a throw or a rejection logs one line and nothing else.
 */

type InstallDevtools = (
  extensionReference: ExtensionReference | string,
  options?: InstallExtensionOptions
) => Promise<unknown>;

/** The ways a bundler can hand over a CommonJS module: the function itself, or an object
 * holding it as `default` (once or twice wrapped) or by its own name. */
function candidates(module: unknown): unknown[] {
  const seen: unknown[] = [];
  let current: unknown = module;
  for (let depth = 0; depth < 3 && current != null && !seen.includes(current); depth++) {
    seen.push(current);
    if (typeof current === 'function') break;
    current = (current as { default?: unknown }).default;
  }
  return seen;
}

/** The installer function in `module`, or `null` when none of its shapes holds one. */
export function resolveDevtoolsInstaller(module: unknown): InstallDevtools | null {
  for (const candidate of candidates(module)) {
    if (typeof candidate === 'function') return candidate as InstallDevtools;
    const named = (candidate as { installExtension?: unknown }).installExtension;
    if (typeof named === 'function') return named as InstallDevtools;
  }
  return null;
}

/** React Developer Tools' reference, read from the same module the installer came from. */
export function reactDevToolsReference(module: unknown): ExtensionReference | null {
  for (const candidate of candidates(module)) {
    const reference = (candidate as { REACT_DEVELOPER_TOOLS?: unknown }).REACT_DEVELOPER_TOOLS;
    if (
      reference &&
      typeof reference === 'object' &&
      typeof (reference as ExtensionReference).id === 'string'
    ) {
      return reference as ExtensionReference;
    }
  }
  return null;
}

interface DevToolsLog {
  info: (...args: unknown[]) => void;
}

/**
 * Install React Developer Tools into `session`. Never throws and never rejects: whatever goes
 * wrong (no installer in the module, a synchronous throw, a rejected download) is one log line,
 * because a development aid must not take the app down with it. The caller still decides
 * whether to ask at all (`main.ts` asks only when the app is not packaged).
 */
export async function installReactDevTools(
  module: unknown,
  session: Session,
  log: DevToolsLog
): Promise<void> {
  try {
    const install = resolveDevtoolsInstaller(module);
    const reference = reactDevToolsReference(module);
    if (!install || !reference) {
      log.info('react dev tools not installed: electron-devtools-installer offers no installer');
      return;
    }
    await install(reference, { loadExtensionOptions: { allowFileAccess: true }, session });
    log.info('added react dev tools');
  } catch (error) {
    log.info('failed to install react dev tools:', errorKind(error));
  }
}
