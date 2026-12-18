import { useContext, useMemo, type CSSProperties } from 'react';
import ADAPTERS from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/look-adapters.json';
import WORDS from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/look-words.json';
// @ts-expect-error look.mjs has no type file; `LookLayer` below is the part used here.
import { lookLayer } from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/look.mjs';
import type {
  FigureStyle,
  Look,
} from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-core.mjs';
import type { QuickLook } from '../../components/artifacts/quickLooks';
import type { Component } from '../protocol';
import {
  FigureLookContext,
  quickNames,
  styleWith,
  useFigure,
  type Figure,
  type HostLook,
} from './figureStyle';

/** What one mark, or one part of a chart, is drawn with. */
export interface MarkStyle {
  color?: string;
  size?: number;
  width?: number;
  opacity?: number;
  edge?: string;
  ring?: string;
  shape?: string;
  hollow?: boolean;
  dash?: string;
  label?: boolean | string;
  hidden?: boolean;
  order?: 'front' | 'back';
  /** A mark a rule singled out: it stands clear of its crowd. */
  lift?: boolean;
  tone?: Tone;
}
export interface KeyEntry {
  name: string;
  color: string;
  mark?: 'point' | 'line' | 'bar';
  group?: string;
  shape?: string;
  hollow?: boolean;
  dash?: string;
  opacity?: number;
}
export interface AxisChange {
  title?: string | false;
  min?: number;
  max?: number;
  log?: boolean;
  reverse?: boolean;
  ticks?: number[];
}
type Scale = (t: number) => string;

/** A chart's look: what a drawing asks for every color, size and shape. */
export interface BoundLook {
  on: boolean;
  colors(names: string[], roles?: string[]): string[];
  ramp(scale: Scale): Scale;
  diverge(scale: Scale): Scale;
  /** `base` is what the drawing would use with no look; what the look does not name is kept. */
  style<T extends MarkStyle>(type: string, index: number | null, base: T): T & MarkStyle;
  key(entries: KeyEntry[]): KeyEntry[] | null;
  text(px: number): number;
  width(available: number): number;
  height(width: number, natural: number): number;
  gap(share: number): number;
  axis(which: 'x' | 'y'): AxisChange | null;
  range(which: 'x' | 'y'): [number, number] | null;
  /** The marks of a type that a rule singled out by place, among the names the few to print first. */
  singled?(type: string): Set<number>;
  /** Marks only the drawing knows, such as the bins of a histogram. */
  use?(type: string, items: { name?: string; group?: string; v: Record<string, unknown> }[]): void;
  legend: string;
  labels: string | number;
  grid?: boolean;
  shapes: boolean;
  /** Which way a bar chart's bars run, where the look says: "upright" or "sideways". */
  bars?: 'upright' | 'sideways';
  /** What the reader must be told: hidden marks, a log axis under bars. */
  notes: string[];
  look?: { width?: unknown } | null;
}

type Asked = { font?: string; width?: unknown };
interface LookLayer {
  normalize(look: unknown): { look: Asked | null };
  merge(a: Asked | null, b: Asked | null): Asked | null;
  uncover(look: Asked | null, quick: string[]): Asked | null;
  bind(look: Asked, kind: string, data: unknown, env: Record<string, unknown>): BoundLook;
  notesFor(
    look: Asked,
    kind: string,
    data: unknown,
    env: Record<string, unknown>
  ): { figure?: string }[];
  colorName(hex: string): string;
  offers(kind: string, data: unknown): QuickLook[];
}

const layers = new WeakMap<FigureStyle, LookLayer>();
function layerOf(style: FigureStyle): LookLayer {
  let layer = layers.get(style);
  if (!layer) layers.set(style, (layer = lookLayer(WORDS, style, ADAPTERS) as LookLayer));
  return layer;
}

/** Colors by what they mean, as a drawing names them: `up`, `other`, `series:0`. */
const byRole = (look: Look, role: string) =>
  role.startsWith('series:')
    ? look.series[Number(role.slice(7)) % look.series.length]
    : ((look as unknown as Record<string, string>)[role] ?? look.ink);

/** No look: every answer is the style's own, so a chart is the default to the pixel. */
const plain = (look: Look): BoundLook => ({
  on: false,
  colors: (names, roles) => (roles ? roles.map((r) => byRole(look, r)) : look.colors(names)),
  ramp: (scale) => scale,
  diverge: (scale) => scale,
  style: (_type, _index, base) => base,
  key: (entries) => entries,
  text: (px) => px,
  width: (available) => available,
  height: (_width, natural) => natural,
  gap: (share) => share,
  axis: () => null,
  range: () => null,
  legend: 'auto',
  labels: 'auto',
  shapes: false,
  notes: [],
});

