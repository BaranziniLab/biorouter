import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import SidebarViewMenu from './SidebarViewMenu';
import { type SidebarChatView } from './sidebarChatView';

function Harness() {
  const [view, setView] = useState<SidebarChatView>({ groupBy: 'folder', sortBy: 'created' });
  return (
    <>
      <button>Previous</button>
      <SidebarViewMenu view={view} onViewChange={setView} />
      <button>Next</button>
    </>
  );
}

describe('View options', () => {
  it('shows two labelled groups and returns focus to the updated trigger after each pick', async () => {
    const user = userEvent.setup();
    render(<Harness />);
    const trigger = screen.getByRole('button', {
      name: 'View options: Group by Folder, Sort by Created',
    });
    expect(trigger).toHaveTextContent('Folder · Created');
    await user.click(trigger);
    const menu = within(await screen.findByRole('menu', { name: 'View options' }));
    expect(menu.getByRole('group', { name: 'Group by' })).toBeInTheDocument();
    expect(menu.getByRole('group', { name: 'Sort by' })).toBeInTheDocument();
    expect(menu.getAllByRole('menuitemradio')).toHaveLength(6);
    expect(menu.getAllByRole('menuitemradio', { checked: true })).toHaveLength(2);
    await user.click(menu.getByRole('menuitemradio', { name: 'Name' }));
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(trigger).toHaveAccessibleName('View options: Group by Folder, Sort by Name');
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    await user.keyboard('{ArrowUp}');
    await waitFor(() =>
      expect(screen.getByRole('menuitemradio', { name: 'Folder' })).toHaveFocus()
    );
    await user.keyboard('{ArrowDown}');
    await waitFor(() => expect(screen.getByRole('menuitemradio', { name: 'None' })).toHaveFocus());
    await user.keyboard('{Enter}');
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(trigger).toHaveTextContent('None · Name');
  });

  it.each(['{Enter}', ' ', '{ArrowDown}', '{ArrowUp}'])(
    'opens on the checked grouping item with %s and dismisses on Escape',
    async (key) => {
      const user = userEvent.setup();
      render(<Harness />);
      const trigger = screen.getByTestId('sidebar-view-options');
      trigger.focus();
      await user.keyboard(key);
      await waitFor(() =>
        expect(screen.getByRole('menuitemradio', { name: 'Folder' })).toHaveFocus()
      );
      await user.keyboard('{Escape}');
      await waitFor(() => expect(trigger).toHaveFocus());
      expect(trigger).toHaveTextContent('Folder · Created');
    }
  );

  it.each([false, true])('leaves the menu in tab order (shift %s)', async (shift) => {
    const user = userEvent.setup();
    render(<Harness />);
    const trigger = screen.getByTestId('sidebar-view-options');
    trigger.focus();
    await user.keyboard('{ArrowDown}');
    await screen.findByRole('menu');
    await user.tab({ shift });
    await waitFor(() =>
      expect(screen.getByRole('button', { name: shift ? 'Previous' : 'Next' })).toHaveFocus()
    );
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });
});
