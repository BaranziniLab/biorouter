import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../../toasts', async (original) => ({
  ...(await original<typeof import('../../toasts')>()),
  toastError: vi.fn(),
}));

import { ThemeProvider } from '../../contexts/ThemeContext';
import { toastError } from '../../toasts';
import { OPEN_IN_BROWSER_COPY } from '../../utils/openInBrowser';
import PanelViewer from './ArtifactViewer';
import {
  useLayoutEffect as useShimLayoutEffect,
  useState as useShimState,
  type ComponentProps as ShimProps,
} from 'react';
import { beforeEach as beforeEachShim } from 'vitest';
import type { ArtifactSource as ShimSource } from './artifactTypes';
import { resetPanelStoreForTests } from './panel/panelStore';
import { openSourceInPanel } from './panel/usePanel';
import { resetPageHostForTests } from './web/pageHost';

/**
 * The chat whose side panel this test draws: a new chat for each test, so a viewer an earlier
 * test left mounted (one that timed out) draws its own chat and not this one.
 */
let TEST_PANEL: `chat:${string}` = 'chat:viewer-test-0';
let testPanelSerial = 0;

/**
 * The panel as a chat shows it: `artifact` opened in the chat's panel the way BaseChat opens a
 * card from the transcript, and the viewer drawing that panel's tabs from the store.
 */
function ArtifactViewer({
  artifact,
  onOpenArtifact: _onOpenArtifact,
  ...props
}: Omit<ShimProps<typeof PanelViewer>, 'panelKey'> & {
  artifact: ShimSource | null;
  onOpenArtifact?: (artifact: ShimSource) => void;
}) {
  // The chat this viewer mounted with stays its chat.
  const [panelKey] = useShimState(() => TEST_PANEL);
  useShimLayoutEffect(() => {
    if (artifact) openSourceInPanel(panelKey, artifact);
  }, [artifact, panelKey]);
  return <PanelViewer panelKey={panelKey} {...props} />;
}

beforeEachShim(() => {
  resetPanelStoreForTests();
  resetPageHostForTests();
  TEST_PANEL = `chat:viewer-test-${++testPanelSerial}`;
});

/**
 * "Open in default browser" on a live app's link used to do nothing at all: the main process
 * refused the literal IP and only logged it. It now opens the app through a fresh launch link,
 * and when that fails the panel says why.
 */
function installElectronMock(openExternal: ReturnType<typeof vi.fn>) {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: {
      openExternal,
      embeddedBrowser: { isManagedAppUrl: vi.fn(async () => false) },
    },
  });
}

afterEach(() => vi.clearAllMocks());

describe('opening a live app’s link in the browser from the panel', () => {
  const appLink = 'http://127.0.0.1:51851/apps/cohort-explorer/';

  function renderAppLink() {
    render(
      <ThemeProvider>
        <ArtifactViewer
          artifact={{ kind: 'externalUrl', title: 'Cohort explorer', url: appLink }}
          onClose={vi.fn()}
          onOpenArtifact={vi.fn()}
        />
      </ThemeProvider>
    );
  }

  it('shows the main process’s reason when the app could not be opened', async () => {
    const openExternal = vi.fn(async () => ({
      ok: false,
      message: 'This application no longer exists.',
    }));
    installElectronMock(openExternal);
    renderAppLink();
    await userEvent.click(await screen.findByRole('button', { name: /open in default browser/i }));
    expect(openExternal).toHaveBeenCalledWith(appLink);
    expect(toastError).toHaveBeenCalledWith({
      title: OPEN_IN_BROWSER_COPY.failedTitle,
      msg: 'This application no longer exists.',
    });
  });

  it('says nothing when the app opened', async () => {
    const openExternal = vi.fn(async () => ({ ok: true }));
    installElectronMock(openExternal);
    renderAppLink();
    await userEvent.click(await screen.findByRole('button', { name: /open in default browser/i }));
    expect(openExternal).toHaveBeenCalledWith(appLink);
    expect(toastError).not.toHaveBeenCalled();
  });
});
