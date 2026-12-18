import { describe, expect, it } from 'vitest';

import { findShortcuts, shortcutSections, type ShortcutSection } from './list';

const rowsOf = (sections: ShortcutSection[]) =>
  sections.flatMap(({ rows }) => rows.map(({ name, key }) => [name, key]));
const keyOf = (sections: ShortcutSection[], name: string) =>
  rowsOf(sections).find(([one]) => one === name)?.[1];

describe('what is listed', () => {
  it('has the groups in order, each with a key for every row', () => {
    const sections = shortcutSections('mac', 'desktop', { 'window.front': 'Cmd+Alt+G' });
    expect(sections.map(({ label }) => label)).toEqual([
      'Chats and tabs',
      'Getting around',
      'Message box',
      'Find and view',
      'From any app',
    ]);
    expect(rowsOf(sections).filter(([, key]) => !key)).toEqual([]);
  });

  it('writes only this system’s keys', () => {
    const mac = shortcutSections('mac', 'desktop');
    const windows = shortcutSections('windows', 'desktop');
    expect([keyOf(mac, 'Reopen closed tab'), keyOf(windows, 'Reopen closed tab')]).toEqual([
      '⇧⌘T',
      'Ctrl+Shift+T',
    ]);
    expect([keyOf(mac, 'Attach files'), keyOf(windows, 'Attach files')]).toEqual(['⌘U', 'Ctrl+U']);
    // A key that only a Mac has.
    expect(keyOf(mac, 'Use the selection to find')).toBe('⌘E');
    expect(keyOf(windows, 'Use the selection to find')).toBeUndefined();
  });

  it('has one row for the numbers', () => {
    const rows = rowsOf(shortcutSections('mac', 'desktop'));
    expect(rows.filter(([name]) => /^Tab \d/.test(name))).toEqual([['Tab 1 to 8', '⌘1 … ⌘8']]);
  });

  it('leaves out what the docs alone name', () => {
    const names = rowsOf(shortcutSections('mac', 'desktop')).map(([name]) => name);
    expect(names).not.toContain('Save an edited message');
    expect(names).not.toContain('Rename a focused row or tab');
    expect(names).not.toContain('Clear the terminal');
  });

  it('has the short set of a page in a browser, with the browser’s keys', () => {
    const served = shortcutSections('mac', 'served', { 'window.front': 'Cmd+Alt+G' });
    expect(keyOf(served, 'New chat')).toBe('⇧⌘O');
    for (const name of ['New window', 'Reload', 'Attach files', 'Bring Biorouter forward']) {
      expect(keyOf(served, name)).toBeUndefined();
    }
  });

  it('has a key that works from any app only when the system gave it', () => {
    const anywhere = (held: Parameters<typeof shortcutSections>[2]) =>
      shortcutSections('mac', 'desktop', held).find(({ id }) => id === 'anywhere')?.rows ?? [];
    expect(anywhere({})).toEqual([]);
    expect(
      rowsOf([
        {
          id: 'anywhere',
          label: '',
          rows: anywhere({
            'window.front': 'Cmd+Alt+G',
            'dictate.clipboard': 'CommandOrControl+Shift+f9',
          }),
        },
      ])
    ).toEqual([
      ['Bring Biorouter forward', '⌥⌘G'],
      ['Dictate to clipboard', '⇧⌘F9'],
    ]);
    // One the registry has no words for is shown as the person typed it.
    expect(anywhere({ 'dictate.clipboard': 'Super+D' })[0].key).toBe('Super+D');
  });
});

describe('the search', () => {
  const mac = shortcutSections('mac', 'desktop');
  const windows = shortcutSections('windows', 'desktop');
  const names = (sections: ShortcutSection[], query: string) =>
    rowsOf(findShortcuts(sections, query)).map(([name]) => name);

  it.each(['cmd k', 'command k', '⌘K', '⌘ k', 'cmd+k', 'CMD K'])('"%s" finds the key', (query) =>
    expect(names(mac, query)).toEqual(['Search chats'])
  );

  it('reads a key as it is typed on the other systems', () => {
    expect(names(windows, 'ctrl k')).toEqual(['Search chats']);
    // Tab begins with a T, and the person may not be done.
    expect(names(windows, 'ctrl+shift+t')).toEqual(['Reopen closed tab', 'Previous tab']);
    expect(names(windows, 'ctrl+shift+ta')).toEqual(['Previous tab']);
    expect(names(windows, 'ctrl +')).toEqual(['Zoom in']);
    expect(names(windows, 'ctrl++')).toEqual(['Zoom in']);
    // Commands whose shown key is another one: the key that also works finds them.
    expect(names(windows, 'ctrl page down')).toEqual(['Next tab']);
  });

  it('finds any of the numbers in their one row', () => {
    expect(names(mac, 'cmd 3')[0]).toBe('Tab 1 to 8');
    expect(names(mac, 'option cmd 3')).toEqual(['History']);
  });

  it('finds by name and by group, every word of the query', () => {
    expect(names(mac, 'zoom')).toEqual(['Zoom in', 'Zoom out']);
    expect(names(mac, 'message box')).toContain('Attach files');
    expect(names(mac, 'side pan')).toEqual(['Show or hide the side panel']);
    expect(names(mac, 'return')).toEqual([
      'Send, or queue during an answer',
      'New line',
      'Add to the running answer',
    ]);
  });

  it('shows everything for an empty query, and nothing for one that matches nothing', () => {
    expect(findShortcuts(mac, '  ')).toBe(mac);
    expect(findShortcuts(mac, 'qqq')).toEqual([]);
    expect(findShortcuts(mac, 'shift +')).toEqual([]);
  });
});
