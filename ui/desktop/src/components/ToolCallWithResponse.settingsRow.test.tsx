import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import ToolCallWithResponse from './ToolCallWithResponse';
import type { ToolRequestMessageContent } from '../types/message';
import { SETTINGS_ROW_COPY } from './settings/toolRow/SettingsToolRowActions';

/**
 * Agent settings S5: a `settings__change` row draws Undo and Open in Settings from the
 * person-only item the settings host adds to its result, only in a live chat, and never draws
 * that item's JSON as output.
 */

const CHANGE = 'c0123456789abcdef0123456789abcdef';

const ROW_ITEM = {
  type: 'text',
  text: JSON.stringify({
    settings_row: {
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
    },
  }),
  annotations: { audience: ['user'] },
};

const request = (name: string): ToolRequestMessageContent => ({
  type: 'toolRequest',
  id: 'tool-settings',
  toolCall: {
    status: 'success',
    value: { name, arguments: { action: 'set', params: { id: 'terminal.theme', value: 'dark' } } },
  },
});

function renderRow(name: string, { saved = false }: { saved?: boolean } = {}) {
  return render(
    <MemoryRouter>
      <ToolCallWithResponse
        sessionId={saved ? undefined : 'chat_7'}
        isCancelledMessage={false}
        toolRequest={request(name)}
        toolResponse={{
          type: 'toolResponse',
          id: 'tool-settings',
          toolResult: {
            status: 'success',
            value: {
              content: [
                {
                  type: 'text',
                  text: `Changed: Terminal theme, from ansi to dark. Change ${CHANGE}.`,
                },
                ROW_ITEM,
              ],
            },
          },
        }}
        onOpenArtifact={vi.fn()}
      />
    </MemoryRouter>
  );
}

describe('a settings__change row', () => {
  it('offers Undo and Open in Settings in a live chat', () => {
    renderRow('settings__change');
    expect(
      screen.getByRole('button', { name: SETTINGS_ROW_COPY.undoName('Terminal theme') })
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: SETTINGS_ROW_COPY.open })).toBeTruthy();
  });

  it('offers neither in a saved transcript, which names no chat', () => {
    renderRow('settings__change', { saved: true });
    expect(
      screen.queryByRole('button', { name: SETTINGS_ROW_COPY.undoName('Terminal theme') })
    ).toBeNull();
    expect(screen.queryByRole('button', { name: SETTINGS_ROW_COPY.open })).toBeNull();
  });

  it('never draws the item as output', async () => {
    const { container } = renderRow('settings__change');
    await userEvent.setup().click(screen.getAllByRole('button', { expanded: false })[0]);
    // The row is open: the result's text shows, and the item beside it does not.
    expect(container.textContent).toContain('Changed: Terminal theme');
    expect(container.textContent).not.toContain('settings_row');
  });

  it('draws nothing from the item in another tool’s result', () => {
    renderRow('developer__shell');
    expect(screen.queryByRole('button', { name: SETTINGS_ROW_COPY.open })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Undo/ })).toBeNull();
  });
});
