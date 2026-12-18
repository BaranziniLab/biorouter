import { useState, type KeyboardEvent, type ReactNode } from 'react';
import { createEvent, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from './context-menu';
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from './dropdown-menu';
import { MenuKeyHint, handleMenuKey, menuKeyProps } from './menu-key';
import { RowContextMenu, type RowActionItem } from './row-actions';

/** A menu opened with the mouse, as a person opens one. */
function Menu({
  children,
  onKeyDown,
}: {
  children: ReactNode;
  onKeyDown?: (event: KeyboardEvent<HTMLDivElement>) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button type="button">Options</button>
      </DropdownMenuTrigger>
      <DropdownMenuContent onKeyDown={onKeyDown}>{children}</DropdownMenuContent>
    </DropdownMenu>
  );
}

async function open(children: ReactNode, onKeyDown?: (event: KeyboardEvent) => void) {
  const user = userEvent.setup();
  render(<Menu onKeyDown={onKeyDown}>{children}</Menu>);
  await user.click(screen.getByRole('button', { name: 'Options' }));
  return { user, menu: await screen.findByRole('menu') };
}

const hintOf = (item: HTMLElement) => item.querySelector('[data-slot="menu-key"]');

describe('an item with an action', () => {
  it('shows its letter at the end and keeps its name', async () => {
    await open(
      <>
        <DropdownMenuItem action="rename">Rename</DropdownMenuItem>
        <DropdownMenuItem action="delete" variant="destructive">
          Delete…
        </DropdownMenuItem>
      </>
    );
    const rename = screen.getByRole('menuitem', { name: 'Rename' });
    expect(rename).toHaveAttribute('aria-keyshortcuts', 'R');
    expect(hintOf(rename)).toHaveTextContent('R');
    expect(hintOf(rename)).toHaveAttribute('aria-hidden', 'true');
    expect(rename.lastElementChild).toBe(hintOf(rename));

    const remove = screen.getByRole('menuitem', { name: 'Delete…' });
    expect(remove).toHaveAttribute('aria-keyshortcuts', 'Backspace');
    expect(hintOf(remove)).toHaveTextContent('');
    expect(hintOf(remove)?.querySelector('svg')).not.toBeNull();
  });

  it('draws nothing without one, or with none on purpose', async () => {
    await open(
      <>
        <DropdownMenuItem>Values</DropdownMenuItem>
        <DropdownMenuItem action={null}>Clear site data</DropdownMenuItem>
      </>
    );
    const value = screen.getByRole('menuitem', { name: 'Values' });
    expect(value).not.toHaveAttribute('data-menu-key');
    const clear = screen.getByRole('menuitem', { name: 'Clear site data' });
    expect(clear).toHaveAttribute('data-menu-key', '');
    for (const item of [value, clear]) {
      expect(item).not.toHaveAttribute('aria-keyshortcuts');
      expect(hintOf(item)).toBeNull();
    }
  });

  it('leaves an item that is a link of the caller’s own alone', async () => {
    await open(
      <DropdownMenuItem asChild>
        <a href="#docs">Documentation</a>
      </DropdownMenuItem>
    );
    expect(screen.getByRole('menuitem', { name: 'Documentation' }).tagName).toBe('A');
  });

  it('shows it after the check of a checkbox item, and leaves a submenu its chevron', async () => {
    await open(
      <>
        <DropdownMenuCheckboxItem action="publicity" checked>
          Include private terms…
        </DropdownMenuCheckboxItem>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger action="bookmarks">Bookmarks</DropdownMenuSubTrigger>
          <DropdownMenuSubContent>
            <DropdownMenuItem>Biorouter</DropdownMenuItem>
          </DropdownMenuSubContent>
        </DropdownMenuSub>
      </>
    );
    const check = screen.getByRole('menuitemcheckbox');
    expect(hintOf(check)?.previousElementSibling?.querySelector('svg')).not.toBeNull();
    const submenu = screen.getByRole('menuitem', { name: 'Bookmarks' });
    expect(submenu).toHaveAttribute('aria-keyshortcuts', 'K');
    expect(hintOf(submenu)).toBeNull();
  });
});

describe('pressing a letter', () => {
  it('runs the item and closes the menu, right after it was opened with the mouse', async () => {
    const onRename = vi.fn();
    const { user } = await open(
      <>
        <DropdownMenuItem action={null}>Values</DropdownMenuItem>
        <DropdownMenuItem action="rename" onSelect={onRename}>
          Rename
        </DropdownMenuItem>
      </>
    );
    await user.keyboard('r');
    expect(onRename).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument());
  });

  it('keeps a menu open that its item keeps open', async () => {
    const onSelect = vi.fn((event: Event) => event.preventDefault());
    const { user } = await open(
      <DropdownMenuItem action="copy" onSelect={onSelect}>
        Copy
      </DropdownMenuItem>
    );
    await user.keyboard('cc');
    expect(onSelect).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('menu')).toBeInTheDocument();
  });

  it('takes a capital, Backspace and forward Delete', async () => {
    const onRename = vi.fn((event: Event) => event.preventDefault());
    const onDelete = vi.fn((event: Event) => event.preventDefault());
    const { user } = await open(
      <>
        <DropdownMenuItem action="rename" onSelect={onRename}>
          Rename
        </DropdownMenuItem>
        <DropdownMenuItem action="delete" onSelect={onDelete}>
          Delete…
        </DropdownMenuItem>
      </>
    );
    await user.keyboard('{Shift>}R{/Shift}');
    expect(onRename).toHaveBeenCalledTimes(1);
    await user.keyboard('{Backspace}{Delete}');
    expect(onDelete).toHaveBeenCalledTimes(2);
  });

  it('turns a checkbox item on or off', async () => {
    const onCheckedChange = vi.fn();
    const { user } = await open(
      <DropdownMenuCheckboxItem
        action="publicity"
        checked={false}
        onCheckedChange={onCheckedChange}
      >
        Include private terms…
      </DropdownMenuCheckboxItem>
    );
    await user.keyboard('p');
    expect(onCheckedChange).toHaveBeenCalledWith(true);
  });

  it('runs nothing for a letter no item has, which still finds an item by its name', async () => {
    const onSelect = vi.fn();
    const { user } = await open(
      <>
        <DropdownMenuItem action="rename" onSelect={onSelect}>
          Rename
        </DropdownMenuItem>
        <DropdownMenuItem action={null} onSelect={onSelect}>
          Zoom to fit
        </DropdownMenuItem>
      </>
    );
    await user.keyboard('z');
    await waitFor(() =>
      expect(screen.getByRole('menuitem', { name: 'Zoom to fit' })).toHaveFocus()
    );
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('never moves the highlight with a letter an item has', async () => {
    const { user } = await open(
      <>
        <DropdownMenuItem action="rename" onSelect={(event) => event.preventDefault()}>
          Rename
        </DropdownMenuItem>
        <DropdownMenuItem action={null}>Reload the list</DropdownMenuItem>
      </>
    );
    await user.keyboard('r');
    expect(screen.getByRole('menuitem', { name: 'Reload the list' })).not.toHaveFocus();
  });

  it('does nothing on a disabled item, and the menu stays', async () => {
    const onSelect = vi.fn();
    const { user, menu } = await open(
      <DropdownMenuItem action="update" disabled onSelect={onSelect}>
        Update
      </DropdownMenuItem>
    );
    await user.keyboard('u');
    expect(onSelect).not.toHaveBeenCalled();
    expect(menu).toBeInTheDocument();
  });

  it('leaves a held key, a modifier and an input method alone', async () => {
    const onSelect = vi.fn((event: Event) => event.preventDefault());
    const { menu } = await open(
      <DropdownMenuItem action="rename" onSelect={onSelect}>
        Rename
      </DropdownMenuItem>
    );
    const r = { key: 'r', code: 'KeyR' };
    for (const held of [{ ctrlKey: true }, { metaKey: true }, { altKey: true }]) {
      fireEvent.keyDown(menu, { ...r, ...held });
    }
    fireEvent.keyDown(menu, { ...r, isComposing: true });
    fireEvent.keyDown(menu, { ...r, keyCode: 229 });
    // The repeat of a press that ran it, or of one held since before the menu opened.
    const repeat = createEvent.keyDown(menu, { ...r, repeat: true });
    fireEvent(menu, repeat);
    expect(onSelect).not.toHaveBeenCalled();
    expect(repeat.defaultPrevented).toBe(true);
    // The instrument: the same press with nothing held runs it.
    fireEvent.keyDown(menu, r);
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it('leaves the period of a Dvorak keyboard alone, which is in the place of E', async () => {
    const onSelect = vi.fn((event: Event) => event.preventDefault());
    const { menu } = await open(
      <DropdownMenuItem action="edit" onSelect={onSelect}>
        Edit
      </DropdownMenuItem>
    );
    const period = createEvent.keyDown(menu, { key: '.', code: 'KeyE' });
    fireEvent(menu, period);
    expect(onSelect).not.toHaveBeenCalled();
    expect(period.defaultPrevented).toBe(false);
    // Its E, which is in the place of D, and a Russian one in the place of E.
    fireEvent.keyDown(menu, { key: 'e', code: 'KeyD' });
    fireEvent.keyDown(menu, { key: 'у', code: 'KeyE' });
    expect(onSelect).toHaveBeenCalledTimes(2);
  });

  it('is text in a field inside the menu', async () => {
    const onSelect = vi.fn();
    await open(
      <>
        <input aria-label="Filter" />
        <input aria-label="On" type="checkbox" />
        <DropdownMenuItem action="rename" onSelect={onSelect}>
          Rename
        </DropdownMenuItem>
      </>
    );
    fireEvent.keyDown(screen.getByLabelText('Filter'), { key: 'r', code: 'KeyR' });
    expect(onSelect).not.toHaveBeenCalled();
    fireEvent.keyDown(screen.getByLabelText('On'), { key: 'r', code: 'KeyR' });
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it('comes before the caller’s own handler, which can see that it was taken', async () => {
    const taken: boolean[] = [];
    const { user } = await open(
      <DropdownMenuItem action="rename" onSelect={(event) => event.preventDefault()}>
        Rename
      </DropdownMenuItem>,
      (event) => taken.push(event.defaultPrevented)
    );
    await user.keyboard('rq');
    expect(taken).toEqual([true, false]);
  });

  it('never reaches a field the action opens', async () => {
    function Renamed() {
      const [renaming, setRenaming] = useState(false);
      return renaming ? (
        <input aria-label="Name" autoFocus defaultValue="" />
      ) : (
        <Menu>
          <DropdownMenuItem action="rename" onSelect={() => setRenaming(true)}>
            Rename
          </DropdownMenuItem>
        </Menu>
      );
    }
    const user = userEvent.setup();
    render(<Renamed />);
    await user.click(screen.getByRole('button', { name: 'Options' }));
    await user.keyboard('r');
    const field = await screen.findByLabelText('Name');
    expect(field).toHaveFocus();
    expect(field).toHaveValue('');
  });
});

describe('a submenu', () => {
  const copyForSupport = (onCopy: () => void, onParent: () => void) => (
    <>
      <DropdownMenuItem action="copy" onSelect={onParent}>
        Copy channel name
      </DropdownMenuItem>
      <DropdownMenuItem action="rename" onSelect={onParent}>
        Rename…
      </DropdownMenuItem>
      <DropdownMenuSub>
        <DropdownMenuSubTrigger action="support">Copy for support</DropdownMenuSubTrigger>
        <DropdownMenuSubContent>
          <DropdownMenuItem action="copy-id">Copy channel ID</DropdownMenuItem>
          <DropdownMenuItem action="copy" onSelect={onCopy}>
            Copy details
          </DropdownMenuItem>
        </DropdownMenuSubContent>
      </DropdownMenuSub>
    </>
  );

  it('opens on its letter with the focus inside, and its letters are its own', async () => {
    const onCopy = vi.fn((event?: Event) => event?.preventDefault());
    const onParent = vi.fn();
    const { user } = await open(copyForSupport(onCopy, onParent));
    await user.keyboard('o');
    await waitFor(() =>
      expect(screen.getByRole('menuitem', { name: 'Copy channel ID' })).toHaveFocus()
    );
    // C is in both menus, and R in the parent alone.
    await user.keyboard('cr');
    expect(onCopy).toHaveBeenCalledTimes(1);
    expect(onParent).not.toHaveBeenCalled();
  });

  it('moves into one the pointer opened', async () => {
    const { user, menu } = await open(
      copyForSupport(
        () => {},
        () => {}
      )
    );
    await user.hover(screen.getByRole('menuitem', { name: 'Copy for support' }));
    await waitFor(() => expect(screen.getAllByRole('menu')).toHaveLength(2));
    fireEvent.keyDown(menu, { key: 'o', code: 'KeyO' });
    const submenu = screen.getAllByRole('menu').find((other) => other !== menu)!;
    await waitFor(() => expect(submenu.contains(document.activeElement)).toBe(true));
  });
});

describe('a right-click menu', () => {
  it('has the same letters', async () => {
    const onSelect = vi.fn();
    const items: RowActionItem[] = [
      { label: 'Rename', action: 'rename', onSelect },
      { kind: 'separator' },
      { label: 'Delete…', action: 'delete', destructive: true, onSelect: () => {} },
    ];
    render(
      <RowContextMenu items={items}>
        <div data-testid="row">Row</div>
      </RowContextMenu>
    );
    fireEvent.contextMenu(screen.getByTestId('row'));
    const rename = await screen.findByRole('menuitem', { name: 'Rename' });
    expect(hintOf(rename)).toHaveTextContent('R');
    await userEvent.keyboard('r');
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it('still tells its caller of a press', async () => {
    const onKeyDown = vi.fn();
    render(
      <ContextMenu>
        <ContextMenuTrigger>Row</ContextMenuTrigger>
        <ContextMenuContent onKeyDown={onKeyDown}>
          <ContextMenuItem action="copy">Copy</ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    );
    fireEvent.contextMenu(screen.getByText('Row'));
    fireEvent.keyDown(await screen.findByRole('menu'), { key: 'x', code: 'KeyX' });
    expect(onKeyDown).toHaveBeenCalledTimes(1);
  });
});

describe('a menu built by hand', () => {
  it('takes letters on a list marked data-menu-keys', () => {
    const onAttach = vi.fn();
    render(
      <div role="menu" tabIndex={-1} data-menu-keys onKeyDown={handleMenuKey}>
        <button type="button" role="menuitem" {...menuKeyProps('attach')} onClick={onAttach}>
          Attach files…
          <MenuKeyHint action="attach" />
        </button>
      </div>
    );
    const item = screen.getByRole('menuitem', { name: 'Attach files…' });
    item.focus();
    fireEvent.keyDown(item, { key: 'a', code: 'KeyA' });
    expect(onAttach).toHaveBeenCalledTimes(1);
  });
});

describe('the check as a menu opens', () => {
  const error = vi.spyOn(console, 'error');
  afterEach(() => error.mockReset());

  const openWith = (one: ReactNode) => {
    error.mockImplementation(() => {});
    render(
      <DropdownMenu open>
        <DropdownMenuTrigger>Options</DropdownMenuTrigger>
        <DropdownMenuContent>{one}</DropdownMenuContent>
      </DropdownMenu>
    );
  };

  it('throws for two items with one key, and says which', () => {
    expect(() =>
      openWith(
        <>
          <DropdownMenuItem action="delete">Delete chat…</DropdownMenuItem>
          <DropdownMenuItem action="delete">Remove from list</DropdownMenuItem>
        </>
      )
    ).toThrow(
      /Two items of one menu have the key Backspace: "Delete chat…" and "Remove from list"/
    );
  });

  it('names them without their letter', () => {
    expect(() =>
      openWith(
        <>
          <DropdownMenuItem action="copy">Copy</DropdownMenuItem>
          <DropdownMenuItem action="copy">Copy name</DropdownMenuItem>
        </>
      )
    ).toThrow(/have the key C: "Copy" and "Copy name"/);
  });

  it('lets a menu and its submenu share a key, and two items have none', () => {
    expect(() =>
      openWith(
        <>
          <DropdownMenuItem action={null}>Fit</DropdownMenuItem>
          <DropdownMenuItem action={null}>1:1</DropdownMenuItem>
          <DropdownMenuItem action="copy">Copy</DropdownMenuItem>
          <DropdownMenuSub open>
            <DropdownMenuSubTrigger action="support">Copy for support</DropdownMenuSubTrigger>
            <DropdownMenuSubContent>
              <DropdownMenuItem action="copy">Copy details</DropdownMenuItem>
            </DropdownMenuSubContent>
          </DropdownMenuSub>
        </>
      )
    ).not.toThrow();
  });

  it('throws for an item that says nothing about a key beside one that has a letter', () => {
    expect(() =>
      openWith(
        <>
          <DropdownMenuItem action="rename">Rename</DropdownMenuItem>
          <DropdownMenuItem>Open folder</DropdownMenuItem>
        </>
      )
    ).toThrow(/"Open folder" is in a menu with letters and has no `action`/);
  });

  it('leaves a list of values alone, and the values inside a menu with letters', () => {
    expect(() =>
      openWith(
        <>
          <DropdownMenuItem>English</DropdownMenuItem>
          <DropdownMenuItem>Deutsch</DropdownMenuItem>
        </>
      )
    ).not.toThrow();
    expect(() =>
      openWith(
        <>
          <DropdownMenuItem action="copy">Copy</DropdownMenuItem>
          <DropdownMenuRadioGroup value="raw">
            <DropdownMenuRadioItem value="raw">Raw</DropdownMenuRadioItem>
          </DropdownMenuRadioGroup>
        </>
      )
    ).not.toThrow();
  });
});
