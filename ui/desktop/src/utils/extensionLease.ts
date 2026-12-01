import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { clearTimeout, setTimeout } from 'node:timers';
import { readBoundedFile } from './safeZip';

export interface ExtensionLease {
  check: () => void;
  release: () => Promise<void>;
}

/** The bundled daemon owns the OS lock until this pipe closes, including on desktop exit. */
export async function acquireExtensionLease(
  name: string,
  registryId?: string,
  declaredNames: readonly string[] = []
): Promise<ExtensionLease> {
  const { app } = await import('electron');
  const { getBiorouterdBinaryPath } = await import('../biorouterd');
  const args = ['extension-lease'];
  if (registryId) args.push(`--registry-id=${registryId}`);
  for (const name of new Set(declaredNames)) args.push(`--declared-name=${name}`);
  args.push('--', name);
  const child = spawn(getBiorouterdBinaryPath(app), args, {
    stdio: ['pipe', 'pipe', 'ignore'],
    windowsHide: true,
  });
  // A spawn failure emits error followed by close. Keep one settlement for all exit paths.
  const closed = new Promise<void>((resolve) => child.once('close', () => resolve()));
  const lines = createInterface({ input: child.stdout });
  const failed = once(child, 'error').then(([error]) => {
    throw error;
  });
  child.stdin.on('error', () => {
    /* A failed or exited helper has closed its pipe. */
  });
  let stopTimer: (() => void) | undefined;
  let handshake: { marker: string; generation: string };
  try {
    const ready = await Promise.race([
      once(lines, 'line').then(([line]) => String(line)),
      failed,
      closed.then(() => undefined),
      new Promise<undefined>((resolve) => {
        const timer = setTimeout(() => resolve(undefined), 15_000);
        stopTimer = () => clearTimeout(timer);
      }),
    ]);
    if (!ready)
      throw new Error(
        'Another operation is using this extension or the installation lock is unavailable.'
      );
    const reply = JSON.parse(ready);
    if (typeof reply.error === 'string') throw new Error(reply.error);
    handshake = reply;
    if (
      typeof handshake.marker !== 'string' ||
      typeof handshake.generation !== 'string' ||
      !/^[0-9a-f-]{36}$/.test(handshake.generation)
    )
      throw new Error('Invalid extension lock response.');
  } catch (error) {
    child.stdin.end();
    if (child.pid && child.exitCode === null && child.signalCode === null) child.kill();
    await closed;
    throw error;
  } finally {
    stopTimer?.();
    lines.close();
  }
  return {
    check() {
      if (
        child.exitCode !== null ||
        child.signalCode !== null ||
        readBoundedFile(handshake.marker, 36, 'extension lease', true).toString('utf8') !==
          handshake.generation
      )
        throw new Error('The extension installation lock was interrupted.');
    },
    async release() {
      child.stdin.end();
      await closed;
    },
  };
}
