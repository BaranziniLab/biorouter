import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { askAboutFigure, useAnswerDraft } from '../../a2ui/composerDraft';
import { resetFigureLooksForTests, useQuickLooks } from '../../a2ui/figureLooks';
import { MENU_KEYS } from '../../shortcuts/menuKeys';
import { toastError } from '../../toasts';
import { AppTooltipProvider } from '../ui/Tooltip';
import { ArtifactActions, FigureChips, type ArtifactActionsProps } from './ArtifactActions';
import { QUICK_LOOKS } from './quickLooks';

vi.mock('../../toasts', () => ({ toastError: vi.fn(), toastWarning: vi.fn() }));

const ALL = { can: ['table', 'copy', 'svg', 'png'], shows: 'plot', zoomed: false } as const;
const state = (more: object = {}) => ({ ...ALL, can: [...ALL.can], ...more }) as never;
const yes = vi.fn(async () => true);
// The row takes no pointer until it is shown, which a real browser decides (the browser test asks).

function row(props: Partial<ArtifactActionsProps> = {}, width = 700) {
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(width);
  return render(
    <AppTooltipProvider>
      <figure data-figure-block="">
        <ArtifactActions title="Yield" copyKind="picture" copy={yes} {...props} />
      </figure>
    </AppTooltipProvider>
  );
}
const names = () =>
  within(screen.getByRole('toolbar', { name: 'Figure actions' }))
    .getAllByRole('button')
    .map((button) => button.getAttribute('aria-label') ?? button.textContent);
/** Each item as its words and the letter that runs it. */
const items = () =>
  screen.getAllByRole('menuitem').map((item) => {
    const letter = item.querySelector('[data-slot="menu-key"]')?.textContent ?? '';
    return [item.textContent!.replace(new RegExp(`${letter}$`), '').trim(), letter];
  });

beforeEach(() => {
  yes.mockClear();
  vi.mocked(toastError).mockClear();
});
afterEach(() => vi.restoreAllMocks());

describe('the actions of a figure', () => {
  it('are Ask, Copy, Open and a menu, and only what this figure can do', () => {
    const { unmount } = row({
      onAsk: vi.fn(),
      onOpen: vi.fn(),
      state: state(),
      do: vi.fn(),
      copyData: yes,
      save: yes,
    });
    expect(names()).toEqual(['Ask about it', 'Copy picture', 'Open in the side panel', 'More']);
    unmount();
    // A saved chat asks nothing; a figure that can do no more has no menu.
    const second = row({ onOpen: vi.fn(), copyKind: 'text' });
    expect(names()).toEqual(['Copy', 'Open in the side panel']);
    second.unmount();
    row({});
    expect(names()).toEqual(['Copy picture']);
  });

  it('puts the rest in the menu, each with the letter the app gives that action', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    const act_ = vi.fn();
    const copyData = vi.fn(async () => true);
    const save = vi.fn(async () => true);
    row({ state: state(), do: act_, copyData, save });
    const more = screen.getByRole('button', { name: 'More' });
    await user.click(more);
    expect(items()).toEqual([
      ['Show data', MENU_KEYS.details],
      ['Copy data', ''],
      ['Save as SVG', ''],
      ['Save as PNG', MENU_KEYS.save],
    ]);
    await user.click(screen.getByRole('menuitem', { name: /^Show data/ }));
    expect(act_).toHaveBeenCalledExactlyOnceWith('table');
    await user.click(more);
    await user.click(screen.getByRole('menuitem', { name: 'Copy data' }));
    expect(copyData).toHaveBeenCalledOnce();
    await user.click(more);
    await user.click(screen.getByRole('menuitem', { name: 'Save as SVG' }));
    expect(save).toHaveBeenLastCalledWith('svg');
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Saved'));
    await user.click(more);
    await user.keyboard(MENU_KEYS.save);
    expect(save).toHaveBeenLastCalledWith('png');
  });

  it('calls a diagram what it is made from', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    row({ state: state({ can: ['source', 'copy'] }), do: vi.fn(), copyData: yes });
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(items().map(([words]) => words)).toEqual(['Show source', 'Copy source']);
  });

  it('is one menu on a narrow figure, with the three first', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    const onAsk = vi.fn();
    const onOpen = vi.fn();
    row({ onAsk, onOpen, state: state({ can: ['png'] }), save: yes }, 360);
    expect(names()).toEqual(['More']);
    expect(screen.getByRole('toolbar')).toHaveAttribute('data-compact', 'true');
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(items()).toEqual([
      ['Ask about it', MENU_KEYS.ask],
      ['Copy picture', MENU_KEYS.copy],
      ['Open in the side panel', MENU_KEYS.open],
      ['Save as PNG', MENU_KEYS.save],
    ]);
    await user.keyboard(MENU_KEYS.ask);
    expect(onAsk).toHaveBeenCalledOnce();
    // The composer has the focus now, and the closing menu must not take it back.
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    expect(screen.getByRole('button', { name: 'More' })).not.toHaveFocus();
  });

  it('says how to undo what was changed in the figure', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    const act_ = vi.fn();
    const { unmount } = row({ state: state({ shows: 'table', zoomed: true }), do: act_ });
    expect(names()[0]).toBe('Show plot');
    expect(screen.getByRole('toolbar')).toHaveAttribute('data-changed');
    await user.click(screen.getByRole('button', { name: 'Show plot' }));
    expect(act_).toHaveBeenLastCalledWith('plot');
    unmount();
    row({ state: state({ zoomed: true }), do: act_ });
    await user.click(screen.getByRole('button', { name: 'Reset zoom' }));
    expect(act_).toHaveBeenLastCalledWith('reset');
  });

  it('is one Tab stop, and the arrows go along it', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    row({ onAsk: vi.fn(), onOpen: vi.fn(), state: state(), do: vi.fn() });
    await user.tab();
    expect(screen.getByRole('button', { name: 'Ask about it' })).toHaveFocus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getByRole('button', { name: 'Copy picture' })).toHaveFocus();
    await user.keyboard('{End}');
    expect(screen.getByRole('button', { name: 'More' })).toHaveFocus();
    await user.keyboard('{Home}{ArrowLeft}');
    expect(screen.getByRole('button', { name: 'Ask about it' })).toHaveFocus();
    await user.tab();
    expect(document.body).toHaveFocus();
  });

  it('says Copied only when it was, and says so when it was not', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    const copy = vi.fn(async () => false);
    const { rerender } = row({ copy });
    const button = () => screen.getByRole('button', { name: 'Copy picture' });
    await user.click(button());
    await waitFor(() =>
      expect(toastError).toHaveBeenCalledExactlyOnceWith({ title: 'Could not copy', msg: 'Yield' })
    );
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
    vi.useFakeTimers();
    rerender(
      <AppTooltipProvider>
        <figure data-figure-block="">
          <ArtifactActions title="Yield" copyKind="picture" copy={yes} />
        </figure>
      </AppTooltipProvider>
    );
    fireEvent.click(button());
    await act(async () => {});
    expect(screen.getByRole('status')).toHaveTextContent('Copied');
    act(() => void vi.advanceTimersByTime(1300));
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
    vi.useRealTimers();
  });

  it('closes its menu when the focus goes into a page', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 });
    row({ state: state(), do: vi.fn() });
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(screen.getByRole('menu')).toBeInTheDocument();
    fireEvent(window, new Event('blur'));
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  });
});

