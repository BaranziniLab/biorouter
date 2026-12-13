import { describe, expect, it, vi, beforeEach } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { announceSettingChanges } from '../../../settings/useSettingValue';
import {
  AutomaticTabsRow,
  ANNOUNCE_ONLY_KEY,
  OPEN_SUBAGENT_TABS_KEY,
} from './WorkspaceSettingsSection';

const config = vi.hoisted(() => ({ upsert: vi.fn(), read: vi.fn() }));
vi.mock('../../ConfigContext', () => ({ useConfig: () => config }));

const trigger = () => screen.getByTestId('automatic-tabs-trigger');

describe('Open tabs automatically', () => {
  beforeEach(() => {
    config.read.mockReset();
    config.upsert.mockReset();
  });

  it.each([
    [false, false, 'Not for subagents'],
    [false, true, 'Always'],
    [true, false, 'Never'],
    [true, true, 'Never'],
  ] as const)('shows %s and %s as %s', async (never, subagents, label) => {
    config.read.mockImplementation(async (key) => (key === ANNOUNCE_ONLY_KEY ? never : subagents));
    const visit = render(<AutomaticTabsRow />);
    expect(trigger()).toBeDisabled();
    await waitFor(() => expect(trigger()).toHaveTextContent(label));
    expect(trigger()).toHaveAccessibleDescription(/Never sends a notification/);
    for (const id of ['general.never_open_tabs', 'general.open_subagent_tabs']) {
      expect(trigger().closest(`[data-setting-id="${id}"]`)).toBeTruthy();
    }
    visit.unmount();
    config.read.mockImplementation(() => new Promise(() => {}));
    render(<AutomaticTabsRow />);
    expect(trigger()).toHaveTextContent(label);
    expect(config.upsert).not.toHaveBeenCalled();
  });

  it('observes either key and uses background subagents by default', async () => {
    render(<AutomaticTabsRow />);
    await waitFor(() => expect(trigger()).toHaveTextContent('Not for subagents'));
    config.read.mockImplementation(async (key) => key === OPEN_SUBAGENT_TABS_KEY);
    act(() =>
      announceSettingChanges({
        ids: ['general.open_subagent_tabs'],
        changes: [{ id: 'general.open_subagent_tabs' }],
      })
    );
    await waitFor(() => expect(trigger()).toHaveTextContent('Always'));
    config.read.mockResolvedValue(true);
    act(() =>
      announceSettingChanges({
        ids: ['general.never_open_tabs'],
        changes: [{ id: 'general.never_open_tabs' }],
      })
    );
    await waitFor(() => expect(trigger()).toHaveTextContent('Never'));
  });

  it('preserves the prior preference in Never and skips unchanged keys', async () => {
    const user = userEvent.setup();
    config.read.mockImplementation(async (key) => key === OPEN_SUBAGENT_TABS_KEY);
    render(<AutomaticTabsRow />);
    await waitFor(() => expect(trigger()).toHaveTextContent('Always'));
    for (const name of ['Never', 'Always', 'Always', 'Not for subagents']) {
      await user.click(trigger());
      await user.click(screen.getByRole('menuitemradio', { name }));
      await waitFor(() => expect(trigger()).toHaveTextContent(name));
    }
    expect(config.upsert.mock.calls).toEqual([
      ['WORKSPACE_ANNOUNCE_ONLY', true, false],
      ['WORKSPACE_ANNOUNCE_ONLY', false, false],
      ['BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS', false, false],
    ]);
  });
});
