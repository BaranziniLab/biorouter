import { createRef, useState } from 'react';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BROWSER_SURFACE_MARKER } from '../../utils/surface';
import { AnswerChips, CHIPS_GUARD_MS, type AnswerChipsHandle } from './AnswerChips';
import { AskBlock, type AskBlockProps } from './AskBlock';
import { cleanField } from './ask';
import { createAskHost } from './askHost';
import { ControlsRow } from './ControlsRow';
import type { Ask, AskField } from './types';

const build = (kind: Ask['kind'], fields: Array<Record<string, unknown>>, rest = {}): Ask => ({
  key: 'ask',
  kind,
  fields: fields.map((field) => cleanField(field)!),
  ...rest,
});
const ROWS = build('question', [
  {
    name: 'q',
    type: 'choice',
    label: 'Delete the old counts?',
    options: ['Yes', 'Only the copies'],
    required: true,
  },
]);
const SEVERAL = build('question', [
  {
    name: 'q',
    type: 'choice',
    label: 'Export as what?',
    options: ['CSV table', 'PDF figure', 'R script'],
    many: true,
    required: true,
  },
]);
const SHORT = build('question', [
  { name: 'q', type: 'choice', label: 'Which stage?', options: ['II', 'III'], required: true },
]);
const FORM = build(
  'form',
  [
    { name: 'run', type: 'text', label: 'Run name', required: true },
    { name: 'width', type: 'number', label: 'Width', min: 3, max: 12, value: 7, unit: 'in' },
    { name: 'title', type: 'text', label: 'Title', value: 'Counts', more: true },
  ],
  { title: 'Figure 2', note: 'For the paper' }
);

const draw = (ask: Ask, props: Partial<AskBlockProps> = {}) => {
  const send = vi.fn<AskBlockProps['send']>(() => true);
  const view = render(<AskBlock ask={ask} state="open" send={send} {...props} />);
  return {
    send,
    ...view,
    words: () => send.mock.calls.map(([words]) => words),
    again: (next: Partial<AskBlockProps>) =>
      act(async () =>
        view.rerender(<AskBlock ask={ask} state="open" send={send} {...props} {...next} />)
      ),
  };
};
const button = (name: string | RegExp) => screen.getByRole('button', { name });
const sendButton = () => button(/^Send/);
const pastGuard = () => {
  const later = performance.now() + CHIPS_GUARD_MS + 1;
  vi.spyOn(performance, 'now').mockReturnValue(later);
};

afterEach(() => {
  vi.restoreAllMocks();
  delete document.documentElement.dataset.biorouterSurface;
});

describe('a question', () => {
  it('is a group named by its words, with native radios and one Send', async () => {
    const user = userEvent.setup();
    const { words } = draw(ROWS);
    const group = screen.getByRole('group', { name: 'Delete the old counts?' });
    expect(group).toBeInTheDocument();
    expect(sendButton()).toBeDisabled();
    expect(screen.getAllByRole('radio').map((it) => (it as HTMLInputElement).checked)).toEqual([
      false,
      false,
      false,
    ]);
    await user.click(screen.getByRole('radio', { name: 'Only the copies' }));
    await user.click(sendButton());
    expect(words()).toEqual(['Only the copies']);
  });

  it('gives one Tab stop to the radios, and the boxes one each', () => {
    const { unmount } = draw(ROWS);
    const names = new Set(
      screen.getAllByRole('radio').map((radio) => (radio as HTMLInputElement).name)
    );
    expect(names.size).toBe(1);
    expect([...names][0]).not.toBe('');
    unmount();
    draw(SEVERAL);
    expect(screen.getAllByRole('checkbox')).toHaveLength(4);
  });

  it('takes words of the person, and Enter in that box is the answer', async () => {
    const user = userEvent.setup();
    const { words } = draw(ROWS);
    await user.click(screen.getByRole('radio', { name: 'Something else' }));
    const box = await screen.findByRole('textbox', { name: 'Something else' });
    expect(box).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(words()).toEqual([]);
    await user.type(box, 'Keep them all{Enter}');
    expect(words()).toEqual(['Keep them all']);
  });

  it('sends with Cmd or Ctrl and Enter from any row', async () => {
    const user = userEvent.setup();
    const { words, send } = draw(SEVERAL, { send: vi.fn(() => false) });
    await user.click(screen.getByRole('checkbox', { name: 'R script' }));
    await user.click(screen.getByRole('checkbox', { name: 'CSV table' }));
    await user.keyboard('{Enter}');
    expect(send).not.toHaveBeenCalled();
    expect(words()).toEqual([]);
  });

  it.each(['metaKey', 'ctrlKey'])('%s and Enter', async (modifier) => {
    const { words } = draw(SEVERAL);
    fireEvent.click(screen.getByRole('checkbox', { name: 'R script' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'CSV table' }));
    await act(async () => {
      fireEvent.keyDown(screen.getByRole('checkbox', { name: 'CSV table' }), {
        key: 'Enter',
        [modifier]: true,
      });
    });
    expect(words()).toEqual(['CSV table, R script']);
  });
});

