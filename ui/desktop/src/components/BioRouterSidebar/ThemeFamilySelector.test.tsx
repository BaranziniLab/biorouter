import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { ThemeProvider, THEME_FAMILIES } from '../../contexts/ThemeContext';
import { GENERATED_THEMES } from '../../styles/themes.generated';
import ThemeFamilySelector from './ThemeFamilySelector';

/**
 * The selector is the only way a user reaches a theme family, so a family that
 * exists in `THEME_FAMILIES` but is missing here is invisible and effectively
 * unshipped. These tests derive from the registry rather than hardcoding names,
 * so adding a family without adding its button fails here.
 */
function renderSelector() {
  return render(
    <ThemeProvider>
      <ThemeFamilySelector />
    </ThemeProvider>
  );
}

describe('ThemeFamilySelector', () => {
  beforeEach(() => {
    localStorage.clear();
    document.documentElement.removeAttribute('data-theme');
  });

  it('renders a button for every registered theme family', () => {
    renderSelector();
    for (const family of THEME_FAMILIES) {
      expect(
        screen.getByTestId(`theme-family-${family}-button`),
        `no button for "${family}" — the family is unreachable from the UI`
      ).toBeInTheDocument();
    }
    // and nothing beyond the registry
    expect(screen.getAllByTestId(/^theme-family-.*-button$/)).toHaveLength(THEME_FAMILIES.length);
  });

  it('includes Roche Limit and labels it', () => {
    renderSelector();
    expect(screen.getByTestId('theme-family-roche-limit-button')).toHaveTextContent('Roche Limit');
  });

  // A tile is a radio: clicking the one already selected changes nothing, so each case
  // first moves away to another family and then selects the one under test.
  it.each(THEME_FAMILIES)('selecting %s writes data-theme and persists it', (family) => {
    renderSelector();
    const other = THEME_FAMILIES.find((candidate) => candidate !== family)!;
    fireEvent.click(screen.getByTestId(`theme-family-${other}-button`));
    fireEvent.click(screen.getByTestId(`theme-family-${family}-button`));
    expect(document.documentElement.getAttribute('data-theme')).toBe(family);
    expect(localStorage.getItem('theme_family')).toBe(family);
    expect(screen.getByTestId(`theme-family-${family}-button`)).toHaveAttribute(
      'aria-checked',
      'true'
    );
  });

  it('is one radiogroup with a radio per family', () => {
    renderSelector();
    const group = screen.getByRole('radiogroup');
    expect(group).toHaveAccessibleName('Theme');
    expect(screen.getAllByRole('radio')).toHaveLength(THEME_FAMILIES.length);
  });

  it.each(['light', 'dark'] as const)(
    'shows each family’s own %s swatch, the selected one included',
    (mode) => {
      localStorage.setItem('theme', mode);
      renderSelector();
      for (const family of THEME_FAMILIES) {
        const swatch = screen
          .getByTestId(`theme-family-${family}-button`)
          .querySelector<HTMLElement>('.br-theme-swatch');
        const { foreground, accent } = GENERATED_THEMES[family][mode].surface;
        expect(swatch?.style.getPropertyValue('--tile-ink')).toBe(foreground);
        expect(swatch?.style.getPropertyValue('--tile-accent')).toBe(accent);
      }
    }
  );

  it('moves selection and the only tab stop together, including when tiles stack', () => {
    renderSelector();
    const radios = screen.getAllByRole('radio');
    fireEvent.keyDown(radios[0], { key: 'ArrowUp' });
    expect(radios[radios.length - 1]).toHaveFocus();
    expect(radios[radios.length - 1]).toBeChecked();
    fireEvent.keyDown(radios[radios.length - 1], { key: 'Home' });
    expect(radios[0]).toHaveFocus();
    expect(radios[0]).toBeChecked();
    expect(radios.filter((radio) => radio.tabIndex === 0)).toEqual([radios[0]]);
  });
});
