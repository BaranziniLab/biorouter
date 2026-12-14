import { describe, expect, it, vi, beforeEach } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import {
  AutomaticTabsRow,
  ANNOUNCE_ONLY_KEY,
  OPEN_SUBAGENT_TABS_KEY,
} from './WorkspaceSettingsSection';

const config = vi.hoisted(() => ({ upsert: vi.fn(), read: vi.fn() }));
vi.mock('../../ConfigContext', () => ({ useConfig: () => config }));

describe('Exiting Never', () => {
  beforeEach(() => {
    config.read.mockReset().mockImplementation(async (key) => key === ANNOUNCE_ONLY_KEY);
    config.upsert.mockReset();
  });

  it('waits for the subagent preference before lifting the override, even across visits', async () => {
    const user = userEvent.setup();
    let release!: () => void;
    config.upsert.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        })
    );
    const visit = render(<AutomaticTabsRow />);
    await user.click(await screen.findByRole('button', { name: /automatically Never/ }));
    await user.click(screen.getByRole('menuitemradio', { name: 'Always' }));
    expect(config.upsert.mock.calls).toEqual([[OPEN_SUBAGENT_TABS_KEY, true, false]]);
    expect(screen.getByTestId('automatic-tabs-trigger')).toBeDisabled();
    visit.unmount();
    config.read.mockImplementation(async (key) => key === OPEN_SUBAGENT_TABS_KEY);
    render(<AutomaticTabsRow />);
    expect(screen.getByTestId('automatic-tabs-trigger')).toBeDisabled();
    expect(config.read).toHaveBeenCalledTimes(2);
    await act(async () => release());
    await waitFor(() =>
      expect(screen.getByTestId('automatic-tabs-trigger')).toHaveTextContent('Always')
    );
    expect(config.upsert.mock.calls).toEqual([
      [OPEN_SUBAGENT_TABS_KEY, true, false],
      [ANNOUNCE_ONLY_KEY, false, false],
    ]);
  });

  it.each([false, true])(
    'reports failure and rereads both keys (partial save %s)',
    async (partial) => {
      const user = userEvent.setup();
      if (partial) config.upsert.mockResolvedValueOnce(undefined);
      config.upsert.mockRejectedValueOnce(new Error('refused'));
      render(<AutomaticTabsRow />);
      await user.click(await screen.findByRole('button', { name: /automatically Never/ }));
      await user.click(screen.getByRole('menuitemradio', { name: 'Always' }));
      expect(await screen.findByRole('alert')).toHaveTextContent(
        partial ? /Never could not/ : /Could not save/
      );
      expect(config.read.mock.calls.slice(2)).toEqual([
        [ANNOUNCE_ONLY_KEY, false],
        [OPEN_SUBAGENT_TABS_KEY, false],
      ]);
      expect(config.upsert).toHaveBeenCalledTimes(partial ? 2 : 1);
      expect(screen.getByTestId('automatic-tabs-trigger')).toHaveTextContent('Never');
    }
  );
});
