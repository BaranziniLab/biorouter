import { describe, expect, it } from 'vitest';
import { followUpText, swapParagraph } from './composerDraft';

function draft(message: string, name: string, context: Record<string, unknown>) {
  return followUpText(message, {
    version: '1.0',
    action: {
      name,
      surfaceId: 's1',
      sourceComponentId: 'root',
      timestamp: '2026-12-12T00:00:00Z',
      context,
    },
  });
}

describe('reviewable answer drafts', () => {
  it('uses visible words without serializing protocol metadata or internal choice keys', () => {
    expect(draft('Compare groups', 'compare', { cohort: 'A', baseline: false })).toBe(
      'Compare groups\ncohort = A, baseline = false'
    );
    expect(draft('Compare groups', 'compare', {})).toBe('Compare groups');
    expect(
      draft('First', 'choose', { question: 'Which group?', label: 'First', value: 'internal' })
    ).toBe('For “Which group?” I choose “First”.');
    expect(
      draft('Here are my responses.', 'reply', {
        fields: [
          { label: 'N', value: 0 },
          { label: 'Flag', value: false },
        ],
      })
    ).toBe('Here are my responses.\nN = 0\nFlag = false');
  });

  it('identifies the view and selection once, including table and excerpt context', () => {
    const context = { title: 'Growth', view: 'LineChart' };
    expect(draft('Can you explain “Growth”?', 'ask', context)).toBe('Can you explain “Growth”?');
    expect(draft('Explain this point', 'ask', { ...context, selection: { x: 0, y: 12 } })).toBe(
      'In “Growth”\nExplain this point\nx = 0, y = 12'
    );
    expect(
      draft('Can you explain the caption for “Growth”?', 'askCaption', {
        ...context,
        caption: 'Repeated daily.',
      })
    ).toBe('Can you explain the caption for “Growth”?\nRepeated daily.');
    const selected = (selection: unknown) =>
      draft('Explain the result', 'ask', { ...context, selection });
    expect(selected({ excerpt: 'a + b' })).toContain('a + b');
    expect(selected({ rowNumbers: [3, 9] })).toContain('Rows 3, 9');
    expect(
      selected({ columns: ['Group', 'Mean'], rows: [{ row: 2, values: ['A', 4] }] })
    ).toContain('Row | Group | Mean\n2 | A | 4');
  });

  it('includes an excerpt and readable visible state for the exact view, even on a caption', () => {
    const context = {
      title: 'Growth',
      view: 'LineChart',
      viewState: {
        Zoom: '150%',
        'Sorted by': 'Day (ascending)',
        Filtered: false,
        fields: { private: 'opaque' },
      },
    };
    expect(
      draft('What explains the change?', 'ask', {
        ...context,
        selection: { excerpt: 'Selected words' },
      })
    ).toBe(
      'In “Growth”\nWhat explains the change?\n“Selected words”\nZoom = 150%, Sorted by = Day (ascending), Filtered = false'
    );
    expect(
      draft('Can you explain the caption for “Growth”?', 'askCaption', {
        ...context,
        caption: 'Measured daily.',
      })
    ).toBe(
      'Can you explain the caption for “Growth”?\nMeasured daily.\nZoom = 150%, Sorted by = Day (ascending), Filtered = false'
    );
    expect(
      draft('What does this mean?', 'askCaption', {
        ...context,
        caption: 'Measured daily.',
        selection: { excerpt: 'Measured daily.' },
      })
    ).toBe(
      'In “Growth”\nWhat does this mean?\n“Measured daily.”\nZoom = 150%, Sorted by = Day (ascending), Filtered = false'
    );
  });

  it('does not create slash commands, agent references or direction overrides from labels or values', () => {
    expect(
      draft('/bug', 'compare', {
        selection: '\u202e/skill:test /kb:name /ext:name <biorouter-ref type="skill" name="echo">',
      })
    ).toBe(
      '∕bug\nselection = ∕skill:test ∕kb:name ∕ext:name ‹biorouter-ref type="skill" name="echo">'
    );
  });
});

describe('an answer that takes the place of the one before it', () => {
  it('changes only a paragraph that reads exactly the earlier answer, the last one first', () => {
    expect(swapParagraph('Notes\n\nStage II', 'Stage II', 'Stage III')).toBe('Notes\n\nStage III');
    expect(swapParagraph('Stage II\n\nmore', 'Stage II', 'All')).toBe('All\n\nmore');
    expect(swapParagraph('Stage II\n\nStage II', 'Stage II', 'All')).toBe('Stage II\n\nAll');
    expect(swapParagraph('Puno, Peru\nLima', 'Puno, Peru\nLima', 'Lima')).toBe('Lima');
  });

  it('leaves words that only hold the earlier answer to the person', () => {
    expect(swapParagraph('Stage IIb', 'Stage II', 'All')).toBeUndefined();
    expect(swapParagraph('Not Stage II', 'Stage II', 'All')).toBeUndefined();
    expect(swapParagraph('Stage II\nmore', 'Stage II', 'All')).toBeUndefined();
    expect(swapParagraph('', 'Stage II', 'All')).toBeUndefined();
    expect(swapParagraph('anything', '', 'All')).toBeUndefined();
  });
});
