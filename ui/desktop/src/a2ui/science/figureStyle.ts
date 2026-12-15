import { createContext, useContext, useMemo, useSyncExternalStore } from 'react';
import {
  figureCore,
  type FigureCore,
  type FigureStyle,
  type Look,
} from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import style from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-style.json';
import { useResolvedTheme, useThemeFamily } from '../../contexts/ThemeContext';
import { useFontSize } from '../../hooks/useFontSize';
import { FigurePlaceContext } from '../figurePlace';

/** The one look of every figure, read by the HTML kinds and by the charts here. */
export const STYLE: FigureStyle = style;

/**
 * What a person asked of one figure from the app: the names of quick changes (`larger`, `fewer`,
 * `other`) and looks in the model's own words. The frame around a figure provides it.
 */
export type HostLook = readonly (string | Record<string, unknown>)[];
export const FigureLookContext = createContext<HostLook>([]);

type Tree = { [key: string]: unknown };
const tree = (value: unknown): value is Tree =>
  !!value && typeof value === 'object' && !Array.isArray(value);
/** A quick change replaces lists and values whole and keeps every key it does not name. */
const merged = (base: unknown, over: unknown): unknown =>
  tree(base) && tree(over)
    ? {
        ...base,
        ...Object.fromEntries(Object.keys(over).map((k) => [k, merged(base[k], over[k])])),
      }
    : over;

/** The quick changes the style file knows, in the order they were chosen. */
export const quickNames = (host: HostLook) =>
  host.filter((n): n is keyof FigureStyle['quick'] => typeof n === 'string' && n in STYLE.quick);

const places: { [place: string]: unknown } = STYLE.places;
const styles = new Map<string, FigureStyle>();
/** What the style says of the place comes first, then the quick changes as that place has them. */
export function styleWith(host: HostLook, place = ''): FigureStyle {
  const names = quickNames(host);
  const key = [place, ...names].join();
  if (!styles.has(key)) {
    const base = (place in places ? merged(STYLE, places[place]) : STYLE) as FigureStyle;
    styles.set(
      key,
      names.reduce<unknown>((all, name) => merged(all, base.quick[name]), base) as FigureStyle
    );
  }
  return styles.get(key)!;
}

let pen: CanvasRenderingContext2D | null | undefined;
/** A width in px in the figure's own font. Without a canvas (a test page) an average letter stands in. */
function measureIn(font: string) {
  if (pen === undefined) {
    try {
      pen = document.createElement('canvas').getContext('2d');
    } catch {
      pen = null;
    }
  }
  return (text: string, size: number) => {
    if (!pen) return text.length * size * 0.55;
    pen.font = `400 ${size}px ${font}`;
    return pen.measureText(text).width;
  };
}

// Widths taken before the app's font arrived are another font's. Everything measured is drawn again
// once it has, and once more for a part of it that only some letters need.
const faces = Object.values(STYLE.families)
  .map((family) => family.font)
  .join();
let fonts = 0;
const waiting = new Set<() => void>();
if (typeof document !== 'undefined')
  document.fonts?.addEventListener('loadingdone', ({ fontfaces }) => {
    if (!fontfaces.some((face) => faces.includes(face.family.replace(/["']/g, '')))) return;
    fonts += 1;
    waiting.forEach((tell) => tell());
  });
const onFonts = (tell: () => void) => {
  waiting.add(tell);
  return () => void waiting.delete(tell);
};

export interface Figure {
  style: FigureStyle;
  core: FigureCore;
  look: Look;
  font: string;
  /** The app's text size, which every size in a figure is multiplied by. */
  scale: number;
  place: 'chat' | 'panel';
  mode: 'light' | 'dark';
  family: string;
}

/** The style, the arithmetic and the colors a chart draws with, for the theme, the text size and the place it is in. */
export function useFigure(font?: string): Figure {
  const mode = useResolvedTheme();
  const family = useThemeFamily();
  const { fontScale } = useFontSize();
  const place = useContext(FigurePlaceContext);
  const host = useContext(FigureLookContext);
  const loaded = useSyncExternalStore(onFonts, () => fonts);
  return useMemo(() => {
    const chosen = styleWith(host, place);
    const face = font ?? chosen.families[family as keyof FigureStyle['families']]?.font;
    const core = figureCore(chosen, measureIn(face ?? chosen.families.parchment.font));
    const look = core.look(family, mode, place);
    return {
      style: chosen,
      core,
      look,
      font: face ?? look.font,
      scale: Math.min(1.5, Math.max(0.8, fontScale)),
      place,
      mode,
      family,
    };
    // `loaded` is not read: it asks for new widths.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode, family, fontScale, place, host, font, loaded]);
}
