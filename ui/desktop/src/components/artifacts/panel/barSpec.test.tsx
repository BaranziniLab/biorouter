import { render, screen } from '@testing-library/react';
import { useMemo } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { PreviewBarGate, PreviewBarScope } from '../PreviewBar';
import { BarSpecGate, BarSpecScope, useBarSpec, useShownBarSpec, type BarSpec } from './barSpec';

function ShownBar() {
  const spec = useShownBarSpec();
  return (
    <div data-testid="bar">
      {spec ? [spec.copy?.label, ...(spec.more ?? []).map((item) => item.label)].join('|') : 'none'}
    </div>
  );
}

function Viewer({ name }: { name: string }) {
  const spec = useMemo<BarSpec>(
    () => ({
      copy: { label: `Copy ${name}`, run: () => true },
      more: [{ id: 'reveal', label: `Reveal ${name}`, run: () => undefined }],
    }),
    [name]
  );
  useBarSpec(spec);
  return <p>{name}</p>;
}

function Layers({ current, outgoing }: { current: string | null; outgoing: string | null }) {
  return (
    <BarSpecScope>
      <ShownBar />
      {outgoing && (
        <BarSpecGate key={outgoing} detached>
          <Viewer name={outgoing} />
        </BarSpecGate>
      )}
      {current && (
        <BarSpecGate key={current} detached={false}>
          <Viewer name={current} />
        </BarSpecGate>
      )}
    </BarSpecScope>
  );
}

describe('useBarSpec', () => {
  it('shows the current layer’s spec', () => {
    render(<Layers current="a.csv" outgoing={null} />);
    expect(screen.getByTestId('bar')).toHaveTextContent('Copy a.csv|Reveal a.csv');
  });

  it('an outgoing layer publishes nothing, so a switch never shows two bars', () => {
    const { rerender } = render(<Layers current="a.csv" outgoing={null} />);
    // The switch: a.csv is now the fading layer (same key, same instance) and
    // b.csv is mounted as the current one, in one commit.
    rerender(<Layers current="b.csv" outgoing="a.csv" />);
    expect(screen.getByTestId('bar')).toHaveTextContent('Copy b.csv|Reveal b.csv');
    expect(screen.getByTestId('bar')).not.toHaveTextContent('a.csv');
    // The fade ends: the outgoing layer unmounts and takes nothing of b.csv's with it.
    rerender(<Layers current="b.csv" outgoing={null} />);
    expect(screen.getByTestId('bar')).toHaveTextContent('Copy b.csv|Reveal b.csv');
  });

  it('a layer that starts to leave takes back what it published', () => {
    const { rerender } = render(<Layers current="a.csv" outgoing={null} />);
    // A loading incoming tab publishes nothing of its own yet: the bar is empty,
    // not the fading tab's.
    rerender(<Layers current={null} outgoing="a.csv" />);
    expect(screen.getByTestId('bar')).toHaveTextContent('none');
  });

  it('a viewer that unmounts takes its spec with it', () => {
    const { rerender } = render(<Layers current="a.csv" outgoing={null} />);
    rerender(<Layers current={null} outgoing={null} />);
    expect(screen.getByTestId('bar')).toHaveTextContent('none');
  });

  it('a viewer outside any scope publishes nowhere and does not throw', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    render(<Viewer name="loose.txt" />);
    expect(screen.getByText('loose.txt')).toBeInTheDocument();
    expect(spy).not.toHaveBeenCalled();
    spy.mockRestore();
  });

  it('a publish re-renders the bar, never the viewer that published', () => {
    let viewerRenders = 0;
    function Counting() {
      viewerRenders += 1;
      const spec = useMemo<BarSpec>(() => ({ copy: { label: 'Copy text', run: () => true } }), []);
      useBarSpec(spec);
      return null;
    }
    render(
      <BarSpecScope>
        <ShownBar />
        <BarSpecGate detached={false}>
          <Counting />
        </BarSpecGate>
      </BarSpecScope>
    );
    expect(screen.getByTestId('bar')).toHaveTextContent('Copy text');
    expect(viewerRenders).toBe(1);
  });

  it('the old preview bar scope and gate carry the same rule until step 3', () => {
    function OldLayers({ current, outgoing }: { current: string; outgoing: string | null }) {
      return (
        <PreviewBarScope>
          <ShownBar />
          {outgoing && (
            <PreviewBarGate key={outgoing} detached>
              <Viewer name={outgoing} />
            </PreviewBarGate>
          )}
          <PreviewBarGate key={current} detached={false}>
            <Viewer name={current} />
          </PreviewBarGate>
        </PreviewBarScope>
      );
    }
    const { rerender } = render(<OldLayers current="a.md" outgoing={null} />);
    expect(screen.getByTestId('bar')).toHaveTextContent('Copy a.md');
    rerender(<OldLayers current="b.md" outgoing="a.md" />);
    expect(screen.getByTestId('bar')).toHaveTextContent('Copy b.md|Reveal b.md');
  });
});
