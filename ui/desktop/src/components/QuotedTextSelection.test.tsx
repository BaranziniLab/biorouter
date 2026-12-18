import { useRef } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  QuotedTextSelection,
  attachSelectedText,
  useTextSelection,
  type SelectionSnapshot,
} from './QuotedTextSelection';
import { pictureMark } from '../utils/pictureMark';
import { onQuotedText } from '../utils/quotedText';
import { menuKeys } from '../test/menuKeys';

function Fixture({
  text,
  sourceKey = 'response',
  readOnly = false,
  onAsk,
}: {
  text: string;
  sourceKey?: string;
  readOnly?: boolean;
  onAsk?: (selection: SelectionSnapshot) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const selection = useTextSelection(ref, sourceKey);
  return (
    <QuotedTextSelection
      source={{ sessionId: 'selection-test', title: sourceKey }}
      selection={selection}
      readOnly={readOnly}
      onAsk={onAsk}
    >
      <section>
        {text ? (
          <div ref={ref} data-testid="source">
            {text}
          </div>
        ) : null}
      </section>
    </QuotedTextSelection>
  );
}

function selectText() {
  const range = document.createRange();
  range.selectNodeContents(screen.getByTestId('source'));
  const selection = document.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
  fireEvent(document, new Event('selectionchange'));
}

describe('response selection menu', () => {
  it('subscribes before streamed text mounts and keeps Copy alongside quote actions', async () => {
    const receive = vi.fn();
    const off = onQuotedText('selection-test', receive);
    const { rerender } = render(<Fixture text="" />);
    rerender(<Fixture text={'Exact "text"\nsecond line'} />);
    act(selectText);
    fireEvent.contextMenu(screen.getByTestId('source'));
    expect(await screen.findByRole('menuitem', { name: 'Copy' })).toBeInTheDocument();
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Ask about it', 'A'],
      ['Copy', 'C'],
    ]);
    rerender(<Fixture text="A later streamed token" />);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Ask about it' }));
    expect(receive).toHaveBeenCalledWith({
      source: { sessionId: 'selection-test', title: 'response' },
      text: 'Exact "text"\nsecond line',
    });
    off();
  });
  it('delegates a frozen selection to the originating picker without a second attachment', async () => {
    const receive = vi.fn();
    const onAsk = vi.fn();
    const off = onQuotedText('selection-test', receive);
    try {
      render(<Fixture text="File excerpt" onAsk={onAsk} />);
      act(selectText);
      fireEvent.contextMenu(screen.getByTestId('source'));
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
      expect(onAsk).toHaveBeenCalledExactlyOnceWith({ text: 'File excerpt', sort: undefined });
      expect(receive).not.toHaveBeenCalled();
    } finally {
      off();
    }
  });
  it('retains Copy alone on a read-only transcript', async () => {
    const copySelectedText = vi.fn(async () => {});
    vi.stubGlobal('electron', { copySelectedText });
    try {
      render(<Fixture text="Visible text" readOnly />);
      act(selectText);
      fireEvent.contextMenu(screen.getByTestId('source'));
      const copy = await screen.findByRole('menuitem', { name: 'Copy' });
      expect(screen.getAllByRole('menuitem')).toHaveLength(1);
      fireEvent.click(copy);
      expect(copySelectedText).toHaveBeenCalledWith('Visible text');
    } finally {
      vi.unstubAllGlobals();
    }
  });
  it('takes a triple click on its last line, and no text past it', async () => {
    const copySelectedText = vi.fn(async () => {});
    vi.stubGlobal('electron', { copySelectedText });
    try {
      render(
        <>
          <Fixture text="The last line" />
          <p>The next thing on the page</p>
        </>
      );
      const source = screen.getByTestId('source');
      const next = screen.getByText('The next thing on the page');
      const extend = (node: Node, offset: number) =>
        act(() => {
          document.getSelection()!.setBaseAndExtent(source.firstChild!, 0, node, offset);
          fireEvent(document, new Event('selectionchange'));
        });
      extend(next.firstChild!, 3);
      expect(fireEvent.contextMenu(source)).toBe(false);
      expect(screen.queryByRole('menuitem')).not.toBeInTheDocument();
      // Where Chromium ends a triple click: the start of the block after it.
      extend(next, 0);
      expect(fireEvent.contextMenu(source)).toBe(false);
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Copy' }));
      expect(copySelectedText).toHaveBeenCalledExactlyOnceWith('The last line');
    } finally {
      vi.unstubAllGlobals();
    }
  });
  it('disables a frozen selection after changing source with the menu open', async () => {
    const { rerender } = render(<Fixture text="Old" />);
    act(selectText);
    fireEvent.contextMenu(screen.getByTestId('source'));
    const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
    rerender(<Fixture text="New" sourceKey="next" />);
    expect(ask).toHaveAttribute('aria-disabled', 'true');
  });
  it('reads what is selected on the page at the click, not what the source before it had', async () => {
    const receive = vi.fn();
    const off = onQuotedText('selection-test', receive);
    const { rerender } = render(<Fixture text="Old text" />);
    act(selectText);
    rerender(<Fixture text="New text" sourceKey="new" />);
    document.getSelection()!.removeAllRanges();
    expect(fireEvent.contextMenu(screen.getByTestId('source'))).toBe(false);
    expect(screen.queryByRole('menuitem')).not.toBeInTheDocument();
    act(selectText);
    fireEvent.contextMenu(screen.getByTestId('source'));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    expect(receive).toHaveBeenCalledExactlyOnceWith({
      source: { sessionId: 'selection-test', title: 'new' },
      text: 'New text',
    });
    off();
  });
});