describe('a form', () => {
  it('goes to the next field with Enter, and is never sent by an Enter meant for one', async () => {
    const user = userEvent.setup();
    const { send } = draw(FORM);
    const name = screen.getByRole('textbox', { name: 'Run name' });
    await user.type(name, 'r12{Enter}');
    expect(send).not.toHaveBeenCalled();
    expect(screen.getByRole('spinbutton', { name: 'Width' })).toHaveFocus();
    await user.keyboard('{Enter}');
    expect(sendButton()).toHaveFocus();
    expect(send).not.toHaveBeenCalled();
    await user.keyboard('{Enter}');
    expect(send).toHaveBeenCalledTimes(1);
    // What stood behind More options was not on the screen.
    expect(send.mock.calls[0][0]).toBe('Run name: r12\nWidth: 7 in');
  });

  it('goes to the first field that is missing with Cmd+Enter, and says what it needs', async () => {
    const { send } = draw(FORM);
    const width = screen.getByRole('spinbutton', { name: 'Width' });
    fireEvent.keyDown(width, { key: 'Enter', metaKey: true });
    const name = screen.getByRole('textbox', { name: 'Run name' });
    expect(name).toHaveFocus();
    expect(name).toHaveAccessibleDescription('Fill this in.');
    expect(send).not.toHaveBeenCalled();
    fireEvent.change(name, { target: { value: 'r12' } });
    expect(name).not.toHaveAccessibleDescription();
    await act(async () => {
      fireEvent.keyDown(name, { key: 'Enter', ctrlKey: true });
    });
    expect(send).toHaveBeenCalledTimes(1);
  });

  it('says what is wrong with a field once the person left it, or at once when typing on cannot help', () => {
    draw(FORM);
    const width = screen.getByRole('spinbutton', { name: 'Width' });
    fireEvent.change(width, { target: { value: '1' } });
    // It may become 10.
    expect(width).not.toHaveAccessibleDescription();
    expect(sendButton()).toBeDisabled();
    fireEvent.change(width, { target: { value: '42' } });
    expect(width).toHaveAccessibleDescription('Enter 3 to 12.');
    expect(width).toBeInvalid();
    fireEvent.blur(width);
    expect(width).toHaveValue('12');
    expect(width).not.toHaveAccessibleDescription();
  });

  it('moves a number with its arrows and its slider, by the same step', () => {
    draw(FORM);
    const width = screen.getByRole('spinbutton', { name: 'Width' });
    const track = screen.getByRole('slider', { name: 'Width' });
    fireEvent.keyDown(width, { key: 'ArrowUp' });
    expect(width).toHaveValue('8');
    expect(track).toHaveAttribute('aria-valuetext', '8 in');
    fireEvent.keyDown(track, { key: 'ArrowLeft' });
    expect(width).toHaveValue('7');
    fireEvent.change(width, { target: { value: '7.5' } });
    expect(track).toHaveAttribute('aria-valuenow', '7.5');
  });

  it('says a lone field’s label only where the title does not ask for it already', () => {
    const lone = (title: string, field: Partial<AskField> & Pick<AskField, 'type'>) => {
      const { unmount } = draw(
        build('form', [{ name: 'a', label: 'The field', ...field }], { title })
      );
      const shown = [...document.querySelectorAll('label, legend')].some(
        (label) => label.textContent?.includes('The field') && !label.matches('.sr-only')
      );
      unmount();
      return shown;
    };
    expect(lone('When was S11 collected?', { type: 'date' })).toBe(false);
    expect(lone('Where should it go?', { type: 'file', folder: true })).toBe(false);
    expect(lone('Before I run it', { type: 'number' })).toBe(true);
    // A switch without its words would say nothing.
    expect(lone('Before I run it?', { type: 'boolean' })).toBe(true);
  });

  it('opens More options once, and then sends what it shows', async () => {
    const user = userEvent.setup();
    const { send } = draw(FORM);
    await user.type(screen.getByRole('textbox', { name: 'Run name' }), 'r12');
    await user.click(button('More options'));
    const title = screen.getByRole('textbox', { name: 'Title' });
    await vi.waitFor(() => expect(title).toHaveFocus());
    expect(screen.queryByRole('button', { name: 'More options' })).toBeNull();
    await user.click(sendButton());
    expect(send.mock.calls[0][0]).toBe('Run name: r12\nWidth: 7 in\nTitle: Counts');
  });

  it('keeps a new line for a long text alone', async () => {
    const user = userEvent.setup();
    const { words } = draw(
      build('form', [{ name: 't', type: 'text', label: 'Abstract', long: true }])
    );
    const box = screen.getByRole('textbox', { name: 'Abstract' });
    await user.type(box, 'One{Enter}two');
    expect(box).toHaveValue('One\ntwo');
    expect(words()).toEqual([]);
    await user.keyboard('{Meta>}{Enter}{/Meta}');
    expect(words()).toEqual(['Abstract: One\ntwo']);
  });

  it('makes one line of a pasted paragraph in a one line field', () => {
    draw(FORM);
    const name = screen.getByRole('textbox', { name: 'Run name' });
    fireEvent.change(name, { target: { value: 'run\n12' } });
    expect(name).toHaveValue('run 12');
  });

  it('puts its words in the composer instead when asked to', async () => {
    const user = userEvent.setup();
    const draft = vi.fn();
    const { send } = draw(FORM, { draft });
    await user.click(button('Edit in the composer'));
    expect(draft).toHaveBeenCalledWith('Width: 7 in');
    expect(send).not.toHaveBeenCalled();
  });

  it('starts again when another form takes its place', () => {
    const { rerender } = draw(FORM);
    fireEvent.change(screen.getByRole('textbox', { name: 'Run name' }), { target: { value: 'r' } });
    rerender(<AskBlock ask={{ ...FORM, key: 'next' }} state="open" send={() => true} />);
    expect(screen.getByRole('textbox', { name: 'Run name' })).toHaveValue('');
  });
});