describe('the chips above the composer', () => {
  const FIGURE = { id: 'figure-1', key: 'fig:dose', title: 'Dose by arm' };
  beforeEach(resetFigureLooksForTests);
  function Composer({ looks = QUICK_LOOKS, session = 'chat', table = false }) {
    const [draft, setDraft] = useState('');
    const { editor, prompt } = useAnswerDraft('chat', undefined, true);
    editor.current = {
      sessionId: 'chat',
      append: (text) => (setDraft((held) => (held ? `${held}\n\n${text}` : text)), true),
      canSubmitAlone: () => false,
      requestSubmit: () => false,
    };
    return (
      <>
        <button onClick={() => askAboutFigure(prompt!, { ...FIGURE, looks, table })}>Ask</button>
        <FigureChips sessionId={session} draft={draft} onDraft={setDraft} />
        <textarea aria-label="Message" value={draft} onChange={(e) => setDraft(e.target.value)} />
        <output>{useQuickLooks(FIGURE.id).join(' ')}</output>
      </>
    );
  }
  const chips = () =>
    within(screen.getByRole('group', { name: 'About Dose by arm' }))
      .getAllByRole('button')
      .map((chip) => chip.textContent);

  it('write one question, and draw the figure another way in its place', async () => {
    const user = userEvent.setup();
    render(<Composer />);
    expect(screen.queryByRole('group')).toBeNull();
    const field = screen.getByRole('textbox', { name: 'Message' });
    await user.type(field, 'First.');
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    expect(field).toHaveValue('First.\n\nAbout “Dose by arm”: ');
    expect(chips()).toEqual(['Explain it', 'Larger text', 'Fewer labels', 'Other colors']);
    await user.click(screen.getByRole('button', { name: 'Explain it' }));
    expect(field).toHaveValue(
      'First.\n\nAbout “Dose by arm”: Explain what this figure shows and how to read it.'
    );
    expect(chips()).toEqual(['Larger text', 'Fewer labels', 'Other colors']);

    const larger = screen.getByRole('button', { name: 'Larger text' });
    await user.click(larger);
    await user.click(screen.getByRole('button', { name: 'Other colors' }));
    expect(larger).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('status')).toHaveTextContent('larger other');
    await user.click(larger);
    expect(screen.getByRole('status')).toHaveTextContent(/^other$/);

    // The person wrote about something else: the chips go with the words.
    await user.clear(field);
    expect(screen.queryByRole('group')).toBeNull();
  });

  it('offer what is most often asked of a table, each in a sentence of its own', async () => {
    const user = userEvent.setup();
    render(<Composer looks={[]} table />);
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    expect(chips()).toEqual(['As a chart', 'Summarize it', 'Explain it']);
    await user.click(screen.getByRole('button', { name: 'As a chart' }));
    const field = screen.getByRole('textbox', { name: 'Message' });
    expect(field).toHaveValue(
      'About “Dose by arm”: Draw this table as the chart that shows it best.'
    );
    expect(chips()).toEqual(['Summarize it', 'Explain it']);
  });

  it('offer no other look of a page that has none, and nothing in another chat', async () => {
    const user = userEvent.setup();
    const { unmount } = render(<Composer looks={[]} />);
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    expect(chips()).toEqual(['Explain it']);
    unmount();
    // A choice that changes nothing in this figure is not offered.
    const some = render(<Composer looks={['larger', 'other']} />);
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    expect(chips()).toEqual(['Explain it', 'Larger text', 'Other colors']);
    some.unmount();
    render(<Composer session="other" />);
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    expect(screen.queryByRole('group')).toBeNull();
  });
});
