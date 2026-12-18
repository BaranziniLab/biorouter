import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { BrxtManifest } from '../types/brxt';

const getExtensions = vi.hoisted(() => vi.fn(async () => []));
vi.mock('./ConfigContext', () => ({
  useConfig: () => ({ getExtensions }),
  usePrivacyTiersEnabled: () => true,
}));

import { BrxtInstallModal } from './BrxtInstallModal';
import { BRXT_INSTALL_COPY as COPY } from './brxtInstallCopy';
import { toastService } from '../toasts';

const MANIFEST: BrxtManifest = {
  name: 'tubeagent',
  display_name: 'Tube Agent',
  description: 'Keeps a freezer list.',
  version: '0.1.0',
  entry_point: 'main.py',
  repository: 'https://github.com/example/tubeagent',
  tools_count: 2,
  env_vars: [],
};

const MISSING = 'This extension has no icon yet, so it shows a plain one.';

afterEach(() => {
  cleanup();
  delete (window as unknown as { electron?: unknown }).electron;
  getExtensions.mockClear();
});

/**
 * The install answer carries one sentence about the extension's icon when it shows the plain
 * mark, and the notice that says it installed says it once; an extension whose icon is fine gets
 * the plain notice.
 */
describe('BrxtInstallModal: the icon sentence', () => {
  for (const [iconNote, expected] of [
    [MISSING, `${COPY.installedToast}. ${MISSING}`],
    [undefined, COPY.installedToast],
  ] as const) {
    it(iconNote ? 'adds the sentence to the notice' : 'says only that it installed', async () => {
      const toastSuccess = vi.spyOn(toastService, 'success').mockImplementation(() => undefined);
      (window as unknown as { electron: unknown }).electron = {
        validateBrxtBundle: vi.fn(async () => ({ manifest: MANIFEST, skillsPreview: [] })),
        installBrxtBundle: vi.fn(async () => ({
          success: true,
          enrolled: true,
          enabled: true,
          installDir: '/ext/tubeagent',
          manifest: MANIFEST,
          ...(iconNote ? { iconNote } : {}),
        })),
      };
      render(
        <BrxtInstallModal
          onClose={() => {}}
          onInstalled={() => {}}
          preloadedFilePath="/tmp/tube.brxt"
        />
      );

      await userEvent
        .setup()
        .click(await screen.findByRole('button', { name: 'Install extension' }));

      await waitFor(() => expect(toastSuccess).toHaveBeenCalled());
      expect(toastSuccess).toHaveBeenCalledWith({ title: MANIFEST.display_name, msg: expected });
      toastSuccess.mockRestore();
    });
  }
});
