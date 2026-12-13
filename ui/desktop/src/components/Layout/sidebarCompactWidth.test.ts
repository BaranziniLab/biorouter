import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { SIDEBAR_COMPACT_WIDTH, SIDEBAR_RAIL_MIN_WIDTH } from './yieldLadder';
import { SIDEBAR_COMPACT_TITLE_WIDTH } from './TitlebarControls';

describe('sidebar and titlebar breakpoints', () => {
  it('keeps the rail between the column and titlebar thresholds', () => {
    expect(SIDEBAR_COMPACT_WIDTH).toBe(1170);
    expect(SIDEBAR_RAIL_MIN_WIDTH).toBe(815);
    expect(SIDEBAR_COMPACT_TITLE_WIDTH).toBe(SIDEBAR_RAIL_MIN_WIDTH);
  });

  it('is declared exactly once across the layout + chat sources', () => {
    const files = [
      'Layout/yieldLadder.ts',
      'Layout/AppLayout.tsx',
      'Layout/TitlebarControls.tsx',
      'BaseChat.tsx',
      'chatGroups/ChatGroupsShell.tsx',
    ];

    const declarations = files.flatMap((file) => {
      const source = readFileSync(join(__dirname, '..', file), 'utf8');
      const hits = source.match(/const\s+\w+\s*=\s*(?:1170|815)\b/g) ?? [];
      return hits.map((hit) => `${file}: ${hit}`);
    });

    expect(declarations).toEqual([
      'Layout/yieldLadder.ts: const SIDEBAR_COMPACT_WIDTH = 1170',
      'Layout/yieldLadder.ts: const SIDEBAR_RAIL_MIN_WIDTH = 815',
    ]);
  });
});