describe('a picture in a document', () => {
  function Document({ readOnly = false }: { readOnly?: boolean }) {
    const ref = useRef<HTMLDivElement>(null);
    const selection = useTextSelection(ref, 'report');
    return (
      <QuotedTextSelection
        source={{ sessionId: 'selection-test', title: 'report.md' }}
        selection={selection}
        readOnly={readOnly}
      >
        <div ref={ref} data-testid="source">
          <button type="button" aria-label="Open volcano plot">
            <img alt="Volcano plot" {...pictureMark({ path: '/work/volcano.png' })} />
          </button>
          <img alt="" data-testid="icon" />
        </div>
      </QuotedTextSelection>
    );
  }

  it('is asked about or copied as a picture, and an icon is not one', async () => {
    const copyImageFile = vi.fn(async () => true);
    vi.stubGlobal('electron', { copyImageFile });
    try {
      const { rerender } = render(<Document />);
      expect(fireEvent.contextMenu(screen.getByTestId('icon'))).toBe(false);
      expect(screen.queryByRole('menu')).not.toBeInTheDocument();
      // On the button that opens it, which the picture fills.
      fireEvent.contextMenu(screen.getByRole('button', { name: 'Open volcano plot' }));
      await screen.findByRole('menu');
      expect(menuKeys(screen.getByRole('menu'))).toEqual([
        ['Ask about it', 'A'],
        ['Copy', 'C'],
      ]);
      fireEvent.click(screen.getByRole('menuitem', { name: 'Copy' }));
      expect(copyImageFile).toHaveBeenCalledExactlyOnceWith('/work/volcano.png');
      rerender(<Document readOnly />);
      fireEvent.contextMenu(screen.getByAltText('Volcano plot'));
      await screen.findByRole('menu');
      expect(menuKeys(screen.getByRole('menu'))).toEqual([['Copy', 'C']]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('a quote from a PDF', () => {
  const source = {
    sessionId: 'pdf-selection',
    title: 'report.pdf',
    locator: '/work/report.pdf',
    revision: 'v1',
  };

  function Pages({
    paged = true,
    onAsk,
  }: {
    paged?: boolean;
    onAsk?: (selection: SelectionSnapshot) => void;
  }) {
    const ref = useRef<HTMLDivElement>(null);
    const selection = useTextSelection(ref, 'report');
    return (
      <QuotedTextSelection source={source} selection={selection} sourceKey="report" onAsk={onAsk}>
        <div ref={ref} data-testid="body">
          <button type="button" onClick={() => attachSelectedText(source, selection)}>
            Ask from toolbar
          </button>
          {['one', 'two'].map((word, index) => (
            <figure key={word} data-pdf-page={paged ? index + 3 : undefined}>
              <div className="textLayer">
                <span>{word}</span>
              </div>
            </figure>
          ))}
        </div>
      </QuotedTextSelection>
    );
  }

  const select = (from: string, to: string) =>
    act(() => {
      const end = screen.getByText(to).firstChild!;
      document
        .getSelection()!
        .setBaseAndExtent(screen.getByText(from).firstChild!, 0, end, end.textContent!.length);
      fireEvent(document, new Event('selectionchange'));
    });
  const chooseAsk = async () => {
    fireEvent.contextMenu(screen.getByTestId('body'));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
  };

  it.each([
    ['one', 'one', '/work/report.pdf, page 3'],
    ['one', 'two', '/work/report.pdf, pages 3 to 4'],
  ])('reaches the composer with its page (%s to %s)', async (from, to, locator) => {
    const receive = vi.fn();
    const off = onQuotedText(source.sessionId, receive);
    try {
      render(<Pages />);
      select(from, to);
      await chooseAsk();
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        source: { ...source, locator },
        text: expect.stringContaining(from),
      });
      fireEvent.click(screen.getByRole('button', { name: 'Ask from toolbar' }));
      expect(receive).toHaveBeenLastCalledWith({
        source: { ...source, locator },
        text: expect.stringContaining(from),
      });
    } finally {
      off();
    }
  });

  it('keeps the page of the frozen selection when the pages scroll away under an open menu', async () => {
    const receive = vi.fn();
    const off = onQuotedText(source.sessionId, receive);
    try {
      render(<Pages />);
      select('two', 'two');
      fireEvent.contextMenu(screen.getByTestId('body'));
      const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
      act(() => {
        document.getSelection()!.removeAllRanges();
        fireEvent(document, new Event('selectionchange'));
      });
      expect(ask).not.toHaveAttribute('aria-disabled');
      fireEvent.click(ask);
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        source: { ...source, locator: '/work/report.pdf, page 4' },
        text: 'two',
      });
    } finally {
      off();
    }
  });

  it('hands the page to a picker that attaches the quote itself', async () => {
    const onAsk = vi.fn();
    render(<Pages onAsk={onAsk} />);
    select('one', 'two');
    await chooseAsk();
    expect(onAsk).toHaveBeenCalledExactlyOnceWith({
      text: expect.stringContaining('two'),
      sort: undefined,
      page: ', pages 3 to 4',
    });
  });

  it('leaves the locator of any other file as it is', async () => {
    const receive = vi.fn();
    const off = onQuotedText(source.sessionId, receive);
    try {
      render(<Pages paged={false} />);
      select('one', 'two');
      await chooseAsk();
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        source,
        text: expect.stringContaining('one'),
      });
    } finally {
      off();
    }
  });
});

