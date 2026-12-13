import { isBrowserSurface } from '../../utils/surface';
import { useEffect, useRef } from 'react';
import { useConfig } from '../ConfigContext';
import { recall, rememberIfUnknown, type LastKnownKey } from './lastKnown';
import {
  APPROVAL_MODE_KEY,
  MAX_TURNS_KEY,
  approvalModeFromConfig,
  maxTurnsFromConfig,
} from './mode/storedSettings';
import { ANNOUNCE_ONLY_KEY, OPEN_SUBAGENT_TABS_KEY } from './app/WorkspaceSettingsSection';
import { COST_TRACKING_ENABLED } from '../../updates';
import { warmUsageSnapshot } from './usage/loadUsage';

type ReadConfig = (key: string, isSecret: boolean) => Promise<unknown>;

// Seed the first view of pending controls. A slower read must never overwrite a newer answer.
export function warmSettings(read: ReadConfig): void {
  const ask = (key: LastKnownKey, get: () => Promise<unknown>) => {
    if (recall(key) !== undefined) return;
    // `then` turns a synchronous throw (a main-process bridge that is not there) into a rejection.
    void Promise.resolve()
      .then(get)
      .then(
        (value) => rememberIfUnknown(key, value),
        () => {}
      );
  };

  ask('approvalMode', async () => approvalModeFromConfig(await read(APPROVAL_MODE_KEY, false)));
  ask('maxTurns', async () => maxTurnsFromConfig(await read(MAX_TURNS_KEY, false)));
  ask('announceOnly', async () => (await read(ANNOUNCE_ONLY_KEY, false)) === true);
  ask('openSubagentTabs', async () => (await read(OPEN_SUBAGENT_TABS_KEY, false)) === true);
  if (!isBrowserSurface()) {
    ask('menuBarIcon', () => window.electron.getMenuBarIconState());
    ask('wakelock', () => window.electron.getWakelockState());
    ask('spellcheck', () => window.electron.getSpellcheckState());
    ask('dockIcon', async () => {
      if (window.electron.platform !== 'darwin') return undefined;
      return window.electron.getDockIconState();
    });
  }
  if (COST_TRACKING_ENABLED) warmUsageSnapshot();
}

/** Run {@link warmSettings} once when Settings mounts. */
export function useWarmSettings(): void {
  const { read } = useConfig();
  const readRef = useRef(read);
  readRef.current = read;
  useEffect(() => {
    warmSettings((key, isSecret) => readRef.current(key, isSecret));
  }, []);
}