describe('one press, one message', () => {
  const ready = () => fireEvent.click(screen.getByRole('radio', { name: 'Yes' }));

  it('sends once for two presses in one moment', () => {
    const { send } = draw(ROWS);
    ready();
    act(() => {
      sendButton().click();
      sendButton().click();
    });
    expect(send).toHaveBeenCalledTimes(1);
    expect(sendButton()).toBeDisabled();
  });

  it('can send again when the words were not taken', async () => {
    const send = vi.fn(async () => false);
    draw(ROWS, { send });
    ready();
    await act(async () => fireEvent.click(sendButton()));
    expect(sendButton()).toBeEnabled();
    await act(async () => fireEvent.click(sendButton()));
    expect(send).toHaveBeenCalledTimes(2);
  });

  it('can send again when sending itself failed', async () => {
    const lost = vi.fn();
    process.on('unhandledRejection', lost);
    const send = vi.fn(async () => Promise.reject(new Error('offline')));
    draw(ROWS, { send });
    ready();
    await act(async () => fireEvent.click(sendButton()));
    expect(sendButton()).toBeEnabled();
    await act(async () => void (await new Promise((done) => setTimeout(done, 20))));
    process.off('unhandledRejection', lost);
    expect(lost).not.toHaveBeenCalled();
  });
});

