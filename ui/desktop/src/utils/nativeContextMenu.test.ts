import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { editMenuItems, opensSystemMenu } from './nativeContextMenu';

const roles = (facts: Parameters<typeof editMenuItems>[0]) =>
  editMenuItems(facts).map(({ role }) => role);

describe('the edit items of the window context menu', () => {
  it('offer Cut, Copy and Paste for text selected in a field', () => {
    expect(roles({ selectionText: 'dose', isEditable: true })).toEqual(['cut', 'copy', 'paste']);
  });

  it('offer Paste alone in a field with nothing selected', () => {
    expect(roles({ selectionText: '', isEditable: true })).toEqual(['paste']);
  });

  it('offer Copy alone, never Cut, for text selected outside a field', () => {
    expect(roles({ selectionText: 'v1.96.0', isEditable: false })).toEqual(['copy']);
    expect(roles({ selectionText: 'v1.96.0' })).toEqual(['copy']);
  });

  it('offer nothing where nothing is selected and nothing can be typed', () => {
    expect(roles({ selectionText: '', isEditable: false })).toEqual([]);
    expect(roles({})).toEqual([]);
  });

  it('carry the labels a person knows, and the letters of Windows and Linux there', () => {
    const labels = (system: 'mac' | 'windows' | 'linux') =>
      editMenuItems({ selectionText: 'dose', isEditable: true }, system).map(({ label }) => label);
    expect(labels('mac')).toEqual(['Cut', 'Copy', 'Paste']);
    expect(labels('windows')).toEqual(['Cu&t', '&Copy', '&Paste']);
    expect(labels('linux')).toEqual(['Cu&t', '&Copy', '&Paste']);
  });

  // The role brings the key, and the Edit menu owns it.
  it('name no key of their own', () => {
    for (const item of editMenuItems({ selectionText: 'dose', isEditable: true })) {
      expect(Object.keys(item).sort()).toEqual(['label', 'role']);
    }
  });

  it('are what main appends after the spelling items, with no edit item of its own', () => {
    const main = readFileSync(join(__dirname, '..', 'main.ts'), 'utf8');
    const start = main.indexOf("webContents.on('context-menu'");
    const handler = main.slice(start, main.indexOf('menu.popup()', start));
    expect(start).toBeGreaterThan(-1);
    expect(handler).toMatch(
      /if \(!opensSystemMenu\(params\)\) return;\s+const menu = new Menu\(\)/
    );
    expect(handler.indexOf('spellingMenuEntries(')).toBeGreaterThan(-1);
    expect(handler.indexOf('editMenuItems(params)')).toBeGreaterThan(
      handler.indexOf('spellingMenuEntries(')
    );
    expect(handler).not.toMatch(/role:/);
  });
});

describe('a right click the page left to the system', () => {
  const frame = { parent: {} };

  it('opens the system’s menu on the app’s own page, and in a field of a framed one', () => {
    expect(opensSystemMenu({ isEditable: false, frame: { parent: null } })).toBe(true);
    expect(opensSystemMenu({ isEditable: true, frame: { parent: null } })).toBe(true);
    expect(opensSystemMenu({ isEditable: true, frame })).toBe(true);
    expect(opensSystemMenu({ isEditable: false })).toBe(true);
    // A frame that went away while the click was on its way.
    expect(opensSystemMenu({ isEditable: false, frame: null })).toBe(true);
  });

  it('opens none over the words of a framed page: a figure, a workbook, an HTML file', () => {
    expect(opensSystemMenu({ isEditable: false, frame })).toBe(false);
    expect(opensSystemMenu({ frame })).toBe(false);
  });
});
