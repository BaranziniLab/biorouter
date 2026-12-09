import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

const api = vi.hoisted(() => ({ undoSettingChange: vi.fn() }));
vi.mock('../../../api', () => api);
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: vi.fn(async () => ({ 'X-User-Action': 'proof' })),
}));
const toasts = vi.hoisted(() => ({ toastError: vi.fn() }));
vi.mock('../../../toasts', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  toastError: toasts.toastError,
}));

import { SETTINGS_ROW_COPY, SettingsToolRowActions } from './SettingsToolRowActions';
import {
  isSettingsRowItem,
  settingsRowOf,
  settingsRowSection,
  settingsSectionHash,
  settingsToolRowFrom,
} from './settingsToolRow';

const CHANGE = 'c0123456789abcdef0123456789abcdef';
const OTHER = 'cfedcba9876543210fedcba9876543210';

/** The item the settings host adds to a `settings__change` result. */
function item(row: unknown, audience: string[] = ['user']) {
  return {
    type: 'text',
    text: JSON.stringify({ settings_row: row }),
    annotations: { audience },
  };
}

const ONE_CHANGE = {
  changes: [
    {
      changeId: CHANGE,
      id: 'terminal.theme',
      label: 'Terminal theme',
      before: 'ansi',
      after: 'dark',
      section: 'app',
    },
  ],
  sections: [{ label: 'App', section: 'app' }],
};

afterEach(() => {
  vi.clearAllMocks();
  window.location.hash = '';
});

describe('the settings tool row item', () => {
  it('reads the row from the person-only item of a settings__change result', () => {
    const row = settingsToolRowFrom('settings__change', [
      { type: 'text', text: 'Changed: Terminal theme, now dark.' },
      item(ONE_CHANGE),
    ]);
    expect(row?.changes).toEqual(ONE_CHANGE.changes);
    expect(row && settingsRowSection(row)).toBe('app');
    expect(settingsSectionHash('app')).toBe('#/settings?section=app');
  });

  it('draws nothing from an item in another tool’s result', () => {
    expect(settingsToolRowFrom('developer__shell', [item(ONE_CHANGE)])).toBeNull();
    expect(isSettingsRowItem('developer__shell', item(ONE_CHANGE))).toBe(false);
    expect(isSettingsRowItem('settings__change', item(ONE_CHANGE))).toBe(true);
  });

  it('reads only Open in Settings from a settings__read result, never Undo', () => {
    const resetData = {
      changes: [],
      sections: [{ label: 'Reset data', section: 'app' }],
    };
    const row = settingsToolRowFrom('settings__read', [
      { type: 'text', text: 'elsewhere.reset_data | Reset data | change: only the person' },
      item(resetData),
    ]);
    expect(row).toEqual(resetData);
    expect(isSettingsRowItem('settings__read', item(resetData))).toBe(true);
    // A read changes nothing, so a change in its item is never offered for Undo.
    expect(settingsToolRowFrom('settings__read', [item(ONE_CHANGE)])).toEqual({
      changes: [],
      sections: ONE_CHANGE.sections,
    });
    expect(
      settingsToolRowFrom('settings__read', [item({ changes: ONE_CHANGE.changes, sections: [] })])
    ).toBeNull();
  });

  it('ignores an item the model would also read', () => {
    expect(settingsRowOf(item(ONE_CHANGE, ['user', 'assistant']))).toBeNull();
    expect(settingsRowOf(item(ONE_CHANGE, []))).toBeNull();
    expect(
      settingsRowOf({ type: 'text', text: JSON.stringify({ settings_row: ONE_CHANGE }) })
    ).toBeNull();
  });

  it('drops a change whose id is not a change id and a section that is not a section key', () => {
    const row = settingsRowOf(
      item({
        changes: [
          { ...ONE_CHANGE.changes[0], changeId: 'c-forged' },
          { ...ONE_CHANGE.changes[0], changeId: OTHER, section: '../../etc' },
        ],
        sections: [{ label: 'Elsewhere', section: 'javascript:alert(1)' }],
      })
    );
    expect(row?.changes.map((change) => change.changeId)).toEqual([OTHER]);
    expect(row?.changes[0].section).toBeNull();
    expect(row?.sections).toEqual([]);
  });
});

describe('the settings tool row buttons', () => {
  it('undoes a change with the person’s proof and then says Undone', async () => {
    api.undoSettingChange.mockResolvedValue({ data: {}, response: { ok: true, status: 200 } });
    const row = settingsRowOf(item(ONE_CHANGE))!;
    render(<SettingsToolRowActions row={row} sessionId="s1" />);
    fireEvent.click(
      screen.getByRole('button', { name: SETTINGS_ROW_COPY.undoName('Terminal theme') })
    );
    await waitFor(() => expect(screen.getByText(SETTINGS_ROW_COPY.undone)).toBeTruthy());
    expect(api.undoSettingChange).toHaveBeenCalledWith({
      path: { session_id: 's1', change_id: CHANGE },
      headers: { 'X-User-Action': 'proof' },
    });
    expect(toasts.toastError).not.toHaveBeenCalled();
  });

  it('shows the daemon’s sentence when an undo is refused, and keeps the button', async () => {
    api.undoSettingChange.mockResolvedValue({
      error: 'That change is already undone.',
      response: { ok: false, status: 409 },
    });
    const row = settingsRowOf(item(ONE_CHANGE))!;
    render(<SettingsToolRowActions row={row} sessionId="s1" />);
    fireEvent.click(
      screen.getByRole('button', { name: SETTINGS_ROW_COPY.undoName('Terminal theme') })
    );
    await waitFor(() =>
      expect(toasts.toastError).toHaveBeenCalledWith({
        title: SETTINGS_ROW_COPY.failed,
        msg: 'That change is already undone.',
      })
    );
    expect(screen.queryByText(SETTINGS_ROW_COPY.undone)).toBeNull();
  });

  it('opens the section the call named', () => {
    const row = settingsRowOf(item(ONE_CHANGE))!;
    render(<SettingsToolRowActions row={row} sessionId="s1" />);
    fireEvent.click(screen.getByRole('button', { name: SETTINGS_ROW_COPY.open }));
    expect(window.location.hash).toBe('#/settings?section=app');
  });

  it('names each change when one call made several', () => {
    const row = settingsRowOf(
      item({
        changes: [
          ONE_CHANGE.changes[0],
          {
            ...ONE_CHANGE.changes[0],
            changeId: OTHER,
            id: 'approvals.max_turns',
            label: 'Max turns',
          },
        ],
        sections: [],
      })
    )!;
    render(<SettingsToolRowActions row={row} sessionId="s1" />);
    expect(
      screen.getByRole('button', { name: SETTINGS_ROW_COPY.undoName('Max turns') }).textContent
    ).toBe('Undo Max turns');
  });
});
