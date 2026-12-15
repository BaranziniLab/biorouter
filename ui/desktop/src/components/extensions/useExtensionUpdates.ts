import { useCallback, useEffect, useRef, useState } from 'react';
import type { ExtensionUpdateEvent, ExtensionUpdateRow } from '../../utils/extensionUpdater';
import { toastError } from '../../toasts';
import { useConfig } from '../ConfigContext';
import { refreshSkillCatalog } from '../../api';

export function useExtensionUpdates() {
  const { getExtensions, extensionsList } = useConfig();
  const [inventory, setInventory] = useState<ExtensionUpdateRow[]>([]);
  // True once the first read settles, failed or not; at once where there is none to make.
  const [ready, setReady] = useState(() => !window.electron?.extensionUpdateInventory);
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);
  const running = useRef<'checking' | 'applying' | null>(null);
  const generation = useRef(0);

  const read = useCallback(async () => {
    const request = ++generation.current;
    try {
      const rows = await window.electron?.extensionUpdateInventory?.();
      if (rows && request === generation.current) setInventory(rows);
    } catch {
      if (request === generation.current) {
        setInventory([]);
        setStatus('Could not read installed extension versions.');
      }
    } finally {
      if (request === generation.current) setReady(true);
    }
  }, []);

  useEffect(() => {
    void read();
    return () => {
      generation.current += 1;
    };
  }, [read, extensionsList]);

  const refresh = useCallback(async () => {
    await Promise.all([
      read(),
      getExtensions(true).catch(() =>
        toastError({
          title: 'Could not refresh extensions',
          msg: 'Try refreshing the marketplace again.',
        })
      ),
      refreshSkillCatalog({ query: {}, throwOnError: true }).catch(() =>
        toastError({
          title: 'Could not refresh bundled skills',
          msg: 'Refresh the Skills page to try again.',
        })
      ),
    ]);
  }, [read, getExtensions]);

  const onUpdate = useCallback(
    (event: ExtensionUpdateEvent) => {
      // A held release or failed acceptance can end without an all-done event.
      // Main serializes inventory reads after the operation that issued the notice.
      if (event.type === 'update-held' || event.type === 'update-error') {
        if (!running.current) setStatus('');
        void read();
      } else if (event.type === 'all-done' && running.current !== 'applying') {
        if (!running.current) setStatus('');
        if (event.updatedCount) void refresh();
        else void read();
      }
    },
    [read, refresh]
  );

  useEffect(() => window.electron?.onExtensionUpdateEvent?.(onUpdate), [onUpdate]);

  async function run(keys?: string[]) {
    if (running.current || keys?.length === 0) return;
    const { applyExtensionUpdates, checkExtensionUpdates } = window.electron;
    if (!applyExtensionUpdates || !checkExtensionUpdates) return;
    running.current = keys ? 'applying' : 'checking';
    setBusy(true);
    setStatus(keys ? 'Updating extensions…' : 'Checking for updates…');
    try {
      if (keys) {
        await applyExtensionUpdates(keys);
        setStatus('');
      } else {
        const rows = await checkExtensionUpdates();
        const n = rows.filter((row) => row.updateVersion && !row.held && !row.checkFailed).length;
        const missed = rows.filter((row) => row.checkFailed).length;
        const held = rows.filter((row) => row.held).length;
        setStatus(
          [
            n === 1
              ? '1 update available.'
              : n
                ? `${n} updates available.`
                : 'No automatic updates available.',
            missed ? `Could not check ${missed}.` : '',
            held ? `${held} awaiting review.` : '',
          ]
            .filter(Boolean)
            .join(' ')
        );
      }
    } catch (error) {
      setStatus(error instanceof Error ? error.message : 'Could not check or update extensions.');
    } finally {
      if (keys) await refresh();
      else await read();
      running.current = null;
      setBusy(false);
    }
  }

  return { inventory, ready, status, busy, refresh, run };
}
