import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { SurfaceView } from './SurfaceView';
import styles from './a2ui.css?raw';
import { foldMessages } from './engine';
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

describe('assistant-authored surfaces', () => {
  it('keeps bound edits local, previews the values, and drafts only through explicit activation', async () => {
    const source = fields();
    const onPrompt = vi.fn<Prompt>();
    const user = userEvent.setup();
    render(<SurfaceView surface={source} onPrompt={onPrompt} />);
    expect(screen.getByRole('separator')).toBeInTheDocument();
    expect(screen.getByText(/Never enter passwords/)).toBeVisible();
    const input = screen.getByRole('textbox', { name: 'Label' });
    expect(input).toHaveAttribute('autocomplete', 'off');
    expect(input).toHaveAccessibleDescription(/Never enter passwords/);
    fireEvent.change(input, { target: { value: 'Follow-up' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await user.click(screen.getByRole('checkbox', { name: 'Compare groups' }));
    const picker = screen.getByRole('combobox', { name: 'Group' });
    picker.focus();
    await user.keyboard('{ArrowDown}{End}{Enter}');
    expect(source.dataModel).toMatchObject({
      filters: { label: 'Baseline', compare: false, group: 'one' },
    });
    expect(screen.getByText('Follow-up')).toBeVisible();
    expect(screen.getByText('two')).toBeVisible();
    expect(onPrompt).not.toHaveBeenCalled();
    screen.getByRole('button', { name: 'Draft reply for Explain this comparison.' }).focus();
    await user.keyboard('{Enter}');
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
  });

  it('drafts current visible field values when the button has no context bindings', async () => {
    const onPrompt = vi.fn<Prompt>();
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
    render(<SurfaceView surface={form} onPrompt={onPrompt} />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'Follow-up' } });
    screen.getByRole('combobox', { name: 'Group' }).focus();
    await user.keyboard('{ArrowDown}{End}{Enter}');
    await user.click(screen.getByRole('checkbox', { name: 'Compare groups' }));
    expect(onPrompt).not.toHaveBeenCalled();
    const draft = screen.getByRole('button', { name: 'Draft reply for Review my choices.' });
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
  });

  it('groups repeated follow-up hints without hiding form or read-only guidance', () => {
    const onPrompt = vi.fn<Prompt>();
    const view = surface([
      {
        id: 'root',
        component: 'Decision',
        question: 'Which direction?',
        choices: [
          { label: 'North', value: 'n' },
          { label: 'South', value: 's' },
        ],
      },
    ]);
    render(
      <>
        <style>{styles}</style>
        <SurfaceView surface={view} onPrompt={onPrompt} />
        <SurfaceView surface={view} onPrompt={onPrompt} />
        <SurfaceView surface={fields()} onPrompt={onPrompt} />
        <SurfaceView surface={view} readOnly />
        <SurfaceView surface={view} onPrompt={onPrompt} />
      </>
    );
    const hints = screen.getAllByText('Follow-ups open as drafts for you to review.');
    expect(hints).toHaveLength(3);
    expect(hints[0]).toBeVisible();
    expect(hints[1]).not.toBeVisible();
    expect(screen.getByText(/Never enter passwords/)).toBeVisible();
    expect(screen.getByText('Read-only response')).toBeVisible();
    expect(hints[2]).toBeVisible();
  });

  it('offers a reply for a decision without lending model text runtime authority', () => {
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
    const { rerender } = render(<SurfaceView surface={decision} onPrompt={onPrompt} />);
    const reply = screen.getByRole('button', { name: 'Draft reply' });
    expect(reply).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Allow once' })).toBeNull();
    fireEvent.click(screen.getByRole('radio', { name: 'Allow once' }));
    expect(onPrompt).not.toHaveBeenCalled();
    fireEvent.click(reply);
    expect(onPrompt.mock.calls[0][1].action).toMatchObject({
      name: 'choose',
      context: { value: 'allow_once', question: 'Which wording?' },
    });
    rerender(<SurfaceView surface={{ ...decision }} onPrompt={onPrompt} />);
    expect(screen.getByRole('button', { name: 'Draft reply' })).toBeDisabled();
  });

  it('separates answers, including repeat surface IDs and read-only transitions', () => {
    const onPrompt = vi.fn<Prompt>();
    const first = fields(),
      second = fields();
    const { rerender } = render(<SurfaceView surface={first} onPrompt={onPrompt} />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'Local edit' } });
    rerender(<SurfaceView surface={second} onPrompt={onPrompt} />);
    expect(screen.getByRole('textbox')).toHaveValue('Baseline');
    rerender(<SurfaceView surface={second} onPrompt={onPrompt} readOnly />);
    expect(screen.getByRole('textbox')).toHaveAttribute('readonly');
    expect(screen.getByRole('checkbox')).toBeDisabled();
    expect(screen.queryByRole('button', { name: /Draft/ })).toBeNull();
    expect(onPrompt).not.toHaveBeenCalled();
  });

  it('uses only a host-supplied root preview and keeps caption questions distinct', () => {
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
    fireEvent.click(
      within(frame).getByRole('button', { name: 'Ask about the caption for Visits' })
    );
    expect(onPrompt.mock.calls[0][1].action).toMatchObject({
      name: 'askCaption',
      context: { title: 'Visits', caption: 'Week one.' },
    });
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
    expect(screen.queryByRole('button')).toBeNull();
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
    const onPrompt = vi.fn<Prompt>();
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
    render(<SurfaceView surface={form} onPrompt={onPrompt} />);
    const description = screen.getByRole('textbox', { name: 'Description' });
    fireEvent.change(description, { target: { value: 'Password' } });
    expect(screen.getByRole('alert')).toHaveTextContent('previous value');
    expect(description).toHaveValue('Notes');
    expect(screen.queryByRole('textbox', { name: 'Password' })).toBeNull();
    expect(onPrompt).not.toHaveBeenCalled();
  });

  it('also bounds a button draft when the large field is absent from event context', () => {
    const onPrompt = vi.fn<Prompt>();
    const form = surface([
      { id: 'root', component: 'Column', children: ['notes', 'review'] },
      { id: 'notes', component: 'TextField', label: 'Notes' },
      { id: 'review', component: 'Button', child: 'ask', action: { event: { name: 'review' } } },
      { id: 'ask', component: 'Text', text: 'Review.' },
    ]);
    render(<SurfaceView surface={form} onPrompt={onPrompt} />);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '長'.repeat(3000) } });
    fireEvent.click(screen.getByRole('button', { name: 'Draft reply for Review.' }));
    expect(onPrompt).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('too large');
  });

  it('rejects an oversized draft without silently removing context', () => {
    const onPrompt = vi.fn<Prompt>();
    render(
      <SurfaceView
        surface={surface([
          { id: 'root', component: 'TextField', label: 'Notes', value: '長'.repeat(3000) },
        ])}
        onPrompt={onPrompt}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: 'Draft field values' }));
    expect(onPrompt).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('too large');
  });
});
