/**
 * The row of controls under a figure, drawn with the figure it moves. jsdom gives every plot 640 px,
 * so this is what moves and what is sent; a drag with the pointer and the layout are
 * `answering.browser.test.tsx`'s.
 */
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { foldMessages } from './engine';
import { CATALOG_ID, type Prompt } from './protocol';
import { SurfaceView } from './SurfaceView';

const surface = () =>
  foldMessages([
    {
      version: '1.0',
      createSurface: {
        surfaceId: 'placenta',
        catalogId: CATALOG_ID,
        dataModel: { fc: 1, p: 0.05 },
        components: [
          { id: 'root', component: 'Column', children: ['words', 'plot', 'row'] },
          { id: 'words', component: 'Text', text: 'Two genes pass both thresholds.' },
          {
            id: 'plot',
            component: 'VolcanoPlot',
            title: 'Placenta  at 4,300 m',
            caption: 'High against low altitude.',
            foldChangeThreshold: { '@path': '/fc' },
            pThreshold: { '@path': '/p' },
            points: [
              { label: 'ALB', log2FoldChange: 2.4, pValue: 1e-8 },
              { label: 'TTR', log2FoldChange: 1.2, pValue: 1e-6 },
              { label: 'EPO', log2FoldChange: -1.6, pValue: 1e-3 },
              { label: 'GCK', log2FoldChange: 0.2, pValue: 0.4 },
            ],
          },
          {
            id: 'row',
            component: 'Controls',
            fields: [
              {
                name: 'fc',
                label: 'Fold change',
                type: 'number',
                min: 0,
                max: 3,
                step: 0.5,
                value: { '@path': '/fc' },
              },
              {
                name: 'p',
                label: 'P below',
                type: 'choice',
                options: [
                  { label: '0.05', value: 0.05 },
                  { label: '0.0001', value: 0.0001 },
                ],
                value: { '@path': '/p' },
              },
            ],
          },
        ],
      },
    },
  ])[0];

const row = () => within(screen.getByRole('group', { name: 'Figure controls' }));
const fold = () => row().getByRole('slider', { name: 'Fold change' });
const key = () =>
  [...document.querySelectorAll('.br-figure__key button')].map((b) => b.textContent);
const genes = () =>
  [...document.querySelectorAll('.br-figure text[data-m]')].map((name) => name.textContent);
const use = () => screen.queryByRole('button', { name: 'Use these values' });

describe('controls under a figure', () => {
  it('move the threshold, the counts and the names at once, and send nothing', async () => {
    const prompt = vi.fn<Prompt>(() => true);
    render(<SurfaceView surface={surface()} onPrompt={prompt} />);
    expect(key()).toEqual(['Up, 2', 'Down, 1', 'Not significant']);
    expect(genes().sort()).toEqual(['ALB', 'EPO', 'TTR']);
    // Its place is kept, and nobody reaches it before something moved.
    expect(document.querySelector('.br-ask-use')).toHaveAttribute('data-off');

    fireEvent.keyDown(fold(), { key: 'ArrowRight' });
    await waitFor(() => expect(key()).toEqual(['Up, 1', 'Down, 1', 'Not significant']));
    expect(genes().sort()).toEqual(['ALB', 'EPO']);
    fireEvent.click(row().getByRole('radio', { name: '0.0001' }));
    await waitFor(() => expect(key()).toEqual(['Up, 1', 'Down, 0', 'Not significant']));
    expect(genes()).toEqual(['ALB']);
    expect(prompt).not.toHaveBeenCalled();

    await act(async () => void fireEvent.click(use()!));
    expect(prompt).toHaveBeenCalledExactlyOnceWith(
      'Use these values in “Placenta at 4,300 m”\nFold change: 1.5\nP below: 0.0001',
      expect.objectContaining({ action: expect.objectContaining({ name: 'values' }) }),
      'submit'
    );
  });

  it('move the figure in a chat that is only read too, with nothing to send', async () => {
    render(<SurfaceView surface={surface()} readOnly />);
    fireEvent.keyDown(fold(), { key: 'End' });
    await waitFor(() => expect(key()).toEqual(['Up, 0', 'Down, 0', 'Not significant']));
    expect(genes()).toEqual([]);
    expect(document.querySelector('.br-ask-use')).toBeNull();
  });

  it('go with the figure into the side panel, at the values they stand at', async () => {
    const open = vi.fn();
    const prompt = vi.fn<Prompt>(() => true);
    const { unmount } = render(
      <SurfaceView surface={surface()} onPrompt={prompt} viewKey="answer" onOpenArtifact={open} />
    );
    fireEvent.keyDown(fold(), { key: 'ArrowRight' });
    await waitFor(() => expect(key()[0]).toBe('Up, 1'));
    fireEvent.click(screen.getByRole('button', { name: 'Open in the side panel' }));
    const [{ surface: moved, componentId }] = open.mock.calls[0];
    unmount();
    render(<SurfaceView surface={moved} only={componentId} place="panel" onPrompt={prompt} />);
    expect(key()[0]).toBe('Up, 1');
    expect(fold()).toHaveAttribute('aria-valuetext', '1.5');
    expect(screen.queryByText('Two genes pass both thresholds.')).toBeNull();
    fireEvent.keyDown(fold(), { key: 'Home' });
    await waitFor(() => expect(key()[0]).toBe('Up, 2'));
    expect(use()).toBeEnabled();
  });

  it('keep the last value a figure could be drawn with', async () => {
    const data = surface();
    // A control may reach further than its figure: a P threshold above 1 is none.
    const controls = data.components.get('row')!;
    const [first] = controls.fields as Record<string, unknown>[];
    data.components.set('row', {
      ...controls,
      fields: [{ ...first, name: 'p', label: 'P', max: 4, value: { '@path': '/p' } }],
    });
    render(<SurfaceView surface={data} onPrompt={vi.fn()} />);
    const slider = row().getByRole('slider', { name: 'P' });
    fireEvent.keyDown(slider, { key: 'End' });
    expect(screen.getByRole('figure')).toBeInTheDocument();
    expect(key()).toEqual(['Up, 2', 'Down, 1', 'Not significant']);
  });

  it('say how many bars a chart shows of how many, in its caption', () => {
    const points = ['a', 'b', 'c', 'd'].map((label, x) => ({ label, x, y: x + 1 }));
    const bars = (rest: Record<string, unknown>) =>
      foldMessages([
        {
          version: '1.0',
          createSurface: {
            surfaceId: 's',
            catalogId: CATALOG_ID,
            components: [
              { id: 'root', component: 'BarChart', title: 'Counts by gene', points, ...rest },
            ],
          },
        },
      ])[0];
    const { rerender } = render(<SurfaceView surface={bars({ caption: 'July.', top: 3 })} />);
    expect(screen.getByText('July. · 3 of 4')).toBeVisible();
    rerender(<SurfaceView surface={bars({ top: 3 })} />);
    expect(screen.getByText('3 of 4')).toBeVisible();
    rerender(<SurfaceView surface={bars({ caption: 'July.', top: 4 })} />);
    expect(screen.getByText('July.')).toBeVisible();
  });
});