describe('the states of a block', () => {
  it('can be filled in while the reply is written, and sends once it ended', async () => {
    const { send, again } = draw(FORM, { state: 'soon' });
    const name = screen.getByRole('textbox', { name: 'Run name' });
    fireEvent.change(name, { target: { value: 'r12' } });
    expect(sendButton()).toBeDisabled();
    expect(screen.getByText('Ready when the reply ends')).toBeInTheDocument();
    fireEvent.keyDown(name, { key: 'Enter', metaKey: true });
    expect(send).not.toHaveBeenCalled();
    await again({ state: 'open' });
    expect(screen.getByRole('textbox', { name: 'Run name' })).toHaveValue('r12');
    expect(sendButton()).toBeEnabled();
    expect(screen.getByRole('status')).toHaveTextContent('Form: Figure 2');
  });

  it('says nothing for a question that was open when the chat was opened', () => {
    draw(FORM);
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });

  it('offers Skip while the agent waits, once', async () => {
    const skip = vi.fn(async () => {});
    const { send } = draw(FORM, { state: 'waiting', skip, draft: vi.fn() });
    expect(screen.queryByRole('button', { name: 'Edit in the composer' })).toBeNull();
    const pass = button('Skip');
    await act(async () => {
      pass.click();
      pass.click();
    });
    expect(skip).toHaveBeenCalledTimes(1);
    expect(send).not.toHaveBeenCalled();
  });

  it('holds what looks like a key while the agent waits, and the person decides', async () => {
    const key = `sk-ant-api03-${'aB3dE6gH9k'.repeat(9)}`;
    const ask = build('form', [{ name: 't', type: 'text', label: 'Note' }]);
    const first = draw(ask);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: key } });
    await act(async () => fireEvent.click(sendButton()));
    // An ordinary answer passes the composer, which asks there.
    expect(first.send).toHaveBeenCalledTimes(1);
    first.unmount();

    const { send } = draw(ask, { state: 'waiting' });
    fireEvent.change(screen.getByRole('textbox'), { target: { value: key } });
    fireEvent.click(sendButton());
    expect(send).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('This looks like a key for');
    await act(async () => fireEvent.click(button('Send anyway')));
    expect(send).toHaveBeenCalledTimes(1);
  });

  it('keeps its words when closed, says what there was to choose, and marks nothing', () => {
    const { container } = draw(SEVERAL, { state: 'closed' });
    expect(container).toHaveTextContent(/^Export as what\?CSV table, PDF figure, R script$/);
    expect(container.querySelector('input, button, [tabindex]')).toBeNull();
  });

  it('names the fields of a closed form, without what was behind More options', () => {
    const { container } = draw(FORM, { state: 'closed' });
    expect(container).toHaveTextContent(/^Figure 2Run name, Width$/);
  });

  it('says Skipped for one that was passed over', () => {
    const { container } = draw(SHORT, { state: 'closed', skipped: true });
    expect(container).toHaveTextContent(/^Which stage\?Skipped$/);
  });

  it('says who asks when it is another server, and names no button of ours by it', () => {
    draw({ ...FORM, server: 'GitHub' });
    expect(screen.getByText('Asked by the GitHub extension')).toBeInTheDocument();
    expect(sendButton()).toHaveAccessibleName('Send');
  });
});