const reportSource = {
  sessionId: 'html-selection',
  title: 'Local chart',
  locator: '/project/report.html',
  revision: 'v2',
};

function Report({ readOnly = false, version = 1 }: { readOnly?: boolean; version?: number }) {
  const ref = useRef<HTMLDivElement>(null);
  const selection = useTextSelection(ref, 'report');
  return (
    <QuotedTextSelection
      source={reportSource}
      sourceKey="report"
      selection={selection}
      readOnly={readOnly}
    >
      <div ref={ref} data-preview-open="true">
        <button
          type="button"
          disabled={!selection.text}
          onClick={() => attachSelectedText(reportSource, selection, ref.current ?? undefined)}
        >
          Ask from toolbar
        </button>
        <div data-preview-layer="current">
          <div data-preview-zoom="125">
            <iframe
              key={version}
              title="Chart"
              sandbox="allow-scripts allow-downloads"
              name="biorouter-artifact-preview"
              data-loaded="false"
              data-preview-gesture="0123456789abcdef0123456789abcdef"
              onLoad={(event) => {
                event.currentTarget.dataset.loaded = 'true';
              }}
              srcDoc="<p>Chart</p>"
            />
          </div>
        </div>
      </div>
    </QuotedTextSelection>
  );
}

async function focusReport() {
  const frame = screen.getByTitle('Chart') as HTMLIFrameElement;
  await waitFor(() => expect(frame).toHaveAttribute('data-loaded', 'true'));
  Object.defineProperties(frame, { clientWidth: { value: 200 }, clientHeight: { value: 100 } });
  vi.spyOn(frame, 'getBoundingClientRect').mockReturnValue(new DOMRect(20, 30, 250, 125));
  frame.focus();
  return frame;
}

