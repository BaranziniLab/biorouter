import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { useResolvedTheme, useThemeFamily } from '../../contexts/ThemeContext';
import { GENERATED_THEMES, THEME_FAMILY_IDS } from '../../styles/themes.generated';
import { BioRouterMark } from './BioRouterMark';

vi.mock('../../contexts/ThemeContext', () => ({
  useThemeFamily: vi.fn(),
  useResolvedTheme: vi.fn(),
}));

describe('B1 mark', () => {
  beforeEach(() => {
    vi.mocked(useThemeFamily).mockReturnValue('parchment');
    vi.mocked(useResolvedTheme).mockReturnValue('light');
  });

  it('centres the same named, non-focusable artwork on the rail and in the setup band', () => {
    const { rerender } = render(<BioRouterMark />);
    const mark = screen.getByRole('img', { name: 'Biorouter' });
    expect(mark).toHaveAttribute('focusable', 'false');
    expect(mark).toHaveAttribute('viewBox', '-4 -4 40 40');
    expect(mark).toHaveAttribute('width', '40');
    expect(mark).toHaveAttribute('height', '40');
    expect(mark.querySelector('text')).toBeNull();
    const paths = [...mark.querySelectorAll('path')];
    expect(paths.map((path) => path.getAttribute('transform'))).toEqual([
      'matrix(0.018888291 0 0 -0.018888291 3.4814 19.8942)',
      'matrix(0.013761468 0 0 -0.014945652 16.9817 20)',
    ]);
    const art = mark.innerHTML;
    rerender(<BioRouterMark variant="compact" />);
    expect(mark).toHaveAttribute('viewBox', '5 6 22 20');
    expect(mark).toHaveAttribute('width', '22');
    expect(mark).toHaveAttribute('height', '20');
    expect(mark.innerHTML).toBe(art);
  });

  it('uses precisely the same outlines and split bar as the inline launch mark', () => {
    render(<BioRouterMark />);
    const mark = screen.getByRole('img', { name: 'Biorouter' });
    const source = readFileSync(join(__dirname, '../../../index.html'), 'utf8');
    const splash = new DOMParser()
      .parseFromString(source, 'text/html')
      .querySelector('#br-boot svg')!;
    const artwork = (svg: Element) =>
      [...svg.children].map((node) =>
        ['d', 'transform', 'x', 'y', 'width', 'height', 'shape-rendering'].map((name) =>
          node.getAttribute(name)
        )
      );
    expect(mark.children).toHaveLength(4);
    expect(artwork(mark)).toEqual(artwork(splash));
  });

  it.each(THEME_FAMILY_IDS)(
    'uses the generated %s inks unless its rail changes the ground',
    (family) => {
      vi.mocked(useThemeFamily).mockReturnValue(family);
      const { rerender } = render(<BioRouterMark />);
      for (const mode of ['light', 'dark'] as const) {
        vi.mocked(useResolvedTheme).mockReturnValue(mode);
        rerender(<BioRouterMark />);
        const { navy, coral } = GENERATED_THEMES[family][mode].mark;
        expect(navy).toBe(
          mode === 'light' ? '#052049' : family === 'alma-mater' ? '#18a3ac' : '#7697c9'
        );
        expect(coral).toBe(mode === 'light' ? '#b85a32' : '#d47a54');
        const mark = screen.getByRole('img', { name: 'Biorouter' });
        const pair = [`var(--brl-b, ${navy})`, `var(--brl-r, ${coral})`];
        expect(
          [...mark.querySelectorAll('.br-mark-ink')].map((node) => node.getAttribute('fill'))
        ).toEqual([...pair, ...pair]);
      }
    }
  );

  it('uses system ink for every drawn part in forced colours', () => {
    const css = readFileSync(join(__dirname, '../../styles/main.css'), 'utf8');
    expect(css).toMatch(
      /@media \(forced-colors: active\) \{\s*\.br-mark-ink \{\s*fill: CanvasText;\s*\}\s*\}/
    );
  });
});
