import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { testAskPane } from '../test/askPane';
import { SurfaceView } from './SurfaceView';
import styles from './a2ui.css?raw';
import { foldMessages } from './engine';
import { FigurePlaceContext } from './figurePlace';
import { CATALOG_ID, type Component, type Prompt } from './protocol';

function surface(components: Component[], dataModel: Record<string, unknown> = {}) {
  return foldMessages([
    {
      version: '1.0',
      createSurface: { surfaceId: 'sample', catalogId: CATALOG_ID, components, dataModel },
    },
  ])[0];
}

function fields() {
  const label = { '@path': '/filters/label' };
  const flag = { '@path': '/filters/compare' };
  const region = { '@path': '/filters/group' };
  return surface(
    [
      { id: 'root', component: 'Card', child: 'body' },
      { id: 'body', component: 'Column', children: ['note', 'inputs', 'separator', 'review'] },
      { id: 'note', component: 'Notice', text: 'Choose groups to compare.' },
      { id: 'inputs', component: 'Row', children: ['field', 'check', 'choice'] },
      { id: 'field', component: 'TextField', label: 'Label', value: label },
      { id: 'check', component: 'CheckBox', label: 'Compare groups', value: flag },
      {
        id: 'choice',
        component: 'ChoicePicker',
        label: 'Group',
        options: [
          { label: 'First', value: 'one' },
          { label: 'Second', value: 'two' },
        ],
        value: region,
      },
      { id: 'separator', component: 'Divider' },
      {
        id: 'review',
        component: 'Button',
        child: 'ask',
        action: { event: { name: 'compare', context: { label, flag, region } } },
      },
      { id: 'ask', component: 'Text', text: 'Explain this comparison.' },
    ],
    {
      filters: { label: 'Baseline', compare: false, group: 'one' },
      unrelated: 'not part of the request',
    }
  );
}

const button = (name: string | RegExp) => screen.getByRole('button', { name });

afterEach(() => vi.restoreAllMocks());