const FONTS: Record<string, string> = {
  Arial: 'Arial, "Helvetica Neue", Helvetica, sans-serif',
  Helvetica: 'Helvetica, Arial, sans-serif',
  'Helvetica Neue': '"Helvetica Neue", Helvetica, Arial, sans-serif',
  'Times New Roman': '"Times New Roman", Times, serif',
  Times: 'Times, "Times New Roman", serif',
  Georgia: 'Georgia, "Times New Roman", serif',
  Verdana: 'Verdana, Arial, sans-serif',
  'Courier New': '"Courier New", Courier, monospace',
  'sans-serif': 'sans-serif',
  serif: 'serif',
  monospace: 'monospace',
};

/** The model's look, then the person's own, which wins. */
function asked(look: unknown, host: HostLook): Asked | null {
  const theirs = host.filter((x) => typeof x !== 'string');
  if (look == null && !theirs.length) return null;
  const layer = layerOf(styleWith(host));
  // A quick change the person chose wins over the field of the model's look it covers.
  const model = layer.uncover(layer.normalize(look).look, quickNames(host));
  return theirs.reduce<Asked | null>((all, x) => layer.merge(all, layer.normalize(x).look), model);
}

/** A color in words, for the text alternative of a chart whose key is not drawn. */
export const colorName = (hex: string, figure: Figure) => layerOf(figure.style).colorName(hex);

/** The quick looks that change something in a chart. */
export const offeredLooks = (component: Component, figure: Figure) =>
  layerOf(figure.style).offers(component.component, component);

/** Everything a chart draws with: the figure style in force and the look asked of this component. */
export function useLook(component: Component): { figure: Figure; look: BoundLook } {
  const host = useContext(FigureLookContext);
  const want = useMemo(() => asked(component.look, host), [component.look, host]);
  const figure = useFigure(want?.font ? FONTS[want.font] : undefined);
  const look = useMemo(() => {
    if (!want) return plain(figure.look);
    const layer = layerOf(figure.style);
    const { mode, family } = figure;
    const env = { mode, family, colors: { ...figure.look, defaultColors: figure.look.colors } };
    const bound = layer.bind(want, component.component, component, env);
    bound.notes = layer
      .notesFor(want, component.component, component, env)
      .flatMap((n) => n.figure ?? []);
    return bound;
  }, [want, figure, component]);
  return { figure, look };
}

/** Interface parts take the app's own tones and never a color of their own. */
export type Tone = 'muted' | 'accent' | 'info' | 'success' | 'warning';
const TONES: Record<Tone, string> = {
  muted: 'var(--text-muted)',
  accent: 'var(--text-accent)',
  info: 'var(--text-info)',
  success: 'var(--text-success)',
  warning: 'var(--text-warning)',
};
export const toneColor = (tone: Tone) => TONES[tone];

/**
 * The css a look asks of an interface part (Text, Notice, Card and the others): a tone, a text size
 * relative to the part's own (`own` where a class sets it), a width. Nothing without a look. The
 * words a part holds have a size of their own, so they are told theirs through `--br-part-text`.
 */
export function usePartStyle(component: Component, own?: string): CSSProperties | undefined {
  const { look } = useLook(component);
  return useMemo(() => {
    if (!look.on) return undefined;
    // A size in px answers alike for two texts; a relative one keeps its share of the part's own size.
    const at = (px: number) => look.style('text', 0, { size: look.text(px) });
    const { tone, size, hidden } = at(16);
    const fixed = at(20).size === size;
    const times = (base: string) => (fixed ? size + 'px' : `calc(${base} * ${size / 16})`);
    const css: CSSProperties & { '--br-part-text'?: string } = {
      ...(tone && { color: TONES[tone] }),
      ...(size !== 16 && {
        fontSize: own || fixed ? times(own ?? '') : size / 16 + 'em',
        '--br-part-text': times('var(--text-prose)'),
      }),
      ...(look.look?.width != null && { maxWidth: look.width(720) + 'px' }),
      ...(hidden && { display: 'none' }),
    };
    return Object.keys(css).length ? css : undefined;
  }, [look, own]);
}
