import { afterEach, describe, expect, it, vi } from 'vitest';
import { isCodeFontReady, loadCodeFont, resetCodeFontForTest } from './codeFont';

const previous = Object.getOwnPropertyDescriptor(document, 'fonts');

function mockFonts(load?: () => Promise<unknown>) {
  Object.defineProperty(document, 'fonts', { configurable: true, value: load && { load } });
}

afterEach(() => {
  resetCodeFontForTest();
  if (previous) Object.defineProperty(document, 'fonts', previous);
  else Reflect.deleteProperty(document, 'fonts');
});

describe('bundled code font readiness', () => {
  it('waits for actual glyphs and shares one request across terminal panes', async () => {
    const load = vi.fn().mockResolvedValue([{}]);
    mockFonts(load);
    const first = loadCodeFont();
    expect(isCodeFontReady()).toBe(false);
    expect(loadCodeFont()).toBe(first);
    expect(await first).toBe(true);
    expect(isCodeFontReady()).toBe(true);
    expect(load).toHaveBeenCalledExactlyOnceWith('12px "JetBrains Mono"', '0');
  });

  it.each([
    undefined,
    async () => [],
    async () => {
      throw new Error();
    },
  ])('keeps fallback measurements if no face loads', async (load) => {
    mockFonts(load);
    expect(await loadCodeFont()).toBe(false);
    expect(isCodeFontReady()).toBe(false);
  });
});