describe('short answers', () => {
  it('sends the one that was pressed, after the guard', async () => {
    const { words } = draw(SHORT);
    expect(screen.queryByRole('button', { name: /^Send/ })).toBeNull();
    fireEvent.click(button('III'));
    expect(words()).toEqual([]);
    pastGuard();
    await act(async () => fireEvent.click(button('III')));
    expect(words()).toEqual(['III']);
  });

  it('are above the composer when the host has room for them, and work from there', async () => {
    const host = createAskHost(() => true);
    const { words, again } = draw(SHORT, { host, state: 'soon' });
    expect(host.current()).toBeUndefined();
    await again({ host, state: 'open' });
    await vi.waitFor(() => expect(host.current()?.options).toEqual(['II', 'III']));
    expect(screen.queryByRole('button')).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent(
      'Question: Which stage? Two answers above the message field.'
    );
    await act(async () => host.current()?.choose('II'));
    expect(words()).toEqual(['II']);
    await again({ host, state: 'closed' });
    await vi.waitFor(() => expect(host.current()).toBeUndefined());
  });

  it('dismisses a short question from the composer without choosing an answer', async () => {
    const host = createAskHost(() => true);
    const { words } = draw(SHORT, { host });
    await vi.waitFor(() => expect(host.current()).toBeDefined());
    await act(async () => host.current()?.skip?.());
    await vi.waitFor(() => expect(host.current()).toBeUndefined());
    expect(words()).toEqual([]);
    expect(screen.getByText('Which stage?')).toBeVisible();
  });

  it('are under the question when the composer is in use', async () => {
    const host = createAskHost(() => false);
    draw(SHORT, { host, state: 'waiting', skip: async () => {} });
    expect(await screen.findAllByRole('button')).toHaveLength(3);
    expect(host.place('ask')).toBe('transcript');
    expect(screen.getByRole('status')).toHaveTextContent('Two answers below it.');
  });

  describe('as a row of buttons', () => {
    const row = (props: Partial<Parameters<typeof AnswerChips>[0]> = {}) => {
      const choose = vi.fn();
      const leave = vi.fn();
      const ref = createRef<AnswerChipsHandle>();
      render(
        <AnswerChips
          ref={ref}
          options={['II', 'III', 'All']}
          choose={choose}
          leave={leave}
          {...props}
        />
      );
      pastGuard();
      act(() => ref.current?.focus());
      return { choose, leave, ref };
    };
    const key = (name: string) => fireEvent.keyDown(document.activeElement!, { key: name });

    it('is one Tab stop that the arrows move in', () => {
      const { ref } = row({ skip: () => {} });
      expect(button('II')).toHaveFocus();
      key('ArrowLeft');
      expect(button('Skip')).toHaveFocus();
      key('ArrowRight');
      key('ArrowRight');
      expect(button('III')).toHaveFocus();
      expect(screen.getAllByRole('button').filter(({ tabIndex }) => tabIndex === 0)).toEqual([
        button('III'),
      ]);
      key('End');
      expect(button('Skip')).toHaveFocus();
      key('Home');
      expect(button('II')).toHaveFocus();
      key('ArrowRight');
      (document.activeElement as HTMLElement).blur();
      act(() => ref.current?.focus());
      expect(button('III')).toHaveFocus();
    });

    it('takes a digit for the answer in that place, and nothing for one that is not there', () => {
      const { choose, leave } = row();
      key('3');
      expect(choose).toHaveBeenCalledWith('All');
      key('5');
      expect(choose).toHaveBeenCalledTimes(1);
      expect(leave).toHaveBeenCalledTimes(1);
    });

    it('takes the number row by its place, for a French keyboard, which types & there', () => {
      const { choose, leave } = row();
      const at = (name: string, code: string, shiftKey = false) =>
        fireEvent.keyDown(document.activeElement!, { key: name, code, shiftKey });
      at('é', 'Digit2');
      at('3', 'Digit3', true);
      expect(choose.mock.calls).toEqual([['III'], ['All']]);
      expect(leave).not.toHaveBeenCalled();
      // On a US keyboard these are marks to type.
      at('!', 'Digit1', true);
      expect(choose).toHaveBeenCalledTimes(2);
      expect(leave).toHaveBeenCalledTimes(1);
    });

    it('goes back to the field with Escape, Down or a letter', () => {
      const { leave, choose } = row();
      expect(key('Escape')).toBe(false);
      expect(key('ArrowDown')).toBe(false);
      // Not swallowed: the field the person returns to types it.
      expect(key('h')).toBe(true);
      expect(leave).toHaveBeenCalledTimes(3);
      fireEvent.keyDown(document.activeElement!, { key: 'c', metaKey: true });
      expect(leave).toHaveBeenCalledTimes(3);
      expect(choose).not.toHaveBeenCalled();
    });
  });
});

describe('a file', () => {
  const electron = window.electron;
  const ask = (folder: boolean) =>
    build('form', [{ name: 'f', type: 'file', label: 'Save to', folder, required: true }]);
  beforeEach(() => {
    window.electron = {
      ...electron,
      directoryChooser: vi.fn(async () => ({ canceled: false, filePaths: ['/data/placenta'] })),
      selectFileOrDirectory: vi.fn(async () => null),
    } as unknown as typeof window.electron;
  });
  afterEach(() => {
    window.electron = electron;
  });

  it('is chosen in the system dialog and shown whole, as words', async () => {
    const user = userEvent.setup();
    const { words } = draw(ask(true));
    await user.click(button('Choose a folder…'));
    expect(await screen.findByText('/data/placenta')).toBeInTheDocument();
    expect(button('Change…')).toBeInTheDocument();
    await user.click(sendButton());
    expect(words()).toEqual(['Save to: /data/placenta']);
  });

  it('stays as it was when the dialog was closed without a choice', async () => {
    const user = userEvent.setup();
    draw(ask(false));
    await user.click(button('Choose a file…'));
    expect(button('Choose a file…')).toBeInTheDocument();
    expect(sendButton()).toBeDisabled();
  });

  it('is typed in a served page, which has no such dialog', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const user = userEvent.setup();
    const { words } = draw(ask(true));
    await user.type(screen.getByRole('textbox', { name: 'Save to' }), '/data/x{Enter}');
    expect(words()).toEqual(['Save to: /data/x']);
  });
});