describe('assistant-authored surfaces', () => {
  it('keeps edits of an older form local, shows them, and drafts only through its button', async () => {
    const source = fields();
    const { inChat, parts } = testAskPane();
    const onPrompt = vi.fn<Prompt>();
    const user = userEvent.setup();
    render(inChat(<SurfaceView surface={source} onPrompt={onPrompt} />));
    expect(screen.getByRole('separator')).toBeInTheDocument();
    const input = screen.getByRole('textbox', { name: 'Label' });
    expect(input).toHaveValue('Baseline');
    fireEvent.change(input, { target: { value: 'Follow-up' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await user.click(screen.getByRole('checkbox', { name: 'Compare groups' }));
    await user.click(screen.getByRole('radio', { name: 'Second' }));
    expect(source.dataModel).toMatchObject({
      filters: { label: 'Baseline', compare: false, group: 'one' },
    });
    expect(screen.getByText('Follow-up', { selector: 'dd' })).toBeVisible();
    expect(screen.getByText('two')).toBeVisible();
    expect(onPrompt).not.toHaveBeenCalled();
    expect(parts.prompt).not.toHaveBeenCalled();
    button('Draft reply for Explain this comparison.').focus();
    await user.keyboard('{Enter}');
    // No third argument: what an answer's own button writes is a draft.
    expect(onPrompt).toHaveBeenCalledExactlyOnceWith(
      'Explain this comparison.\nLabel = Follow-up\nCompare groups = true\nGroup = Second',
      {
        version: '1.0',
        action: {
          name: 'compare',
          surfaceId: 'sample',
          sourceComponentId: 'review',
          timestamp: expect.any(String),
          context: { label: 'Follow-up', flag: true, region: 'two' },
        },
      }
    );
    expect(new Date(onPrompt.mock.calls[0][1].action.timestamp).toISOString()).toBe(
      onPrompt.mock.calls[0][1].action.timestamp
    );
    expect(parts.prompt).not.toHaveBeenCalled();
  });

  it('gathers older fields into one form with one Send, and their values as they are read', async () => {
    const { inChat, sent } = testAskPane();
    const user = userEvent.setup();
    const form = surface(
      [
        { id: 'root', component: 'Column', children: ['name', 'group', 'compare', 'review'] },
        { id: 'name', component: 'TextField', label: 'Study', value: 'Original' },
        {
          id: 'group',
          component: 'ChoicePicker',
          label: 'Group',
          options: [
            { label: 'Control', value: 'c' },
            { label: 'Treatment', value: 't' },
          ],
          value: { '@path': '/group' },
        },
        { id: 'compare', component: 'CheckBox', label: 'Compare groups', value: true },
        { id: 'review', component: 'Button', child: 'ask', action: { event: { name: 'review' } } },
        { id: 'ask', component: 'Text', text: 'Review my choices.' },
      ],
      { group: 'c', unrelated: 'Do not include' }
    );
    const onPrompt = vi.fn<Prompt>();
    render(inChat(<SurfaceView surface={form} onPrompt={onPrompt} />));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'Follow-up' } });
    await user.click(screen.getByRole('radio', { name: 'Treatment' }));
    await user.click(screen.getByRole('checkbox', { name: 'Compare groups' }));
    const draft = button('Draft reply for Review my choices.');
    expect(draft).toHaveAccessibleDescription(/includes all form fields/);
    await user.click(draft);
    expect(onPrompt).toHaveBeenCalledExactlyOnceWith(
      'Review my choices.\nStudy = Follow-up\nGroup = Treatment\nCompare groups = false',
      expect.objectContaining({
        action: expect.objectContaining({
          name: 'review',
          sourceComponentId: 'review',
          context: {},
        }),
      })
    );
    expect(sent()).toEqual([]);
    await user.click(button('Send'));
    expect(sent()).toEqual(['Study: Follow-up\nGroup: Treatment\nCompare groups: No']);
  });

  it('gives its words, notes and boxes the look they ask for, and nothing without one', () => {
    const parts = (look?: Record<string, unknown>) =>
      surface([
        { id: 'root', component: 'Card', child: 'body', ...(look && { look: { width: 420 } }) },
        { id: 'body', component: 'Column', children: ['words', 'note', 'line', 'pair'] },
        { id: 'words', component: 'Text', text: 'Read this first.', ...(look && { look }) },
        { id: 'note', component: 'Notice', text: 'Counts are rounded.', ...(look && { look }) },
        { id: 'line', component: 'Divider', ...(look && { look: { width: 300 } }) },
        { id: 'pair', component: 'Row', children: ['last'], ...(look && { look }) },
        { id: 'last', component: 'Text', text: 'Then this.' },
      ]);
    const { container, rerender } = render(<SurfaceView surface={parts()} />);
    expect(container.querySelector('.br-a2ui [style]:not(.br-fill-surface)')).toBeNull();
    rerender(
      <SurfaceView surface={parts({ text: 20, rules: [{ marks: 'all', color: 'grey' }] })} />
    );
    const part = (selector: string) => container.querySelector<HTMLElement>(selector)!.style;
    expect(part('.br-a2ui-card').maxWidth).toBe('420px');
    expect(part('.br-a2ui-divider').maxWidth).toBe('300px');
    expect(part('.br-a2ui-text')).toMatchObject({ fontSize: '20px', color: 'var(--text-muted)' });
    expect(part('.br-fill-surface')).toMatchObject({
      fontSize: '20px',
      color: 'var(--text-muted)',
    });
    expect(part('.br-fill-surface').getPropertyValue('--note-fade-ground')).not.toBe('');
    // Words inside a part that was asked to be larger read its size, through a2ui.css.
    expect(part('.br-a2ui-row').getPropertyValue('--br-part-text')).toBe('20px');
    expect(styles).toContain('font-size: var(--br-part-text, var(--text-prose))');
  });

  it('answers a decision with its words, and lends model text no authority of the app', async () => {
    const { inChat, parts, sent } = testAskPane();
    const onPrompt = vi.fn<Prompt>();
    const decision = surface([
      {
        id: 'root',
        component: 'Decision',
        question: 'Which wording?',
        choices: [
          { label: 'Allow once', value: 'allow_once' },
          { label: 'Skip', value: 'skip' },
        ],
      },
    ]);
    render(inChat(<SurfaceView surface={decision} onPrompt={onPrompt} />));
    fireEvent.click(await screen.findByRole('button', { name: 'Allow once' }));
    expect(sent()).toEqual([]);
    // A press in the first moments may have been meant for what stood there before.
    vi.spyOn(performance, 'now').mockReturnValue(performance.now() + 1000);
    fireEvent.click(button('Allow once'));
    await waitFor(() => expect(sent()).toEqual(['Allow once']));
    const [, event] = parts.prompt.mock.calls[0];
    expect(event.action).toMatchObject({ name: 'answer', context: {} });
    expect(parts.answerWaiting).not.toHaveBeenCalled();
    expect(onPrompt).not.toHaveBeenCalled();
  });

  it('starts every answer afresh, and takes the controls away where nothing can be answered', () => {
    const { inChat, parts } = testAskPane();
    const onPrompt = vi.fn<Prompt>();
    const second = fields();
    const { rerender } = render(inChat(<SurfaceView surface={fields()} onPrompt={onPrompt} />));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'Local edit' } });
    rerender(inChat(<SurfaceView surface={second} onPrompt={onPrompt} />));
    expect(screen.getByRole('textbox')).toHaveValue('Baseline');
    rerender(inChat(<SurfaceView surface={second} onPrompt={onPrompt} readOnly />, 'closed'));
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(screen.queryByRole('button')).toBeNull();
    expect(screen.getByText('Label, Compare groups, Group')).toBeVisible();
    expect(onPrompt).not.toHaveBeenCalled();
    expect(parts.prompt).not.toHaveBeenCalled();
  });

  it('shows one view of a surface alone, with the room of the side panel', () => {
    const table = {
      id: 'table',
      component: 'DataFrameViewer',
      title: 'Plates',
      columns: ['Plate'],
      rows: Array.from({ length: 20 }, (_, i) => [i + 1]),
    };
    const data = surface([
      { id: 'root', component: 'Column', children: ['words', 'table'] },
      { id: 'words', component: 'Text', text: 'Twenty plates.' },
      table,
    ]);
    const { container, rerender } = render(<SurfaceView surface={data} />);
    expect(screen.getByText('Twenty plates.')).toBeVisible();
    expect(container.querySelectorAll('tbody tr')).toHaveLength(12);
    rerender(<SurfaceView surface={data} only="table" place="panel" />);
    expect(screen.queryByText('Twenty plates.')).toBeNull();
    expect(container.querySelectorAll('tbody tr')).toHaveLength(20);
    // A tab that says where it is says so for every view in it.
    rerender(
      <FigurePlaceContext.Provider value="panel">
        <SurfaceView surface={data} only="table" />
      </FigurePlaceContext.Provider>
    );
    expect(container.querySelectorAll('tbody tr')).toHaveLength(20);
  });

  it('says that a table was asked about, which can also be drawn', () => {
    const onPrompt = vi.fn<Prompt>();
    const table = {
      id: 'root',
      component: 'DataFrameViewer',
      title: 'Samples',
      columns: ['Sample'],
      rows: [['S1']],
    };
    render(<SurfaceView surface={surface([table])} onPrompt={onPrompt} />);
    fireEvent.click(button('Ask about it'));
    expect(onPrompt.mock.calls[0][1]?.action.context).toMatchObject({
      title: 'Samples',
      table: true,
    });
  });

  it('puts a page in the root figure only, and asks by opening the composer on its name', () => {
    const onPrompt = vi.fn<Prompt>();
    const chart = {
      id: 'root',
      component: 'Figure',
      kind: 'chart',
      title: 'Visits',
      summary: 'Three observations.',
      caption: 'Week one.',
    };
    const host = <span>Host preview</span>;
    const { rerender } = render(
      <SurfaceView surface={surface([chart])} onPrompt={onPrompt} figure={host} />
    );
    const frame = screen.getByRole('figure', { name: 'Visits' });
    expect(frame).toHaveAccessibleDescription('Week one.');
    expect(within(frame).getByText('Host preview')).toBeVisible();
    expect(within(frame).queryByText('Three observations.')).toBeNull();
    fireEvent.click(within(frame).getByRole('button', { name: 'Ask about it' }));
    expect(onPrompt).toHaveBeenCalledExactlyOnceWith(
      'About “Visits”: ',
      expect.objectContaining({
        action: expect.objectContaining({
          name: 'askFigure',
          context: expect.objectContaining({ title: 'Visits', looks: [] }),
        }),
      }),
      'draft'
    );
    rerender(
      <SurfaceView
        surface={surface([
          { id: 'root', component: 'Card', child: 'copy' },
          { ...chart, id: 'copy' },
        ])}
        figure={host}
      />
    );
    expect(screen.queryByText('Host preview')).toBeNull();
    // A saved chat asks nothing; its figures can still be copied.
    expect(
      screen.getAllByRole('button').map((button) => button.getAttribute('aria-label'))
    ).toEqual(['Copy']);
    expect(screen.getByText('Three observations.')).toBeVisible();
  });

  it('does not interpret runtime-shaped events or permit a model to supply a preview', () => {
    const onPrompt = vi.fn<Prompt>();
    const proposal = surface([
      {
        id: 'root',
        component: 'Button',
        child: 'text',
        action: { event: { name: 'allow_once', context: { reason: 'Example' } } },
      },
      { id: 'text', component: 'Text', text: 'Authorize' },
    ]);
    render(<SurfaceView surface={proposal} onPrompt={onPrompt} figure={<span>Host slot</span>} />);
    expect(screen.queryByText('Host slot')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Authorize' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Draft reply for Authorize' }));
    expect(onPrompt).toHaveBeenCalledExactlyOnceWith(
      'Authorize',
      expect.objectContaining({
        action: expect.objectContaining({ name: 'allow_once', context: { reason: 'Example' } }),
      })
    );
  });

  it('rolls back edits that would turn a label into a credential request', () => {
    const { inChat, parts } = testAskPane();
    const form = surface(
      [
        { id: 'root', component: 'Column', children: ['first', 'second'] },
        {
          id: 'first',
          component: 'TextField',
          label: 'Description',
          value: { '@path': '/description' },
        },
        { id: 'second', component: 'TextField', label: { '@path': '/description' } },
      ],
      { description: 'Notes' }
    );
    render(inChat(<SurfaceView surface={form} />));
    const description = screen.getByRole('textbox', { name: 'Description' });
    fireEvent.change(description, { target: { value: 'Password' } });
    expect(screen.getByRole('alert')).toHaveTextContent('previous value');
    expect(description).toHaveValue('Notes');
    expect(screen.queryByRole('textbox', { name: 'Password' })).toBeNull();
    expect(parts.prompt).not.toHaveBeenCalled();
  });

  it('bounds a button draft when the large field is absent from event context', () => {
    const onPrompt = vi.fn<Prompt>();
    const { inChat } = testAskPane();
    const form = surface([
      { id: 'root', component: 'Column', children: ['notes', 'review'] },
      { id: 'notes', component: 'TextField', label: 'Notes' },
      { id: 'review', component: 'Button', child: 'ask', action: { event: { name: 'review' } } },
      { id: 'ask', component: 'Text', text: 'Review.' },
    ]);
    render(inChat(<SurfaceView surface={form} onPrompt={onPrompt} />));
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '長'.repeat(3000) } });
    fireEvent.click(screen.getByRole('button', { name: 'Draft reply for Review.' }));
    expect(onPrompt).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('too large');
  });

  it('does not send an answer that is too long to be one message', () => {
    const { inChat, sent } = testAskPane();
    const long = surface([
      { id: 'root', component: 'TextField', label: 'Notes', value: '長'.repeat(3000) },
    ]);
    render(inChat(<SurfaceView surface={long} />));
    expect(button('Send')).toBeDisabled();
    fireEvent.keyDown(screen.getByRole('textbox'), { key: 'Enter', metaKey: true });
    expect(sent()).toEqual([]);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'Shorter' } });
    expect(button('Send')).toBeEnabled();
  });
});