function reportSelection(
  frame: HTMLIFrameElement,
  text: string,
  menu?: { x: number; y: number },
  withProof = true
) {
  fireEvent(
    window,
    new MessageEvent('message', {
      source: frame.contentWindow,
      origin: 'null',
      data: {
        type: 'biorouter-preview-text-selection',
        text,
        length: text.length,
        menu,
        ...(withProof ? { gesture: frame.dataset.previewGesture } : {}),
        zoom: 999,
        title: 'Forged label',
        action: 'send',
      },
    })
  );
}

describe('legacy HTML preview host menu', () => {
  it.each(['a host selectionchange', 'an empty frame report'])(
    'preserves the first preview menu when %s clears selection in the same batch',
    async (reset) => {
      const receive = vi.fn();
      const off = onQuotedText(reportSource.sessionId, receive);
      const copySelectedText = vi.fn();
      vi.stubGlobal('electron', { copySelectedText });
      try {
        render(<Report />);
        const frame = await focusReport();
        const text = 'South · Day 3 · 21 seats';
        const toolbarAsk = screen.getByRole('button', { name: 'Ask from toolbar' });
        expect(toolbarAsk).toBeDisabled();
        act(() => {
          reportSelection(frame, text, { x: 40, y: 16 });
          if (reset === 'host selectionchange')
            document.dispatchEvent(new Event('selectionchange'));
          else reportSelection(frame, '');
        });

        const menu = screen.getByRole('menu');
        expect(menu.querySelector('blockquote')?.textContent).toBe(text);
        expect(receive).not.toHaveBeenCalled();
        expect(copySelectedText).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole('menuitem', { name: 'Copy' }));
        expect(copySelectedText).toHaveBeenCalledExactlyOnceWith(text);
        expect(receive).not.toHaveBeenCalled();
        expect(toolbarAsk).toBeDisabled();
        expect(screen.queryByRole('menu')).not.toBeInTheDocument();
      } finally {
        off();
        vi.unstubAllGlobals();
      }
    }
  );

  it('invalidates the ordinary preview selection before toolbar Ask while replacement srcdoc loads', async () => {
    const receive = vi.fn();
    const off = onQuotedText(reportSource.sessionId, receive);
    try {
      render(<Report />);
      const frame = await focusReport();
      const ask = screen.getByRole('button', { name: 'Ask from toolbar' });
      reportSelection(frame, 'Old document');
      expect(ask).toBeEnabled();
      frame.dataset.previewGesture = 'b'.repeat(32);
      frame.srcdoc = '<p>New document</p>';
      fireEvent.click(ask);
      expect(receive).not.toHaveBeenCalled();
      fireEvent.load(frame);
      reportSelection(frame, 'New document');
      fireEvent.click(ask);
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        source: { ...reportSource, title: 'Local chart · Zoom 125%' },
        text: 'New document',
      });
    } finally {
      off();
    }
  });

  it('rejects a forged menu report on left click even while focused and activated', async () => {
    render(<Report />);
    const frame = await focusReport();
    const previous = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    try {
      Object.defineProperty(navigator, 'userActivation', {
        configurable: true,
        value: { isActive: true },
      });
      fireEvent.click(frame, { button: 0 });
      reportSelection(frame, 'Unverified passive text');
      reportSelection(frame, 'Forged left click', { x: 40, y: 16 }, false);
      expect(screen.queryByRole('menu')).not.toBeInTheDocument();
      fireEvent.contextMenu(frame.closest('[data-preview-open]')!);
      const menu = await screen.findByRole('menu');
      expect(menu.querySelector('blockquote')?.textContent).toBe('Unverified passive text');
      expect(menu).not.toHaveTextContent('Forged left click');
    } finally {
      if (previous) Object.defineProperty(navigator, 'userActivation', previous);
      else Reflect.deleteProperty(navigator, 'userActivation');
    }
  });

  it('asks only on explicit selection of the host action at the zoomed point', async () => {
    const receive = vi.fn();
    const off = onQuotedText(reportSource.sessionId, receive);
    const copySelectedText = vi.fn();
    vi.stubGlobal('electron', { copySelectedText });
    try {
      render(<Report />);
      const frame = await focusReport();
      const point = vi.fn();
      frame.closest('[data-preview-open]')!.addEventListener('contextmenu', point);
      reportSelection(frame, 'Passive text');
      expect(screen.queryByRole('menu')).not.toBeInTheDocument();
      const text = '  Actual point\nβ: 4.20  ';
      reportSelection(frame, text, { x: 40, y: 16 });
      const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
      expect(point).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({ clientX: 70, clientY: 50 })
      );
      expect(menuKeys(screen.getByRole('menu'))).toEqual([
        ['Ask about it', 'A'],
        ['Copy', 'C'],
      ]);
      expect(screen.getByText('From preview')).toBeVisible();
      const shown = screen.getByRole('menu').querySelector('blockquote');
      expect(shown?.textContent).toBe(text);
      reportSelection(frame, 'Different text', { x: 45, y: 25 });
      reportSelection(frame, '');
      expect(shown?.textContent).toBe(text);
      expect(receive).not.toHaveBeenCalled();
      expect(copySelectedText).not.toHaveBeenCalled();
      fireEvent.click(ask);
      expect(receive).toHaveBeenCalledExactlyOnceWith({
        source: { ...reportSource, title: 'Local chart · Zoom 125%' },
        text,
      });
      expect(copySelectedText).not.toHaveBeenCalled();
      expect(point).toHaveBeenCalledTimes(1);
    } finally {
      off();
      vi.unstubAllGlobals();
    }
  });

  it('keeps read-only Copy literal and requires an explicit host action', async () => {
    const copySelectedText = vi.fn();
    vi.stubGlobal('electron', { copySelectedText });
    try {
      render(<Report readOnly />);
      const frame = await focusReport();
      const text = '  raw <tag>\nΔ  ' + 'x'.repeat(12000);
      reportSelection(frame, text, { x: 10, y: 10 });
      const copy = await screen.findByRole('menuitem', { name: 'Copy' });
      const shown = screen.getByRole('menu').querySelector('blockquote');
      expect(shown?.textContent).toBe(text);
      expect(shown?.childElementCount).toBe(0);
      expect(shown).toHaveClass(
        'overflow-y-auto',
        'whitespace-pre-wrap',
        '[overflow-wrap:anywhere]'
      );
      expect(screen.getAllByRole('menuitem')).toHaveLength(1);
      expect(copySelectedText).not.toHaveBeenCalled();
      fireEvent.click(copy);
      expect(copySelectedText).toHaveBeenCalledExactlyOnceWith(text);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('rejects Copy after a new document loads in the same iframe', async () => {
    const copySelectedText = vi.fn();
    vi.stubGlobal('electron', { copySelectedText });
    try {
      render(<Report />);
      const frame = await focusReport();
      reportSelection(frame, 'Old document', { x: 10, y: 10 });
      const copy = await screen.findByRole('menuitem', { name: 'Copy' });
      fireEvent.load(frame);
      fireEvent.click(copy);
      expect(copySelectedText).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('rejects a replaced frame even under the same source key', async () => {
    const receive = vi.fn();
    const off = onQuotedText(reportSource.sessionId, receive);
    try {
      const { rerender } = render(<Report />);
      const frame = await focusReport();
      reportSelection(frame, 'Old chart', { x: 1, y: 2 });
      const ask = await screen.findByRole('menuitem', { name: 'Ask about it' });
      rerender(<Report version={2} />);
      fireEvent.click(ask);
      expect(receive).not.toHaveBeenCalled();
    } finally {
      off();
    }
  });
});
