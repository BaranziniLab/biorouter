import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { foldMessages } from './engine';
import { CATALOG_ID, type Prompt } from './protocol';
import { SurfaceView } from './SurfaceView';
import { useViewDetails, useItemMenu, ViewInteraction } from './viewInteraction';

function Mark({ zoom }: { zoom: number }) {
  const menu = useItemMenu();
  useViewDetails({ Zoom: zoom + '%' });
  return (
    <button type="button" onContextMenu={(event) => menu(event, 'Day 4', { Day: 4 })}>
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
    expect(screen.getAllByRole('menuitem').map((node) => node.textContent)).toEqual([
      'Ask about it',
      'Copy',
    ]);
    rerender(pair(150));
    fireEvent.click(item);
    expect(ask).toHaveBeenCalledExactlyOnceWith('Day 4', { Day: 4 }, { Zoom: '125%' });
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

  it('retains the inline question when the session rejects delivery and never executes commands', () => {
    const prompt = vi.fn<Prompt>(() => false);
    render(<SurfaceView surface={data} onPrompt={prompt} />);
    fireEvent.click(screen.getByRole('button', { name: 'Ask about Temperatures' }));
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
