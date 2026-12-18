import type style from './figure-style.json';
export type FigureStyle = typeof style;
export type Mode = 'light' | 'dark';
export type Family = keyof FigureStyle['families'];
/** Where a figure sits: the side panel has its own ground; everywhere else takes the conversation's. */
export type Place = 'chat' | 'panel' | 'page' | 'embed';
export interface Part { text: string; sub?: 1 | -1 }
export type Axis = { domain: [number, number]; title?: string; values?: number[]; names?: undefined } | { names: string[]; title?: string; domain?: undefined; values?: undefined };
export interface Plot { left: number; right: number; top: number; bottom: number }
export type Box = [number, number, number, number];
export type Segment = [{ x: number; y: number }, { x: number; y: number }];
/** `dodge`, `at` and `every` only for names along the bottom that do not fit their band: the row of each name, where it is printed, and which are printed (every nth). */
export interface Ticks { values: number[]; step: number; text: (string | string[])[]; dodge?: number[]; at?: number[]; every?: number; turn?: number; note?: string }
/** `needs` is the height at which names down the side keep apart; 0 when there are none. `grid` is false unless the style asks. */
export interface AxisLayout { plot: Plot; line: number; needs: number; grow: number; /** How far turned names push the plot in past its own numbers. */ inset: number; xTitle: string[]; yTitle: string[]; xTicks: Ticks; yTicks: Ticks; grid: boolean; band: number; x(v: number): number; y(v: number): number }
/** SVG attributes for a filled mark: the fill a step nearer the ground, and a thin edge of its own hue. */
export interface Body { fill: string; stroke: string; 'stroke-width': number }
/** Any colour a script writes: #rgb, #rrggbb (with an alpha or not), rgb(), hsl(), a CSS name, var(--fig-...), {fill, stroke}, [r, g, b] or 0xRRGGBB. */
export type AnyColor = string | number | number[] | { fill?: unknown; color?: unknown; stroke?: unknown } | null | undefined;
export interface Look {
  ground: string; panel: string; ink: string; muted: string; hairline: string; fill: string; low: string; zero: string; focus: string; font: string; edge: string;
  series: string[]; lines: string[]; other: string; otherPoint: string; otherArea: string; link: string;
  up: string; down: string; high: string; negative: string; positive: string; onFill: string[];
  colors(names: string[]): string[]; ramp(t: number): string; diverge(t: number): string; inkOn(hex: AnyColor): string;
  /** The thin edge of a filled mark of colour `hex`. */ edgeOf(hex: AnyColor): string;
  /** The line value of a series colour, which reaches 3:1 on the ground by itself. */ lineOf(hex: AnyColor): string;
  /** Words in a series' colour, moved toward the ink until they read as text. */ wordOf(hex: AnyColor): string;
  dot(color: AnyColor): { fill: string; stroke: string };
  /** A bar (`wide` false) or a slice or stacked layer (`wide` true, a further step nearer the ground). */ body(color: AnyColor, wide?: boolean): Body;
  /** A script's colour read in this look (var(--fig-series-2) is its second series), or null when it is no colour. */ colorOf(c: AnyColor): string | null;
}
/** A mark the pointer and the keys reach: a point {x, y, r}, a bar or cell {box}, or a shape with its own `inside` test. */
/** `label`: [cx, cy, r] of an empty middle (a ring's hole), where the reading is printed instead of beside the mark. */
export interface Mark { x: number; y: number; r?: number; box?: Box; inside?(x: number, y: number): boolean; s?: number; value?: string; name?: string; text?: string; at?: string; rank?: number; label?: [number, number, number] }
export interface Placed { name: string; lines: string[]; mark: { x: number; y: number; r?: number }; x: number; y: number; anchor: 'start' | 'middle' | 'end'; box: Box }
/** Where a reading goes; `far` is true when no place beside the mark was free, `hidden` is what the chosen place covers. */
export type Spot = [number, number] & { far: boolean; hidden: number };
export interface FigureCore {
  parts(text: string): Part[]; widthOf(text: string, size: number): number;
  wrap(text: string, width: number, size: number, most?: number): { lines: string[]; fits: boolean }; namesFit(names: string[], band: number, size: number): boolean;
  turnOf(pitch: number, size: number): number | null; namesStand(names: string[], band: number, size: number): boolean; printedEvery(every: number, what: string): string;
  runOf(labels: string[]): { labels: string[]; at: number[]; every: number[]; numbers: boolean } | null;
  format(n: number, step?: number): string; ticks(min: number, max: number, length: number, every: number, room?: (text: string) => number): Ticks; domain(values: Iterable<number>, zero?: boolean): [number, number]; places(values: (number | null)[]): number;
  /** Text and title sizes step with the width (`type.text`, `type.title`; one number in the answer, from `places.chat`); one size for everything in a plot. */
  textSize(width: number): number; titleSize(width: number): number; height(width: number): number; diameter(count: number, width?: number): number;
  /** Neither throws: a value that is no colour is drawn in the house ink and kept in `strays()`. */
  mix(from: AnyColor, to: AnyColor, t: number): string; contrast(a: AnyColor, b: AnyColor): number; isQuiet(name: string): boolean;
  /** A colour as #RRGGBB (in the last look made, for var(--fig-...)), or null. */ colorOf(c: AnyColor): string | null;
  /** The transparency a colour was written with, from 0 to 1; 1 when it says none. */ alphaOf(c: AnyColor): number;
  /** Every value a helper was given that is no colour, as written (cut at 40 characters). */ strays(): string[];
  /** One dash a line for `n` series: the style's own, then the dashed ones in turn for the gray lines past them. */
  dashes(n: number): string[];
  look(family: string, mode: Mode, place?: Place): Look;
  box(values: number[]): { values: number[]; q1: number; median: number; q3: number; low: number; high: number };
  swarm(groups: number[][], y: (v: number) => number, room: number): { diameter: number; groups: { v: number; dx: number; y: number }[][] };
  spread<T extends { y: number }>(items: T[], gap: number, bottom: number): (T & { at: number })[];
  crosses(box: Box, segment: Segment, pad?: number): boolean;
  /** At most `marks.namesUpTo` names, highest first, each clear of other marks, the `lines` (thresholds, links), the `boxes` and each other. */
  placeNames(picks: { name: string; x: number; y: number; r?: number }[], marks: { x: number; y: number; r?: number }[], size: number, plot: Plot, avoid?: { lines?: Segment[]; boxes?: Box[]; width?: number; most?: number }): Placed[];
  layout(spec: { width: number; height: number; size: number; x: Axis; y: Axis; right?: number }): AxisLayout;
  nearest(marks: Mark[], x: number, y: number, reach?: number, free?: (m: Mark) => boolean): number;
  told(m: Mark): string;
  placeLabel(w: number, h: number, b: Box, opts: { plot: Plot; width: number; size: number; hides?: (x: number, y: number, w: number, h: number) => number; kind?: 'up' | 'along' | 'cell'; inside?: boolean }): Spot;
  within(marks: Mark[], b: Box, free?: (m: Mark) => boolean): Mark[];
  rangeWords(inside: Mark[], cursor: boolean): string;
  question(what: string, inside: Mark[]): string;
}
export const figureCore: (style: FigureStyle, measure: (text: string, size: number) => number) => FigureCore;
