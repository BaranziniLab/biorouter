import { useCallback, useEffect, useState } from 'react';
import type { DependencyEvent, DependencyInfo } from './dependencyChecker';
import { isBrowserSurface } from './surface';

/**
 * Installing a model runtime or a coding agent from the renderer: a Models row's **Install** and a
 * chat's install card (`ModelStepCard`) share this.
 *
 * ⚠ **What the person sees is what runs.** The command a surface shows is the one main's own list
 * returns for the name (`dep:check` with `names`), and **Install** asks main to run that same
 * entry by name (`dep:install`). Nothing here, and nothing a daemon or a model sends, ever hands
 * main a command line.
 *
 * ⚠ **Only on the computer the daemon runs on.** Main installs on the computer the app runs on.
 * That is the daemon's computer only when main started the daemon itself
 * (`BIOROUTER_LOCAL_BACKEND`), so with an external backend, or in a `biorouter serve` browser, a
 * surface shows a command to run on the server and offers no button.
 */

/** The ids `models__change install` and a step card name, mapped to main's dependency names. */
const DEP_FOR_TARGET: Record<string, string> = {
  claude_code: 'claude',
  codex: 'codex',
  ollama: 'ollama',
  node: 'node',
};

/**
 * Names main's list may give one tool. `biorouter doctor` calls Node.js `node`; main's own
 * probes, which answer when the bundled CLI cannot, call it `npm`.
 */
const SAME_DEPENDENCY: Record<string, readonly string[]> = {
  node: ['node', 'npm'],
};

/** Main's dependency name for an install target, or `undefined` for one this app does not know. */
export function dependencyForTarget(target: string): string | undefined {
  return Object.prototype.hasOwnProperty.call(DEP_FOR_TARGET, target)
    ? DEP_FOR_TARGET[target]
    : undefined;
}

/** Whether main's entry `entryName` is the tool asked for as `name`. */
function isTheDependency(entryName: string, name: string): boolean {
  const names = Object.prototype.hasOwnProperty.call(SAME_DEPENDENCY, name)
    ? SAME_DEPENDENCY[name]
    : [name];
  return names.includes(entryName);
}

/** Whether this window's main process installs on the computer the daemon runs on. */
export function installsOnTheDaemonsComputer(): boolean {
  if (isBrowserSurface() || typeof window === 'undefined') return false;
  return window.appConfig?.get('BIOROUTER_LOCAL_BACKEND') === true;
}

/** How main would install `name` on this computer, or `null` when it has no entry for it. */
export async function readInstall(name: string): Promise<DependencyInfo | null> {
  const check = typeof window === 'undefined' ? undefined : window.electron?.checkDependencies;
  if (typeof check !== 'function') return null;
  try {
    const deps = await check({ names: [name] });
    return deps.find((dep) => isTheDependency(dep.name, name)) ?? null;
  } catch {
    return null;
  }
}

/** Where an install started from this window stands. */
export type InstallRun =
  | { state: 'idle' }
  | { state: 'running' }
  | { state: 'done'; version: string | null }
  | { state: 'failed'; error: string };

/**
 * Main's entry for `name` on this computer (`null` while it is read, or where there is none) and a
 * run of it. `start` asks main to run its own entry; the run's end comes back on the
 * `dependency-event` channel, for this name only.
 */
export function useOnRequestInstall(name: string | undefined, enabled: boolean) {
  const [info, setInfo] = useState<DependencyInfo | null>(null);
  const [read, setRead] = useState(false);
  const [run, setRun] = useState<InstallRun>({ state: 'idle' });

  useEffect(() => {
    let live = true;
    setInfo(null);
    setRead(false);
    if (!name || !enabled) {
      setRead(true);
      return;
    }
    void readInstall(name).then((found) => {
      if (!live) return;
      setInfo(found);
      setRead(true);
    });
    return () => {
      live = false;
    };
  }, [name, enabled]);

  // Main runs and reports its own entry, by the name its list gives it.
  const entryName = info?.name ?? name;

  useEffect(() => {
    if (!entryName || !enabled) return;
    const on = typeof window === 'undefined' ? undefined : window.electron?.on;
    if (typeof on !== 'function') return;
    return on('dependency-event', (_event, ...args) => {
      const payload = args[0] as DependencyEvent | undefined;
      if (!payload || payload.dep !== entryName) return;
      if (payload.type === 'install-start') setRun({ state: 'running' });
      if (payload.type === 'install-done') {
        setRun(
          payload.installed
            ? { state: 'done', version: payload.version ?? null }
            : { state: 'failed', error: '' }
        );
      }
      if (payload.type === 'install-error') {
        setRun({ state: 'failed', error: payload.error ?? '' });
      }
    });
  }, [entryName, enabled]);

  const start = useCallback(async () => {
    if (!entryName) return;
    const install = typeof window === 'undefined' ? undefined : window.electron?.installDependency;
    if (typeof install !== 'function') return;
    setRun({ state: 'running' });
    try {
      const answer = await install(entryName);
      if ('error' in answer) setRun({ state: 'failed', error: answer.error });
    } catch (error) {
      setRun({ state: 'failed', error: error instanceof Error ? error.message : String(error) });
    }
  }, [entryName]);

  return { info, read, run, start };
}
