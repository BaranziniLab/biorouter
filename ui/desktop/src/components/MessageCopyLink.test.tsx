import { createRef } from 'react';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest';

const mocks = vi.hoisted(() => ({ toastError: vi.fn() }));
vi.mock('../toasts', () => ({ toastError: mocks.toastError }));

import { AskBlock } from '../a2ui/ask/AskBlock';
import type { Ask } from '../a2ui/ask/types';
import MessageCopyLink from './MessageCopyLink';
import { transcriptCopy } from './transcript/copy';

/** No rich node, so the component takes the plain-text path. */
const noContent = { current: null };

/**
 * ⚠ **Call this AFTER `userEvent.setup()`.** `setup()` installs a clipboard stub
 * of its own, so a stub written first is replaced by one whose `writeText`
 * resolves — and every failure test quietly measures a success.
 */
function stubClipboard(writeText: () => Promise<void>) {
  // `Object.assign` works once and then trips over the prototype getter, which
  // makes the second test in the file fail for a reason that has nothing to do
  // with what it is testing.
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText: vi.fn(writeText), write: vi.fn() },
    configurable: true,
    writable: true,
  });
}

beforeEach(() => {
  mocks.toastError.mockClear();
  // The app's own logging stays quiet; these paths log on purpose.
  vi.spyOn(console, 'error').mockImplementation(() => {});
});

afterEach(() => {
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, 'execCommand');
});

/**
 * The reported defect: when both clipboard writes fail, the outer catch logged
 * `'Failed to copy text: '`, the inner catch logged `'Failed to copy text
 * (fallback): '`, and that was the end of it. `markCopied()` was never reached,
 * so the button went on saying "Copy" — the user's only way to learn nothing had
 * been copied was to paste somewhere and find out.
 */
describe('MessageCopyLink', () => {
  it('says so when the clipboard refuses', async () => {
    const user = userEvent.setup();
    stubClipboard(() => Promise.reject(new Error('denied')));
    render(<MessageCopyLink text="hello" contentRef={noContent} />);

    await user.click(screen.getByRole('button', { name: transcriptCopy.message.copyMessage }));

    await waitFor(() =>
      expect(screen.getByRole('button')).toHaveAccessibleName(transcriptCopy.message.copyFailed)
    );
    expect(mocks.toastError).toHaveBeenCalledTimes(1);
    expect(mocks.toastError.mock.calls[0][0]).toMatchObject({ title: 'Copy failed' });
    // Icon only: the words are the name and the tooltip, never the button's text.
    expect(screen.getByRole('button').textContent?.trim()).toBe('');
  });

  it('copies through the document before it gives up', async () => {
    // Both clipboard writes refused is what every Copy met in 1.90.4-1.91.2,
    // whose permission handler refused `clipboard-sanitized-write`. The shared
    // path (utils/clipboard.ts) retries and then copies through the document's
    // own selection, which that handler never sees.
    const user = userEvent.setup();
    stubClipboard(() => Promise.reject(new Error('denied')));
    const execCommand = vi.fn((command: string) => command === 'copy');
    Object.defineProperty(document, 'execCommand', { value: execCommand, configurable: true });
    render(<MessageCopyLink text="hello" contentRef={noContent} />);

    await user.click(screen.getByRole('button', { name: transcriptCopy.message.copyMessage }));

    await waitFor(() =>
      expect(screen.getByRole('button')).toHaveAccessibleName(transcriptCopy.message.copied)
    );
    expect(execCommand).toHaveBeenCalledWith('copy');
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it('leaves the success path alone', async () => {
    const user = userEvent.setup();
    stubClipboard(() => Promise.resolve());
    render(<MessageCopyLink text="hello" contentRef={noContent} />);

    await user.click(screen.getByRole('button', { name: transcriptCopy.message.copyMessage }));

    await waitFor(() =>
      expect(screen.getByRole('button')).toHaveAccessibleName(transcriptCopy.message.copied)
    );
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it('copies rendered answer text without protocol data or local form values', async () => {
    const user = userEvent.setup();
    stubClipboard(() => Promise.resolve());
    const contentRef = { current: document.createElement('div') };
    const view = document.createElement('div');
    view.className = 'br-a2ui';
    const label = document.createElement('p');
    label.textContent = 'Three observations.';
    const preview = document.createElement('dl');
    preview.className = 'br-a2ui-context';
    preview.textContent = 'Personal notes';
    const control = document.createElement('textarea');
    control.textContent = 'Unsent entry';
    const editor = document.createElement('div');
    editor.dataset.a2uiEditor = '';
    editor.textContent = 'Review your question';
    editor.append(control);
    view.append(label, preview, editor);
    contentRef.current.append(view);
    render(<MessageCopyLink text="Hidden protocol" renderedAnswer contentRef={contentRef} />);
    await user.click(screen.getByRole('button', { name: transcriptCopy.message.copyMessage }));
    await waitFor(() =>
      expect(navigator.clipboard.writeText).toHaveBeenCalledWith('Three observations.')
    );
  });

  it('copies a question that is still open as its words and choices, without its controls', async () => {
    const user = userEvent.setup();
    stubClipboard(() => Promise.resolve());
    const contentRef = createRef<HTMLDivElement>();
    const stage = { name: 'q', type: 'choice', label: 'Which stage?', required: true } as const;
    const ask: Ask = {
      key: 'ask',
      kind: 'question',
      fields: [{ ...stage, many: true, options: [{ label: 'Stage II' }, { label: 'Stage III' }] }],
    };
    render(
      <>
        <div ref={contentRef}>
          <p>Two groups fit.</p>
          <div className="br-a2ui">
            <AskBlock ask={ask} state="open" send={() => true} />
          </div>
        </div>
        <MessageCopyLink text="Hidden protocol" renderedAnswer contentRef={contentRef} />
      </>
    );
    await user.click(screen.getByRole('checkbox', { name: 'Stage II' }));
    await user.click(screen.getByRole('button', { name: transcriptCopy.message.copyMessage }));
    await waitFor(() => expect(navigator.clipboard.writeText).toHaveBeenCalled());
    const [copied] = vi.mocked(navigator.clipboard.writeText).mock.calls[0];
    expect(copied.split(/\n+/)).toEqual(['Two groups fit.', 'Which stage?', 'Stage II, Stage III']);
    // Copying reads the page. The question and what was picked stay.
    expect(screen.getByRole('checkbox', { name: 'Stage II' })).toBeChecked();
  });

  it('still counts a successful fallback as a copy', async () => {
    // The rich write is what fails here — jsdom has no `ClipboardItem`, which is
    // the same shape of failure as a browser refusing the `text/html` flavour —
    // and the plain-text retry succeeds.
    const user = userEvent.setup();
    stubClipboard(() => Promise.resolve());
    const contentRef = { current: document.createElement('div') };
    contentRef.current.textContent = 'hello';
    render(<MessageCopyLink text="hello" contentRef={contentRef} />);

    await user.click(screen.getByRole('button', { name: transcriptCopy.message.copyMessage }));

    await waitFor(() =>
      expect(screen.getByRole('button')).toHaveAccessibleName(transcriptCopy.message.copied)
    );
    expect(mocks.toastError).not.toHaveBeenCalled();
  });
});
