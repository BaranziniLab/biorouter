import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { THEME_FAMILIES, ThemeProvider } from './ThemeContext';
import ThemeSelector from '../components/BioRouterSidebar/ThemeSelector';
import ThemeFamilySelector from '../components/BioRouterSidebar/ThemeFamilySelector';
import { THEME_SWITCHING_CLASS } from '../styles/motion';

/**
 * A theme change is a jump: the page snaps its grounds, so every control that eases its colour
 * would otherwise walk from the old theme to the new one over 95 to 125ms, a dark button on a
 * white page (vision V4-15). `ThemeContext` puts `biorouter-theme-switching` on <html> for the
 * frame the mode or the palette changes in, and only then.
 *
 * jsdom runs no style or transitions, so what these pin is the wiring: the class is on <html> in
 * the same task as the flip, it comes off two animation frames later, and a mount or the effect
 * that follows a click (the value is already applied) starts nothing. The rule itself and the
 * helper are measured in a real browser by `styles/themeSwitch.browser.test.ts`.
 */
const root = () => document.documentElement;
const switching = () => root().classList.contains(THEME_SWITCHING_CLASS);

let frames: ((time: number) => void)[] = [];
const runFrame = () => {
  const due = frames;
  frames = [];
  due.forEach((callback) => callback(0));
};

const appearances = THEME_FAMILIES.flatMap((family, index) =>
  (['light', 'dark'] as const).map((mode) => ({
    family,
    mode,
    otherFamily: THEME_FAMILIES[(index + 1) % THEME_FAMILIES.length],
  }))
);

function renderProvider() {
  return render(
    <ThemeProvider>
      <ThemeSelector />
      <ThemeFamilySelector />
    </ThemeProvider>
  );
}

function mountSelectors(family: string, mode: 'light' | 'dark') {
  localStorage.setItem('theme_family', family);
  localStorage.setItem('theme', mode);
  root().setAttribute('data-theme', family);
  root().classList.add(mode);
  const { container } = renderProvider();

  // The fill-mode selector places its thumb at rest, then releases only
  // that thumb's motion guard on the next frame (segmented-control.tsx).
  const thumb = container.querySelector('[data-slot="segmented-thumb"]');
  expect(thumb).toHaveAttribute('data-motion-still');
  expect(switching()).toBe(false);
  expect(frames).toHaveLength(1);
  act(() => runFrame());
  expect(thumb).not.toHaveAttribute('data-motion-still');
  expect(switching()).toBe(false);
  expect(frames).toHaveLength(0);
}

function expectOneSuspendedFrame() {
  expect(switching()).toBe(true);
  act(() => runFrame());
  expect(switching()).toBe(true);
  act(() => runFrame());
  expect(switching()).toBe(false);
  expect(frames).toHaveLength(0);
}

describe('ThemeContext stills transitions for a theme change', () => {
  beforeEach(() => {
    localStorage.clear();
    localStorage.setItem('use_system_theme', 'false');
    localStorage.setItem('theme', 'light');
    localStorage.setItem('theme_family', 'parchment');
    root().classList.remove('dark', 'light', THEME_SWITCHING_CLASS);
    root().removeAttribute('data-theme');
    frames = [];
    vi.spyOn(window, 'requestAnimationFrame').mockImplementation((callback) => {
      frames.push(callback);
      return frames.length;
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    root().classList.remove(THEME_SWITCHING_CLASS);
  });

  it.each(appearances)(
    'suspends only through the first frame of a mode change from $family $mode',
    ({ family, mode }) => {
      mountSelectors(family, mode);
      const next = mode === 'light' ? 'dark' : 'light';
      fireEvent.click(screen.getByTestId(next + '-mode-button'));
      expect(root().classList.contains(next)).toBe(true);
      expectOneSuspendedFrame();
    }
  );

  it.each(appearances)(
    'suspends only through the first frame of a palette change from $family $mode',
    ({ family, mode, otherFamily }) => {
      mountSelectors(family, mode);
      fireEvent.click(screen.getByTestId('theme-family-' + otherFamily + '-button'));
      expect(root().getAttribute('data-theme')).toBe(otherFamily);
      expectOneSuspendedFrame();
    }
  );

  it.each(appearances)(
    'starts no frames when the provider mounts on matching $family $mode (FR-R4-1)',
    ({ family, mode }) => {
      // Stilling the entire document on mount would cancel the boot fade.
      // Isolate the provider from any placement frames in its child controls.
      localStorage.setItem('theme_family', family);
      localStorage.setItem('theme', mode);
      root().setAttribute('data-theme', family);
      for (const stamped of mode === 'light' ? [[], ['light']] : [['dark']]) {
        root().className = stamped.join(' ');
        const view = render(<ThemeProvider>{null}</ThemeProvider>);
        expect(switching(), 'stamped ' + JSON.stringify(stamped)).toBe(false);
        expect(frames, 'stamped ' + JSON.stringify(stamped)).toHaveLength(0);
        expect(root().classList.contains('light')).toBe(mode === 'light');
        expect(root().classList.contains('dark')).toBe(mode === 'dark');
        expect(root().getAttribute('data-theme')).toBe(family);
        view.unmount();
      }
    }
  );

  it.each(appearances)(
    'suspends when mounting $family $mode over the opposite mode',
    ({ family, mode }) => {
      // A different window may have changed the saved choice after the
      // document was stamped. A bare page is light for this comparison.
      localStorage.setItem('theme_family', family);
      localStorage.setItem('theme', mode);
      if (mode === 'light') root().classList.add('dark');
      root().setAttribute('data-theme', family);
      renderProvider();
      expect(root().classList.contains(mode)).toBe(true);
      expectOneSuspendedFrame();
    }
  );

  it.each(appearances)(
    'suspends when mounting $family $mode over another palette',
    ({ family, mode, otherFamily }) => {
      localStorage.setItem('theme_family', family);
      localStorage.setItem('theme', mode);
      root().classList.add(mode);
      root().setAttribute('data-theme', otherFamily);
      renderProvider();
      expect(root().getAttribute('data-theme')).toBe(family);
      expectOneSuspendedFrame();
    }
  );

  it.each(appearances)(
    'starts no transitions or frames when reselecting $family $mode',
    ({ family, mode }) => {
      mountSelectors(family, mode);
      fireEvent.click(screen.getByTestId(mode + '-mode-button'));
      fireEvent.click(screen.getByTestId('theme-family-' + family + '-button'));
      expect(switching()).toBe(false);
      expect(frames).toHaveLength(0);
    }
  );
});
