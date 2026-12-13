import { GENERATED_THEMES } from '../styles/themes.generated';
import type { ThemeAppearanceView } from './themeAppearance';

export type WindowCanvasMode = 'light' | 'dark';

/** Fixed, known-safe last resort for the dictation indicator if its generated palette is invalid. */
export const WINDOW_CANVAS: Readonly<Record<WindowCanvasMode, string>> = Object.freeze({
  light: '#ffffff',
  dark: '#131312',
});

/** The IPC payload is a renderer's word: accept exactly the two modes, never a colour. */
export function isWindowCanvasMode(value: unknown): value is WindowCanvasMode {
  return value === 'light' || value === 'dark';
}

/**
 * During live resize the compositor can expose the native window behind a late renderer frame.
 * Match the body's --background-app, which can differ from an inset panel's paper in the same
 * family. Only a validated appearance reaches this lookup. See window-scaling-regressions.md.
 */
export function windowCanvas({ family, mode }: ThemeAppearanceView): string {
  return GENERATED_THEMES[family][mode].appGround;
}