describe('a table', () => {
  const rows = Array.from({ length: 12 }, (_, i) => [`S${i + 1}`, i * 10, 'Puno']);
  const ask = (rest = {}) =>
    build('form', [
      {
        name: 't',
        type: 'table',
        label: 'Samples',
        columns: ['Sample', 'Reads', 'Site'],
        rows,
        ...rest,
      },
    ]);
  const table = () => within(screen.getByRole('table'));

  it('picks rows, a run with Shift, and says on Send how many', async () => {
    const { words } = draw(ask());
    fireEvent.click(table().getByRole('checkbox', { name: 'S2' }));
    expect(sendButton()).toHaveAccessibleName('Send 1 row');
    fireEvent.click(table().getByRole('checkbox', { name: 'S5' }), { shiftKey: true });
    expect(sendButton()).toHaveAccessibleName('Send 4 rows');
    await act(async () => fireEvent.click(sendButton()));
    expect(words()).toEqual(['Samples: S2, S3, S4, S5']);
  });

  it('says at once that an answer is too long to send, and what to do', () => {
    const many = Array.from({ length: 200 }, (_, i) => [`Sample ${i} ${'x'.repeat(40)}`, i, '']);
    draw(ask({ rows: many }));
    const all = screen.getAllByRole('checkbox')[0];
    fireEvent.click(all);
    expect(screen.getByText('Pick fewer rows.')).toBeInTheDocument();
    expect(sendButton()).toBeDisabled();
    fireEvent.click(all);
    expect(screen.queryByText('Pick fewer rows.')).toBeNull();
  });

  it('finds rows, and the box in the header picks those', async () => {
    const user = userEvent.setup();
    draw(ask());
    const find = screen.getByRole('searchbox');
    await user.type(find, 'S1');
    // S1, S10, S11 and S12.
    await user.click(screen.getByRole('checkbox', { name: 'Pick all rows found' }));
    expect(sendButton()).toHaveAccessibleName('Send 4 rows');
    await user.clear(find);
    await user.type(find, 'zzz');
    expect(screen.getByText('No row matches.')).toBeInTheDocument();
  });

  it('is fixed in its cells, and says only what changed', async () => {
    const user = userEvent.setup();
    const { words } = draw(ask({ rows: rows.slice(0, 3), edit: ['Site'] }));
    const cell = screen.getByRole('textbox', { name: 'Site for S2' });
    await user.clear(cell);
    await user.type(cell, 'Lima');
    await user.click(sendButton());
    expect(words()).toEqual(['S2, Site: Lima']);
  });
});

describe('the controls under a figure', () => {
  const fields = [
    { name: 'fc', label: 'Fold change', type: 'number', min: 0, max: 3, step: 0.5 },
    {
      name: 'p',
      label: 'P below',
      type: 'choice',
      options: [
        { label: 'Strict', value: 0.01 },
        { label: 'Usual', value: 0.05 },
      ],
      closed: true,
    },
    { name: 'names', label: 'Gene names', type: 'boolean' },
  ] as Parameters<typeof ControlsRow>[0]['fields'];

  function Live({ use, log }: { use?(): void; log: (name: string, value: unknown) => void }) {
    const [values, setValues] = useState<Record<string, unknown>>({ fc: 1, p: 0.05, names: true });
    return (
      <ControlsRow
        fields={fields}
        values={values}
        change={(name, value) => {
          log(name, value);
          setValues((was) => ({ ...was, [name]: value }));
        }}
        use={use}
      />
    );
  }

  it('moves the figure at once and sends nothing until asked to', async () => {
    const use = vi.fn();
    const log = vi.fn();
    render(<Live use={use} log={log} />);
    expect(screen.getByRole('group', { name: 'Figure controls' })).toBeInTheDocument();
    const send = screen.getByText('Use these values').closest('button')!;
    expect(send).toHaveAttribute('data-off');
    fireEvent.keyDown(screen.getByRole('slider', { name: 'Fold change' }), { key: 'ArrowRight' });
    fireEvent.click(screen.getByRole('radio', { name: 'Strict' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Gene names' }));
    // A chart reads numbers, not the words on the buttons.
    expect(log.mock.calls).toEqual([
      ['fc', 1.5],
      ['p', 0.01],
      ['names', false],
    ]);
    expect(use).not.toHaveBeenCalled();
    expect(send).not.toHaveAttribute('data-off');
    fireEvent.click(send);
    expect(use).toHaveBeenCalledTimes(1);
    expect(send).toHaveAttribute('data-off');
  });

  it('still moves the figure in a chat that is only read, with nothing to send', () => {
    const log = vi.fn();
    render(<Live log={log} />);
    fireEvent.keyDown(screen.getByRole('slider', { name: 'Fold change' }), { key: 'End' });
    expect(log).toHaveBeenCalledWith('fc', 3);
    expect(screen.queryByText('Use these values')).toBeNull();
  });
});
