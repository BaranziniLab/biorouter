import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { editMenuItems } from './nativeContextMenu';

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

  it('carry the labels and shortcuts a person knows', () => {
    expect(editMenuItems({ selectionText: 'dose', isEditable: true })).toEqual([
      { label: 'Cut', accelerator: 'CmdOrCtrl+X', role: 'cut' },
      { label: 'Copy', accelerator: 'CmdOrCtrl+C', role: 'copy' },
      { label: 'Paste', accelerator: 'CmdOrCtrl+V', role: 'paste' },
    ]);
  });

  it('are what main appends after the spelling items, with no edit item of its own', () => {
    const main = readFileSync(join(__dirname, '..', 'main.ts'), 'utf8');
    const start = main.indexOf("webContents.on('context-menu'");
    const handler = main.slice(start, main.indexOf('menu.popup()', start));
    expect(start).toBeGreaterThan(-1);
    expect(handler.indexOf('spellingMenuEntries(')).toBeGreaterThan(-1);
    expect(handler.indexOf('editMenuItems(params)')).toBeGreaterThan(
      handler.indexOf('spellingMenuEntries(')
    );
    expect(handler).not.toMatch(/role:/);
  });
});
