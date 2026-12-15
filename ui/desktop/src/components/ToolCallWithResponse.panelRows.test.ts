import { describe, expect, it } from 'vitest';
import { summarizeToolCall } from './ToolCallWithResponse';
import { toolRowLabel } from './toolCallCopy';

describe('side panel rows', () => {
  it.each<[string, Record<string, unknown>, string, string]>([
    ['read', {}, 'Reading the side panel', 'Read the side panel'],
    ['read', { tab: 'p-2', capture: false }, 'Reading the side panel', 'Read the side panel'],
    ['read', { capture: true }, 'Capturing the side panel', 'Captured the side panel'],
    [
      'show',
      { action: 'open', target: '/data/runs/week 4/counts.csv', line: 12 },
      'Opening counts.csv in the side panel',
      'Opened counts.csv in the side panel',
    ],
    [
      'show',
      { action: 'open', target: 'https://www.ncbi.nlm.nih.gov/gene/2034' },
      'Opening ncbi.nlm.nih.gov/gene/2034 in the side panel',
      'Opened ncbi.nlm.nih.gov/gene/2034 in the side panel',
    ],
    [
      'show',
      { action: 'open', target: 'ui://volcano/3f2a' },
      'Opening a tab in the side panel',
      'Opened a tab in the side panel',
    ],
    [
      'show',
      { action: 'open' },
      'Opening a tab in the side panel',
      'Opened a tab in the side panel',
    ],
    ['show', { action: 'show', tab: 'p-1' }, 'Showing a side panel tab', 'Showed a side panel tab'],
    [
      'show',
      { action: 'close', tab: 'p-1' },
      'Closing a side panel tab',
      'Closed a side panel tab',
    ],
    ['show', { action: 'reload' }, 'Reloading a side panel tab', 'Reloaded a side panel tab'],
  ])('says what a %s call does: %j', (tool, args, running, done) => {
    const name = `workspace__workspace_${tool === 'read' ? 'read_panel' : 'show_in_panel'}`;
    const summary = summarizeToolCall({ name, arguments: args });
    expect(summary).toBe(running);
    expect(toolRowLabel(summary, 'done')).toBe(done);
  });
});
