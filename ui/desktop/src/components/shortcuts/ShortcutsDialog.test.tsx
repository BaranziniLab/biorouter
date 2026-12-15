import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { resetCommandSlots } from '../../shortcuts/commandSlots';
import { runAppCommand } from '../../shortcuts/useAppCommands';
import { AppKeys } from '../../test/AppKeys';
import { atKeyboard, eventOf } from '../../test/keyboard';
import { shortcutsCopy } from './copy';
import { ShortcutsDialog } from './ShortcutsDialog';

const globalKeys = vi.fn<() => Promise<Record<string, string>>>();
let restore = () => {};

beforeEach(() => {
  globalKeys.mockResolvedValue({ 'window.front': 'Cmd+Alt+G' });
  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: { on: vi.fn(() => () => {}), globalKeys },
  });
  restore = atKeyboard('mac');
});

afterEach(() => {
  restore();
  resetCommandSlots();
  Reflect.deleteProperty(window, 'electron');
});

const open = () =>
  render(
    <MemoryRouter>
      <AppKeys />
      <button>On the page</button>
      <ShortcutsDialog />
    </MemoryRouter>
  );
const press = (chord: string) =>
  act(async () => void fireEvent.keyDown(document.activeElement ?? document.body, eventOf(chord)));
const list = () => screen.queryByRole('dialog', { name: shortcutsCopy.title });

describe('the list of shortcuts', () => {
  it('opens with its key, cursor in the search, and closes with the same key', async () => {
    open();
    await press('Cmd+/');
    expect(list()).toBeInTheDocument();
    expect(screen.getByRole('searchbox', { name: shortcutsCopy.search })).toHaveFocus();
    await press('Cmd+/');
    await waitFor(() => expect(list()).toBeNull());
    await press('Cmd+/');
    expect(list()).toBeInTheDocument();
  });

  it('closes with one Escape, also after a search, and gives the keyboard back', async () => {
    open();
    screen.getByRole('button', { name: 'On the page' }).focus();
    await press('Cmd+/');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'zoom' } });
    await press('Escape');
    await waitFor(() => expect(list()).toBeNull());
    await waitFor(() => expect(screen.getByRole('button', { name: 'On the page' })).toHaveFocus());
  });

  it('does not open over another dialog', async () => {
    open();
    const other = document.createElement('div');
    other.setAttribute('role', 'alertdialog');
    document.body.append(other);
    await press('Cmd+/');
    other.remove();
    expect(list()).toBeNull();
  });

  it('runs no other command while it is open', async () => {
    open();
    await press('Cmd+/');
    expect(runAppCommand('model.open')).toBe(false);
    act(() => void expect(runAppCommand('shortcuts.show')).toBe(true));
  });

  it('is names and keys in groups, and the search leaves the ones that match', async () => {
    open();
    await press('Cmd+/');
    const group = screen.getByRole('region', { name: 'From any app' });
    expect(
      within(group)
        .getAllByRole('term')
        .map((term) => term.textContent)
    ).toEqual(['Bring Biorouter forward']);
    expect(within(group).getByRole('definition')).toHaveTextContent('⌥⌘G');
    expect(screen.getByText(shortcutsCopy.menus)).toBeInTheDocument();

    const search = screen.getByRole('searchbox');
    fireEvent.change(search, { target: { value: 'cmd k' } });
    expect(screen.getAllByRole('term').map((term) => term.textContent)).toEqual(['Search chats']);
    expect(screen.queryByText(shortcutsCopy.menus)).toBeNull();
    fireEvent.change(search, { target: { value: 'qqq' } });
    expect(screen.getByRole('status')).toHaveTextContent(shortcutsCopy.noMatch);
  });

  it('leaves out a global key when main does not answer, as in a browser', async () => {
    globalKeys.mockRejectedValue(new Error('no handler'));
    open();
    await press('Cmd+/');
    expect(list()).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'From any app' })).toBeNull();
  });
});
