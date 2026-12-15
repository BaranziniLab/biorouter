import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { foldMessages } from './engine';
import { CATALOG_ID, type Prompt } from './protocol';
import { SurfaceView } from './SurfaceView';
import { inspectOnPress, useViewDetails, useItemMenu, ViewInteraction } from './viewInteraction';
import { menuKeys } from '../test/menuKeys';

function Mark({ zoom }: { zoom: number }) {
  const menu = useItemMenu();
  useViewDetails({ Zoom: zoom + '%' });
  return (
    <button type="button" {...inspectOnPress((event) => menu(event, 'Day 4', { Day: 4 }))}>
      Target
    </button>
  );
}

const data = foldMessages([
  {
    version: '1.0',
    createSurface: {
      catalogId: CATALOG_ID,
      surfaceId: 'results',
      components: [
        {
          id: 'root',
          component: 'DataFrameViewer',
          title: 'Temperatures',
          columns: ['City', 'Day'],
          rows: [
            ['North', 8],
            ['South', 3],
          ],
        },
      ],
    },
  },
])[0];

describe('inspect a response', () => {
  it.each(['Ask about it', 'Copy'])(
    'uses the current item for %s when the caption is still selected',
    async (action) => {
      const ask = vi.fn();
      const copySelectedText = vi.fn();
      vi.stubGlobal('electron', { ...window.electron, copySelectedText });
      try {
        render(
          <ViewInteraction onAsk={ask}>
            <figure>
              <Mark zoom={125} />
              <figcaption>
                <span>Earlier caption</span>
              </figcaption>
            </figure>
          </ViewInteraction>
        );
        window.getSelection()!.selectAllChildren(screen.getByText('Earlier caption'));
        fireEvent.contextMenu(screen.getByText('Target'));
        fireEvent.click(await screen.findByRole('menuitem', { name: action }));
        if (action === 'Copy') {
          expect(copySelectedText).toHaveBeenCalledExactlyOnceWith('Day 4');
          expect(ask).not.toHaveBeenCalled();
        } else {
          expect(ask).toHaveBeenCalledExactlyOnceWith('Day 4', { Day: 4 }, { Zoom: '125%' });
          expect(copySelectedText).not.toHaveBeenCalled();
        }
      } finally {
        window.getSelection()?.removeAllRanges();
        vi.unstubAllGlobals();
      }
    }
  );

  it('keeps a selected phrase when the menu opens on that phrase', async () => {
    const ask = vi.fn();
    render(
      <ViewInteraction onAsk={ask}>
        <Mark zoom={125} />
      </ViewInteraction>
    );
    const target = screen.getByText('Target');
    const node = target.firstChild!;
    const selection = window.getSelection()!;
    try {
      selection.setBaseAndExtent(node, 0, node, 3);
      fireEvent.contextMenu(target);
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
      expect(ask).toHaveBeenCalledExactlyOnceWith('Tar', { excerpt: 'Tar' }, { Zoom: '125%' });
    } finally {
      selection.removeAllRanges();
    }
  });

  it('gives up a selection that runs past the view, and takes the next click back', async () => {
    const ask = vi.fn();
    const around = vi.fn();
    render(
      <div onContextMenu={around}>
        <p>Words before</p>
        <ViewInteraction onAsk={ask}>
          <Mark zoom={125} />
        </ViewInteraction>
      </div>
    );
    const target = screen.getByText('Target');
    const selection = window.getSelection()!;
    try {
      selection.setBaseAndExtent(
        screen.getByText('Words before').firstChild!,
        0,
        target.firstChild!,
        3
      );
      fireEvent.contextMenu(target);
      expect(around).toHaveBeenCalledOnce();
      expect(screen.queryByRole('menu')).toBeNull();

      selection.setBaseAndExtent(target.firstChild!, 0, target.firstChild!, 3);
      fireEvent.contextMenu(target);
      expect(around).toHaveBeenCalledOnce();
      fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
      expect(ask).toHaveBeenCalledExactlyOnceWith('Tar', { excerpt: 'Tar' }, { Zoom: '125%' });
    } finally {
      selection.removeAllRanges();
    }
  });

  it.each(['touch', 'pen'])(
    'keeps the pressed cell and its sort order on %s long press',
    async (pointerType) => {
      const prompt = vi.fn<Prompt>();
      render(<SurfaceView surface={data} onPrompt={prompt} />);
      fireEvent.click(screen.getByRole('button', { name: 'Day' }));
      window.getSelection()!.selectAllChildren(screen.getByText('North'));
      fireEvent(
        screen.getByText('South'),
        Object.assign(new Event('pointerdown', { bubbles: true }), {
          pointerType,
          clientX: 12,
          clientY: 24,
        })
      );
      fireEvent.click(
        await screen.findByRole('menuitem', { name: 'Ask about it' }, { timeout: 2400 })
      );
      const input = screen.getByRole('textbox', { name: 'Ask about it' }) as HTMLTextAreaElement;
      expect(input.value).toContain('South');
      expect(input.value).toMatch(/Row = 2/);
      expect(input.value).toMatch(/Day.*ascending/i);
      expect(input.value).not.toContain('North');
      expect(prompt).not.toHaveBeenCalled();
    }
  );

  it('leaves long presses on editable fields to the native editor', async () => {
    render(
      <ViewInteraction title="Report" onAsk={vi.fn()}>
        <input aria-label="Personal note" />
      </ViewInteraction>
    );
    const input = screen.getByRole('textbox', { name: 'Personal note' });
    fireEvent(
      input,
      Object.assign(new Event('pointerdown', { bubbles: true }), { pointerType: 'touch' })
    );
    expect(fireEvent.contextMenu(input)).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 800));
    expect(screen.queryByRole('menuitem')).toBeNull();
  });

  it('captures one right-clicked datum and view, excluding the other plot and later changes', async () => {
    const ask = vi.fn();
    const pair = (zoom: number) => (
      <>
        <ViewInteraction onAsk={ask}>
          <Mark zoom={zoom} />
        </ViewInteraction>
        <ViewInteraction onAsk={ask}>
          <Mark zoom={200} />
        </ViewInteraction>
      </>
    );
    const { rerender } = render(pair(125));
    fireEvent.contextMenu(screen.getAllByText('Target')[0]);
    const item = await screen.findByRole('menuitem', { name: 'Ask about it' });
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Ask about it', 'A'],
      ['Copy', 'C'],
    ]);
    rerender(pair(150));
    fireEvent.click(item);
    expect(ask).toHaveBeenCalledExactlyOnceWith('Day 4', { Day: 4 }, { Zoom: '125%' });

    fireEvent.contextMenu(screen.getAllByText('Target')[0]);
    fireEvent.keyDown(await screen.findByRole('menu'), { key: 'a', code: 'KeyA' });
    expect(ask).toHaveBeenLastCalledWith('Day 4', { Day: 4 }, { Zoom: '150%' });
    expect(ask).toHaveBeenCalledTimes(2);
  });

  it('offers only Copy in read-only viewers, even when a mark supplies details', async () => {
    render(
      <ViewInteraction>
        <Mark zoom={100} />
      </ViewInteraction>
    );
    fireEvent.contextMenu(screen.getByText('Target'));
    expect(await screen.findByRole('menuitem', { name: 'Copy' })).toBeEnabled();
    expect(screen.queryByRole('menuitem', { name: 'Ask about it' })).toBeNull();
  });

  it('keeps original row identity after sorting, and sends only explicitly reviewed text', async () => {
    const prompt = vi.fn<Prompt>();
    render(<SurfaceView surface={data} onPrompt={prompt} />);
    fireEvent.click(screen.getByRole('button', { name: 'Day' }));
    fireEvent.contextMenu(screen.getByText('South'));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    const input = screen.getByRole('textbox', { name: 'Ask about it' }) as HTMLTextAreaElement;
    expect(input.value).toContain('South');
    expect(input.value).toMatch(/Row = 2/);
    expect(input.value).toMatch(/Day.*ascending/i);
    expect(input.value).not.toContain('North');
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: 'Why was South lower on day three?' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Send' }));
    expect(prompt).toHaveBeenCalledExactlyOnceWith(
      'Why was South lower on day three?',
      expect.objectContaining({ version: '1.0' }),
      'submit'
    );
    expect(screen.queryByRole('textbox', { name: 'Ask about it' })).toBeNull();
  });

  it('retains the inline question when the session rejects delivery and never executes commands', async () => {
    const prompt = vi.fn<Prompt>(() => false);
    render(<SurfaceView surface={data} onPrompt={prompt} />);
    fireEvent.contextMenu(screen.getByText('South'));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask about it' }));
    const input = screen.getByRole('textbox', { name: 'Ask about it' });
    fireEvent.change(input, { target: { value: '/clear' } });
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    fireEvent.change(input, { target: { value: 'Where was it warmest?' } });
    fireEvent.click(screen.getByRole('button', { name: 'Add to draft' }));
    expect(input).toHaveValue('Where was it warmest?');
    expect(prompt.mock.calls[0][2]).toBe('draft');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(prompt).toHaveBeenCalledTimes(1);
  });
});
