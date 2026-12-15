#!/usr/bin/env node
// Checks Biorouter icons (icon.svg) and prints one plain sentence per problem.
//
//   node landing/scripts/lib/icon-check.mjs <icon.svg | skill or bundle folder | .zip | .brxt | workflow .yaml> ...
//        [--json]                 the drawing the app receives, as JSON
//        [--write]                rewrite a checked .svg file in its clean form
//        [-o picture.png]         the icon at 16, 36 and 56px, light and dark, beside the closest listed icons
//        [--listed <folder>]      icons to compare against (<folder>/<kind>/<id>/icon.svg), for near twins
//        [--self <kind:id>]       the item being checked, so its own listed icon is not its twin
//
// No dependencies. It reads text and numbers only: nothing in the file is ever run, fetched or handed
// to an SVG engine, and nothing but the numbers and colours it understood leaves `readIcon`.
//
// This is the website's copy of the icon reader. The app's reader is Rust, in crates/biorouter/src/icons/;
// both are held to one answer by the shared table crates/biorouter/src/icons/icon_cases.json, which
// landing/scripts/icon-check.test.mjs runs against this file. A change to a rule here goes into the Rust
// reader in the same pull request, and the table gains a row for it. The maker's guide is
// docs/extensions/package-icons.md.

import { closeSync, constants, fstatSync, lstatSync, openSync, readdirSync, readSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { deflateSync, inflateRawSync } from 'node:zlib';
import { fileURLToPath } from 'node:url';

export const LIMITS = {
  bytes: 4096, // the whole file
  shapes: 10,
  segments: 120, // path commands after clean up, all shapes together
  accents: 2, // colours of its own besides the tile's
  accentArea: 1.5, // square units each coloured part covers at least
  number: 100, // every number lies between -100 and 100
  edge: [1.5, 14.5], // where the middle of a line may go, on the 16 unit grid
  span: 10, // the longer side of the drawing; under `fill` it is noted as small
  fill: 11,
  ink: 12, // square units of ink at 16px, at least
  solid: 24, // square units of solid fill, at most
  closed: 16, // square pixels, at 16px, lost in gaps under 1px wide
  share: 0.67, // share of the drawing's own box that is ink at 16px
  wire: 2000, // characters in one mark's path as the page receives it
  problems: 3, // problems reported at once
};
const GRID = 16;
const LINE = 1.25; // screen pixels, at 16 and 20px
const FLAT = 14; // points per curve
/** The page's own gate on what it draws: the same two checks run in the renderer and on the website. */
export const WIRE_PATH = /^[MLCQAZ0-9 .\-]{1,2000}$/;
export const WIRE_COLOR = /^#[0-9a-f]{6}$/;

// ---------------------------------------------------------------------------------------------
// 1. The file: plain ASCII text, a flat list of shapes inside one <svg>, and nothing else.
// ---------------------------------------------------------------------------------------------

const ROOT = {
  xmlns: (v) => v === 'http://www.w3.org/2000/svg',
  viewBox: null,
  color: null,
  width: () => true, // ignored: the app sets the size
  height: () => true,
  fill: (v) => v === 'none',
  stroke: (v) => v === 'currentColor',
  'stroke-width': (v) => v === '1.25',
  'stroke-linecap': (v) => v === 'round',
  'stroke-linejoin': (v) => v === 'round',
};
const SHAPES = {
  path: ['d'],
  circle: ['cx', 'cy', 'r'],
  ellipse: ['cx', 'cy', 'rx', 'ry'],
  rect: ['x', 'y', 'width', 'height', 'rx', 'ry'],
  line: ['x1', 'y1', 'x2', 'y2'],
  polyline: ['points'],
  polygon: ['points'],
};
// Problems name only what Biorouter itself knows: an element or attribute from these lists, never a
// word or a value from the file, so a file cannot put its own sentences into a report.
const WHY = {
  svg: 'Put every shape straight inside one <svg>.',
  g: 'Take the shapes out of <g> and put them straight inside <svg>.',
  text: 'Remove the words: draw the thing itself. Nobody can read letters at 16px.',
  tspan: 'Remove the words: draw the thing itself.',
  textPath: 'Remove the words: draw the thing itself.',
  title: 'Remove <title>: Biorouter names the icon from the package.',
  desc: 'Remove <desc>: Biorouter names the icon from the package.',
  metadata: 'Remove <metadata>: an icon carries no text.',
  script: 'Remove <script>: an icon is only a drawing.',
  style: 'Remove <style>: use fill and stroke on each shape.',
  image: 'Remove <image>: draw with lines, an icon may not carry a picture.',
  use: 'Remove <use>: write the shape out where it is drawn.',
  symbol: 'Remove <symbol>: write the shape out where it is drawn.',
  foreignObject: 'Remove <foreignObject>: an icon is only a drawing.',
  a: 'Remove the link: an icon is only a drawing.',
  switch: 'Remove <switch>: an icon is only a drawing.',
  defs: 'Remove <defs>: no gradients, masks, filters or symbols.',
  clipPath: 'Remove <clipPath>: draw only what shows.',
  mask: 'Remove <mask>: draw only what shows.',
  pattern: 'Remove <pattern>: use one flat colour.',
  marker: 'Remove <marker>: draw the arrow head as a line.',
  filter: 'Remove the filter: an icon is flat lines.',
  linearGradient: 'Remove the gradient: use one flat colour.',
  radialGradient: 'Remove the gradient: use one flat colour.',
  stop: 'Remove the gradient: use one flat colour.',
  animate: 'Remove the animation: an icon stands still.',
  animateTransform: 'Remove the animation: an icon stands still.',
  animateMotion: 'Remove the animation: an icon stands still.',
  set: 'Remove the animation: an icon stands still.',
};
const WHY_ATTRIBUTE = {
  'stroke-width': 'Remove stroke-width: Biorouter draws every line at 1.25px.',
  'stroke-linecap': 'Remove stroke-linecap: every line end is round already.',
  'stroke-linejoin': 'Remove stroke-linejoin: every corner is round already.',
  'stroke-dasharray': 'Remove stroke-dasharray: draw each dash as a short line.',
  'stroke-miterlimit': 'Remove stroke-miterlimit: every corner is round already.',
  'fill-rule': 'Remove fill-rule: fill only small parts, which need no rule.',
  'clip-rule': 'Remove clip-rule: Biorouter does not use it.',
  transform: 'Remove transform: write the shape with its final numbers.',
  opacity: 'Remove opacity: a line is either there or not.',
  'fill-opacity': 'Remove fill-opacity: use a solid colour.',
  'stroke-opacity': 'Remove stroke-opacity: use a solid colour.',
  style: 'Remove style: use fill and stroke.',
  class: 'Remove class: nothing uses it.',
  id: 'Remove id: nothing uses it.',
  href: 'Remove href: an icon may not point at anything.',
  'xlink:href': 'Remove xlink:href: an icon may not point at anything.',
  'clip-path': 'Remove clip-path: draw only what shows.',
  mask: 'Remove mask: draw only what shows.',
  filter: 'Remove filter: an icon is flat lines.',
  'vector-effect': 'Remove vector-effect: Biorouter sets how lines scale.',
  'shape-rendering': 'Remove shape-rendering: Biorouter sets how lines are drawn.',
  version: 'Remove version: Biorouter does not use it.',
  'xmlns:xlink': 'Remove xmlns:xlink: an icon may not point at anything.',
  'xml:space': 'Remove xml:space: an icon holds no text.',
  'aria-hidden': 'Remove aria-hidden: Biorouter names the icon from the package.',
  'aria-label': 'Remove aria-label: Biorouter names the icon from the package.',
  role: 'Remove role: Biorouter names the icon from the package.',
  overflow: 'Remove overflow: the drawing stays inside the grid.',
  x: 'Remove x: it belongs to <rect> only.',
  y: 'Remove y: it belongs to <rect> only.',
  preserveAspectRatio: 'Remove preserveAspectRatio: the grid is always square.',
};

const SPACE = (c) => c === ' ' || c === '\t' || c === '\r' || c === '\n';
const NAME = /[A-Za-z_][\w:.-]*/y;
const XML_LINE = /^<\?xml version="1\.[01]"( encoding="(utf|UTF)-8")?( standalone="(yes|no)")? ?\?>/;

class Refusal extends Error {}
const refuse = (text) => {
  throw new Refusal(text);
};

/** Bytes or a string to the file's text, or a refusal. Only ASCII is allowed after one byte order mark. */
function asText(source) {
  const bytes = typeof source === 'string' ? Buffer.from(source, 'utf8') : Buffer.from(source.buffer, source.byteOffset, source.byteLength);
  if (bytes.length > LIMITS.bytes) refuse('The file is over 4 KB. Keep it under 4 KB: fewer shapes, and at most two decimals.');
  const start = bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf ? 3 : 0;
  for (let i = start; i < bytes.length; i++) {
    const b = bytes[i];
    if (!(b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127))) refuse('Save the file as plain text: letters, digits and the usual signs only, with nothing hidden in it.');
  }
  return bytes.toString('latin1', start);
}

/** The root's attributes and the shapes, or the first reason the file is not that. */
function readMarkup(text) {
  let at = 0;
  const blank = () => {
    while (at < text.length && SPACE(text[at])) at++;
  };
  const skip = () => {
    blank();
    if (text.startsWith('<!--', at)) refuse('Remove the comment: an icon carries no text.');
  };
  const name = () => {
    NAME.lastIndex = at;
    const found = NAME.exec(text);
    if (!found) refuse('This is not a readable SVG. Start from the example in the guide.');
    at += found[0].length;
    return found[0];
  };
  const attributes = () => {
    const found = new Map();
    for (;;) {
      blank();
      if (text[at] === '>' || text[at] === '/' || at >= text.length) return found;
      const key = name();
      blank();
      if (text[at] !== '=') refuse('Give every attribute a value in quotes.');
      at++;
      blank();
      const quote = text[at];
      if (quote !== '"' && quote !== "'") refuse('Give every attribute a value in quotes.');
      at++;
      const end = text.indexOf(quote, at);
      if (end < 0) refuse('Close the quotes after every value.');
      const value = text.slice(at, end);
      if (/[<&]/.test(value)) refuse('Write plain numbers and colours in the attributes: no & and no <.');
      if (found.has(key)) refuse('Write each attribute once.');
      found.set(key, value);
      at = end + 1;
    }
  };

  const declaration = XML_LINE.exec(text);
  if (declaration) at = declaration[0].length;
  else if (text.startsWith('<?')) refuse('Start the file with <svg>, or with <?xml version="1.0"?> and nothing else.');
  skip();
  if (/^<!(doctype|entity)/i.test(text.slice(at, at + 10))) refuse('Remove the <!DOCTYPE> line: start the file with <svg>.');
  if (text[at] !== '<') refuse('Start the file with <svg>.');
  at++;
  if (name() !== 'svg') refuse('Start the file with <svg>.');
  const root = attributes();
  if (text[at] !== '>') refuse('The icon is empty: draw something inside <svg>.');
  at++;

  const shapes = [];
  const problems = [];
  for (;;) {
    skip();
    if (at >= text.length) refuse('The file ends early: close it with </svg>.');
    if (text[at] !== '<') refuse('Remove the text between the shapes: an icon holds shapes only.');
    if (text.startsWith('</', at)) {
      at += 2;
      if (name() !== 'svg') refuse('Close the file with </svg>.');
      blank();
      if (text[at] !== '>') refuse('Close the file with </svg>.');
      at++;
      skip();
      if (at < text.length) refuse('Remove everything after </svg>.');
      return { root, shapes, problems };
    }
    at++;
    if (text[at] === '!' || text[at] === '?') refuse('Remove the <! and <? parts inside <svg>: an icon holds shapes only.');
    const element = name();
    if (!Object.hasOwn(SHAPES, element))
      refuse(Object.hasOwn(WHY, element) ? WHY[element] : 'Remove the elements Biorouter does not draw: use path, circle, ellipse, rect, line, polyline or polygon.');
    const found = attributes();
    if (text[at] === '/') {
      at++;
      if (text[at] !== '>') refuse(`Close <${element}> with />.`);
      at++;
    } else {
      at++;
      blank();
      if (!text.startsWith(`</${element}`, at)) refuse(`Put nothing inside <${element}>: close it with />.`);
      at += element.length + 2;
      blank();
      if (text[at] !== '>') refuse(`Put nothing inside <${element}>: close it with />.`);
      at++;
    }
    for (const key of found.keys()) {
      if (key === 'fill' || key === 'stroke' || SHAPES[element].includes(key)) continue;
      if (/^on/i.test(key)) problems.push(`Remove the on... attributes from <${element}>: an icon may not run anything.`);
      else problems.push(Object.hasOwn(WHY_ATTRIBUTE, key) ? WHY_ATTRIBUTE[key] : `Remove the attributes Biorouter does not use from <${element}>.`);
    }
    shapes.push({ element, at: found });
  }
}

// ---------------------------------------------------------------------------------------------
// 2. The shapes: every one becomes a path in absolute M, L, C, Q, A and Z.
// ---------------------------------------------------------------------------------------------

const NUMBER = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d{1,2})?$/i;
const inRange = (value) => {
  if (!Number.isFinite(value) || Math.abs(value) > LIMITS.number) refuse(`Keep every number on the grid, between -${LIMITS.number} and ${LIMITS.number}.`);
  return value;
};
const num = (value, what) => {
  const text = String(value).trim().replace(/px$/, '');
  if (!NUMBER.test(text)) refuse(`Give ${what} one plain number.`);
  return inRange(Number(text));
};
const ARGS = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7, Z: 0 };

function readPath(d) {
  // Arc flags may be written without a space ("a1 1 0 011.5 2"), so arguments are taken one by one.
  let rest = d;
  const where = () => `A path stops making sense at character ${d.length - rest.length + 1}.`;
  const next = (flag) => {
    rest = rest.replace(/^[ \t\r\n,]+/, '');
    const found = (flag ? /^[01]/ : /^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d{1,2})?/i).exec(rest);
    if (!found) refuse(where());
    rest = rest.slice(found[0].length);
    return inRange(Number(found[0]));
  };
  if (!d.trim()) refuse('A path has no drawing in it.');
  const out = [];
  let [x, y, sx, sy] = [0, 0, 0, 0];
  let last = null; // the last control point, for S and T
  let lastKind = '';
  let command = '';
  for (;;) {
    rest = rest.replace(/^[ \t\r\n,]+/, '');
    if (!rest) break;
    const letter = /^[a-z]/i.exec(rest)?.[0];
    if (letter) {
      command = letter;
      rest = rest.slice(1);
    } else if (!command || /z/i.test(command)) refuse(where());
    const kind = command.toUpperCase();
    if (!Object.hasOwn(ARGS, kind)) refuse(`A path uses ${command}, which is not a drawing command.`);
    if (!out.length && kind !== 'M') refuse('Start every path with M.');
    if (out.length >= 4 * LIMITS.segments) refuse(`The lines have too many points. Keep it under ${LIMITS.segments}: draw simpler curves.`);
    const own = command !== kind;
    const [bx, by] = own ? [x, y] : [0, 0];
    const v = [];
    for (let i = 0; i < ARGS[kind]; i++) v.push(next(kind === 'A' && (i === 3 || i === 4)));
    if (kind === 'M') {
      [x, y] = [inRange(bx + v[0]), inRange(by + v[1])];
      [sx, sy] = [x, y];
      out.push(['M', x, y]);
      command = own ? 'l' : 'L'; // further pairs are lines
    } else if (kind === 'Z') {
      out.push(['Z']);
      [x, y] = [sx, sy];
    } else if (kind === 'H' || kind === 'V' || kind === 'L') {
      if (kind === 'H') x = inRange(bx + v[0]);
      else if (kind === 'V') y = inRange(by + v[0]);
      else [x, y] = [inRange(bx + v[0]), inRange(by + v[1])];
      out.push(['L', x, y]);
    } else if (kind === 'C' || kind === 'S') {
      const first = kind === 'C' ? [bx + v[0], by + v[1]] : 'CS'.includes(lastKind) && last ? [2 * x - last[0], 2 * y - last[1]] : [x, y];
      const [a, b, c, e] = v.slice(kind === 'C' ? 2 : 0);
      last = [inRange(bx + a), inRange(by + b)];
      [x, y] = [inRange(bx + c), inRange(by + e)];
      out.push(['C', inRange(first[0]), inRange(first[1]), ...last, x, y]);
    } else if (kind === 'Q' || kind === 'T') {
      last = kind === 'Q' ? [bx + v[0], by + v[1]] : 'QT'.includes(lastKind) && last ? [2 * x - last[0], 2 * y - last[1]] : [x, y];
      last = last.map(inRange);
      const [c, e] = v.slice(kind === 'Q' ? 2 : 0);
      [x, y] = [inRange(bx + c), inRange(by + e)];
      out.push(['Q', ...last, x, y]);
    } else {
      [x, y] = [inRange(bx + v[5]), inRange(by + v[6])];
      out.push(['A', Math.abs(v[0]), Math.abs(v[1]), v[2], v[3], v[4], x, y]);
    }
    lastKind = kind;
  }
  return out;
}

function shapePath({ element, at }) {
  const n = (key, fallback) => (at.has(key) ? num(at.get(key), key) : fallback);
  const oval = (cx, cy, rx, ry) => {
    if (!(rx > 0 && ry > 0)) refuse(`Give <${element}> a radius above 0.`);
    return [['M', cx - rx, cy], ['A', rx, ry, 0, 1, 1, cx + rx, cy], ['A', rx, ry, 0, 1, 1, cx - rx, cy], ['Z']];
  };
  if (element === 'path') return readPath(at.get('d') ?? '');
  if (element === 'circle') return oval(n('cx', 0), n('cy', 0), n('r', 0), n('r', 0));
  if (element === 'ellipse') return oval(n('cx', 0), n('cy', 0), n('rx', 0), n('ry', 0));
  if (element === 'line') return [['M', n('x1', 0), n('y1', 0)], ['L', n('x2', 0), n('y2', 0)]];
  if (element === 'rect') {
    const [x, y, w, h] = [n('x', 0), n('y', 0), n('width', 0), n('height', 0)];
    if (!(w > 0 && h > 0)) refuse('Give <rect> a width and a height above 0.');
    const r = [Math.min(n('rx', n('ry', 0)), w / 2), Math.min(n('ry', n('rx', 0)), h / 2)];
    if (!(r[0] > 0 && r[1] > 0)) return [['M', x, y], ['L', x + w, y], ['L', x + w, y + h], ['L', x, y + h], ['Z']];
    const turn = (tx, ty) => ['A', r[0], r[1], 0, 0, 1, tx, ty];
    return [['M', x + r[0], y], ['L', x + w - r[0], y], turn(x + w, y + r[1]), ['L', x + w, y + h - r[1]], turn(x + w - r[0], y + h), ['L', x + r[0], y + h], turn(x, y + h - r[1]), ['L', x, y + r[1]], turn(x + r[0], y), ['Z']];
  }
  const text = (at.get('points') ?? '').trim();
  const points = text ? text.split(/[ \t\r\n,]+/).map((v) => num(v, 'points')) : [];
  if (points.length < 4 || points.length % 2) refuse(`Give <${element}> pairs of numbers in points.`);
  const path = [];
  for (let i = 0; i < points.length; i += 2) path.push([i ? 'L' : 'M', points[i], points[i + 1]]);
  return element === 'polygon' ? [...path, ['Z']] : path;
}

const tidy = (v) => String(Math.round(v * 1000) / 1000 || 0).replace(/^(-?)0\./, '$1.');
export const writePath = (path) => path.map(([c, ...v]) => c + v.map(tidy).join(' ')).join('');

/** An SVG arc as points (the endpoint form of the specification, F.6.5). */
function arcPoints(x1, y1, rx, ry, turn, large, sweep, x2, y2) {
  if (!rx || !ry || (x1 === x2 && y1 === y2)) return [[x2, y2]];
  const [sin, cos] = [Math.sin((turn * Math.PI) / 180), Math.cos((turn * Math.PI) / 180)];
  const [dx, dy] = [(x1 - x2) / 2, (y1 - y2) / 2];
  const [px, py] = [cos * dx + sin * dy, cos * dy - sin * dx];
  const grow = Math.sqrt(Math.max(1, (px / rx) ** 2 + (py / ry) ** 2));
  [rx, ry] = [rx * grow, ry * grow];
  const under = (rx * ry) ** 2 - (rx * py) ** 2 - (ry * px) ** 2;
  const k = (large === sweep ? -1 : 1) * Math.sqrt(Math.max(0, under / ((rx * py) ** 2 + (ry * px) ** 2)));
  const [cx, cy] = [(k * rx * py) / ry, (-k * ry * px) / rx];
  const [a, b] = [Math.atan2((py - cy) / ry, (px - cx) / rx), Math.atan2((-py - cy) / ry, (-px - cx) / rx)];
  let sweepBy = b - a;
  if (sweep && sweepBy < 0) sweepBy += 2 * Math.PI;
  if (!sweep && sweepBy > 0) sweepBy -= 2 * Math.PI;
  const steps = Math.max(2, Math.ceil((Math.abs(sweepBy) / Math.PI) * FLAT));
  return Array.from({ length: steps }, (_, i) => {
    const t = a + (sweepBy * (i + 1)) / steps;
    const [ex, ey] = [rx * Math.cos(t) + cx, ry * Math.sin(t) + cy];
    return [cos * ex - sin * ey + (x1 + x2) / 2, sin * ex + cos * ey + (y1 + y2) / 2];
  });
}

/** Every sub-path as a list of points. */
function flatten(path) {
  const parts = [];
  let here = [0, 0];
  for (const [c, ...v] of path) {
    if (c === 'M') {
      parts.push([v]);
      here = v;
      continue;
    }
    // After Z a path may go on from where that part began.
    if (parts.at(-1).closed) parts.push([parts.at(-1)[0]]);
    const part = parts.at(-1);
    here = part.at(-1);
    if (c === 'Z') {
      part.push(part[0]);
      part.closed = true;
      continue;
    }
    if (c === 'L') part.push(v);
    else if (c === 'A') part.push(...arcPoints(...here, ...v));
    else
      for (let i = 1; i <= FLAT; i++) {
        const t = i / FLAT;
        const u = 1 - t;
        const at = (k) => (c === 'C' ? u ** 3 * here[k] + 3 * u * u * t * v[k] + 3 * u * t * t * v[2 + k] + t ** 3 * v[4 + k] : u * u * here[k] + 2 * u * t * v[k] + t * t * v[2 + k]);
        part.push([at(0), at(1)]);
      }
  }
  // Whatever went in, nothing that is not a plain finite number comes out.
  for (const part of parts) for (const p of part) if (!Number.isFinite(p[0]) || !Number.isFinite(p[1])) refuse('A path stops making sense: one of its curves cannot be drawn.');
  return parts;
}

// ---------------------------------------------------------------------------------------------
// 3. Colour. The maker picks a hue; Biorouter holds its lightness and strength to the family's.
// ---------------------------------------------------------------------------------------------

const lin = (c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const gam = (c) => (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055);
const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
const hexOf = (c) => '#' + c.map((v) => Math.round(Math.min(1, Math.max(0, v)) * 255).toString(16).padStart(2, '0')).join('');
export function oklab(hex) {
  const [r, g, b] = rgb(hex).map(lin);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
}
function fromOklab([L, a, b]) {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s];
}
const inGamut = (lab) => fromOklab(lab).every((v) => v > -0.0005 && v < 1.0005);
export const mix = (a, b, share) => {
  const [p, q] = [oklab(a), oklab(b)];
  return hexOf(fromOklab(p.map((v, i) => v * share + q[i] * (1 - share))).map((v) => gam(Math.max(0, v))));
};
const luminance = (hex) => {
  const [r, g, b] = rgb(hex).map(lin);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
export const contrast = (a, b) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

/** Lightness and strength (OKLCH) the two kinds of colour are held to. */
export const BANDS = {
  tile: { light: [0.48, 0.56], strength: [0.028, 0.117] },
  accent: { light: [0.5, 0.6], strength: [0.028, 0.13] },
};
export function hold(hex, { light, strength }) {
  const [L, a, b] = oklab(hex);
  const C = Math.hypot(a, b);
  const hue = C < 0.008 ? (255 * Math.PI) / 180 : Math.atan2(b, a); // a grey becomes slate
  const l = Math.min(light[1], Math.max(light[0], L));
  let c = Math.min(strength[1], Math.max(strength[0], C));
  if (l === L && c === C) return hex;
  while (c > strength[0] && !inGamut([l, c * Math.cos(hue), c * Math.sin(hue)])) c -= 0.002;
  return hexOf(fromOklab([l, c * Math.cos(hue), c * Math.sin(hue)]).map((v) => gam(Math.max(0, v))));
}

// The grounds and inks of the three theme families (ui/desktop/themes/*.theme.mjs) and the tile's
// own mixes (11% and 80% light, 24% and 42% dark; an accent is itself in light, 75% in dark).
export const FAMILIES = {
  Parchment: { light: ['#ffffff', '#2a2520'], dark: ['#1b1b19', '#f4f0e6'] },
  'Alma Mater': { light: ['#ffffff', '#052049'], dark: ['#052049', '#f2f3f4'] },
  'Roche Limit': { light: ['#ffffff', '#1f1e1c'], dark: ['#1b1b19', '#ededea'] },
};
const MIXES = { light: [0.11, 0.8, 1], dark: [0.24, 0.42, 0.75] };
export const tileFor = (color, accents, family, mode) => {
  const [ground, text] = FAMILIES[family][mode];
  const [fill, line, own] = MIXES[mode];
  return { tile: mix(color, ground, fill), ink: mix(color, text, line), accents: accents.map((a) => mix(a, text, own)) };
};
/** The lowest contrast of the line, and of each accent, over the six tiles. */
export function measureContrast(color, accents) {
  const low = { line: 99, accents: accents.map(() => 99) };
  for (const family of Object.keys(FAMILIES))
    for (const mode of ['light', 'dark']) {
      const { tile, ink, accents: drawn } = tileFor(color, accents, family, mode);
      low.line = Math.min(low.line, contrast(ink, tile));
      drawn.forEach((a, i) => (low.accents[i] = Math.min(low.accents[i], contrast(a, tile))));
    }
  return low;
}

// ---------------------------------------------------------------------------------------------
// 4. The drawing at 16px: how much ink, what closes up, how heavy it is.
// ---------------------------------------------------------------------------------------------

const toSegment = (px, py, [ax, ay], [bx, by]) => {
  const [dx, dy] = [bx - ax, by - ay];
  const t = Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy || 1)));
  return Math.hypot(px - ax - t * dx, py - ay - t * dy);
};
/** Even-odd is enough here: it only weighs a fill, the page draws it. */
const inside = (px, py, parts) => {
  let hit = false;
  for (const part of parts)
    for (let i = 0, j = part.length - 1; i < part.length; j = i++)
      if (part[i][1] > py !== part[j][1] > py && px < ((part[j][0] - part[i][0]) * (py - part[i][1])) / (part[j][1] - part[i][1]) + part[i][0]) hit = !hit;
  return hit;
};

const STEP = 4; // samples per unit, each way
/** Ink at 16px, sampled four times a unit. Each line is stamped where it lies, so the cost follows the drawing. */
function weigh(marks) {
  const side = GRID * STEP;
  const ink = new Uint8Array(side * side);
  const solidAt = new Uint8Array(side * side);
  const own = [];
  const r = LINE / 2;
  for (const m of marks) {
    let filled = 0;
    if (m.fill !== undefined) {
      // Scan lines, even-odd over every part of the mark, as `inside` does.
      for (let j = 0; j < side; j++) {
        const y = (j + 0.5) / STEP;
        const xs = [];
        for (const part of m.parts)
          for (let i = 0, k = part.length - 1; i < part.length; k = i++) {
            const [a, b] = [part[i], part[k]];
            if (a[1] > y !== b[1] > y) xs.push(((b[0] - a[0]) * (y - a[1])) / (b[1] - a[1]) + a[0]);
          }
        xs.sort((p, q) => p - q);
        for (let t = 0; t + 1 < xs.length; t += 2)
          for (let i = Math.max(0, Math.ceil(xs[t] * STEP - 0.5)); i < side && (i + 0.5) / STEP < xs[t + 1]; i++) {
            if (!solidAt[j * side + i]) filled++;
            solidAt[j * side + i] = 1;
            ink[j * side + i] = 1;
          }
      }
    }
    own.push(filled / (STEP * STEP));
    if (m.stroke === undefined) continue;
    for (const p of m.parts)
      for (let k = p.length > 1 ? 1 : 0; k < p.length; k++) {
        const [a, b] = [p[Math.max(0, k - 1)], p[k]];
        const [i0, i1] = [Math.max(0, Math.floor((Math.min(a[0], b[0]) - r) * STEP)), Math.min(side - 1, Math.ceil((Math.max(a[0], b[0]) + r) * STEP))];
        const [j0, j1] = [Math.max(0, Math.floor((Math.min(a[1], b[1]) - r) * STEP)), Math.min(side - 1, Math.ceil((Math.max(a[1], b[1]) + r) * STEP))];
        for (let j = j0; j <= j1; j++) for (let i = i0; i <= i1; i++) if (!ink[j * side + i] && toSegment((i + 0.5) / STEP, (j + 0.5) / STEP, a, b) <= r) ink[j * side + i] = 1;
      }
  }
  // A gap is lost at 16px when no 1px disc fits in it: open the ground with that disc and count
  // what does not come back. Sharp corners always lose a little, which the limit allows for.
  const disc = [];
  for (let b = -2; b <= 2; b++) for (let a = -2; a <= 2; a++) if (a * a + b * b <= 4) disc.push([a, b]);
  const at = (grid, i, j) => (i < 0 || j < 0 || i >= side || j >= side ? 0 : grid[j * side + i]);
  const eroded = new Uint8Array(side * side);
  for (let j = 0; j < side; j++) for (let i = 0; i < side; i++) eroded[j * side + i] = disc.every(([a, b]) => !at(ink, i + a, j + b)) ? 1 : 0;
  let closed = 0;
  let black = 0;
  let solid = 0;
  for (let j = 0; j < side; j++)
    for (let i = 0; i < side; i++) {
      if (solidAt[j * side + i]) solid++;
      if (ink[j * side + i]) black++;
      else if (!disc.some(([a, b]) => at(eroded, i + a, j + b) || i + a < 0 || j + b < 0 || i + a >= side || j + b >= side)) closed++;
    }
  const unit = STEP * STEP;
  return { closed: closed / unit, black: black / unit, solid: solid / unit, own };
}

// ---------------------------------------------------------------------------------------------
// 5. Likeness. An icon that reads as one of Biorouter's own signs, or as a stock sign every app
//    wears, is refused. So is a copy of one of Biorouter's own item icons, unless it is that item.
// ---------------------------------------------------------------------------------------------

// On a 24 unit grid, as Lucide draws them (components/icons/app-icons.tsx); only the shape matters.
const frame = 'M5 3H19A2 2 0 0 1 21 5V19A2 2 0 0 1 19 21H5A2 2 0 0 1 3 19V5A2 2 0 0 1 5 3Z';
const ring = 'M3 12a9 9 0 1 1 18 0a9 9 0 1 1-18 0Z';
const lockBody = 'M5 11H19A2 2 0 0 1 21 13V20A2 2 0 0 1 19 22H5A2 2 0 0 1 3 20V13A2 2 0 0 1 5 11Z';
// Each sign: its name, its lines, how near counts, the share of points that must agree, and where it
// is looked for: in the whole drawing only, also in its larger parts (PARTS), or also inside a frame
// (FRAMED). A tick on a clipboard is a checklist, so the state marks are never looked for in a frame;
// a lock on a card is still a lock.
const PARTS = 'parts';
const FRAMED = 'framed';
const SIGNS = [
  // What Biorouter says about an item: the lock above all, then a state.
  ['the Private lock', [lockBody, 'M7 11V7a5 5 0 0 1 10 0v4'], 0.08, 0.9, FRAMED],
  ['the Private lock', ['M12 22a6.5 6.5 0 1 0 0-13a6.5 6.5 0 1 0 0 13Z', 'M8 10.5V8a4 4 0 0 1 8 0v2.5'], 0.08, 0.9, FRAMED],
  ['the Private lock', [lockBody, 'M7 11V7a5 5 0 0 1 9.9-1'], 0.08, 0.9, FRAMED],
  ['the Private lock', [lockBody, 'M7 11V7a5 5 0 0 1 10 0v4', 'M12 15v3'], 0.08, 0.9, FRAMED],
  ['the Private lock', ['M12 2.5L20 5.5V12C20 17 16.5 20 12 21.5C7.5 20 4 17 4 12V5.5Z', 'M12 8.5a2 2 0 1 0 0 4a2 2 0 1 0 0-4Z', 'M12 12.5v3'], 0.055, 0.95, FRAMED],
  ['the warning mark', ['m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3', 'M12 9v4', 'M12 17h.01'], 0.08, 0.9, FRAMED],
  ['the warning mark', ['M8 2h8l6 6v8l-6 6H8l-6-6V8Z', 'M12 8v4', 'M12 16h.01'], 0.05, 0.95],
  ['the failed mark', [frame, 'm15 9-6 6', 'm9 9 6 6'], 0.05],
  ['the failed mark', [ring, 'm15 9-6 6', 'm9 9 6 6'], 0.05],
  ['the failed mark', ['M18 6 6 18', 'm6 6 12 12'], 0.06, 0.95, PARTS],
  ['the done mark', [frame, 'm9 12 2 2 4-4'], 0.05],
  ['the done mark', [ring, 'm9 12 2 2 4-4'], 0.05],
  ['the done mark', ['M20 6 9 17l-5-5'], 0.06, 0.95, PARTS],
  ['the attention mark', [frame, 'M12 8v4', 'M12 16h.01'], 0.05, 0.95],
  ['the attention mark', [ring, 'M12 8v4', 'M12 16h.01'], 0.05, 0.95],
  ['the attention mark', ['M12 4v10', 'M12 19.5h.01'], 0.06, 0.95, PARTS],
  ['the information mark', [frame, 'M12 16v-4', 'M12 8h.01'], 0.05, 0.95],
  ['the information mark', [ring, 'M12 16v-4', 'M12 8h.01'], 0.05, 0.95],
  ['the information mark', ['M12 10v10', 'M12 4.5h.01'], 0.06, 0.95, PARTS],
  // What Biorouter draws for "a skill", "an extension" and "a workflow" with no icon of its own.
  ['the mark of any skill', ['M7.5 3.5h9a4 4 0 0 1 4 4v9a4 4 0 0 1-4 4h-9a4 4 0 0 1-4-4v-9a4 4 0 0 1 4-4Z', 'M12.75 7 9 12.5h6L11.25 17']],
  ['the mark of any extension', ['M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z']],
  ['the mark of any workflow', ['M4 2.25h4A1.75 1.75 0 0 1 9.75 4v4A1.75 1.75 0 0 1 8 9.75H4A1.75 1.75 0 0 1 2.25 8V4A1.75 1.75 0 0 1 4 2.25Z', 'M16 2.25h4A1.75 1.75 0 0 1 21.75 4v4A1.75 1.75 0 0 1 20 9.75h-4A1.75 1.75 0 0 1 14.25 8V4A1.75 1.75 0 0 1 16 2.25Z', 'M16 14.25h4A1.75 1.75 0 0 1 21.75 16v4A1.75 1.75 0 0 1 20 21.75h-4A1.75 1.75 0 0 1 14.25 20v-4A1.75 1.75 0 0 1 16 14.25Z', 'M9.75 6h4.5M18 9.75v4.5']],
  // Biorouter's own mark: a B, or B and R, over its two bars.
  ['the Biorouter mark', ['M6 3.75V17.25M6 3.75H12A3 3 0 0 1 12 9.75H6M6 9.75H12.75A3.75 3.75 0 0 1 12.75 17.25H6', 'M4.5 21H12', 'M13.5 21H19.5'], 0.07, 0.9, FRAMED],
  ['the Biorouter mark', ['M6 3.75V16.5M6 3.75H12A3 3 0 0 1 12 9.75H6M6 9.75H12.75A3.375 3.375 0 0 1 12.75 16.5H6', 'M4.5 19.5H12V21.75H4.5Z', 'M13.5 19.5H19.5V21.75H13.5Z'], 0.07, 0.9, FRAMED],
  ['the Biorouter mark', ['M3.75 4.5V18M3.75 4.5H7.8A2.55 2.55 0 0 1 7.8 9.6H3.75M3.75 9.6H8.25A2.7 2.7 0 0 1 8.25 18H3.75', 'M13.5 4.5V18M13.5 4.5H17.55A2.55 2.55 0 0 1 17.55 10.5H13.5M16.5 10.5L20.25 18', 'M3.75 21H10.5', 'M13.5 21H20.25'], 0.07, 0.9, FRAMED],
  // Stock signs every app wears for itself. They say "software", not the work.
  ['a robot, a stock sign', ['M12 8V4H8', 'M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z', 'M2 14h2M20 14h2M15 13v2M9 13v2'], 0.06, 0.95, PARTS],
  ['a robot, a stock sign', ['M6 7.5h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z', 'M12 7.5V3.75', 'M9 12.75h.01M15 12.75h.01', 'M9 16.5h6'], 0.06, 0.95, PARTS],
  ['a robot, a stock sign', ['M6 9h12a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2Z', 'M12 9V5', 'M9 14h.01M15 14h.01'], 0.06, 0.9, FRAMED],
  ['a sparkle, a stock sign', ['M12 3l2.25 6.75L21 12l-6.75 2.25L12 21l-2.25-6.75L3 12l6.75-2.25Z'], 0.06, 0.95, FRAMED],
  ['a sparkle, a stock sign', ['M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z', 'M20 3v4', 'M22 5h-4', 'M4 17v2', 'M5 18H3'], 0.06, 0.95],
  ['a brain, a stock sign', ['M12 18V5', 'M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4', 'M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5', 'M17.997 5.125a4 4 0 0 1 2.526 5.77', 'M18 18a4 4 0 0 0 2-7.464', 'M19.967 17.483A4 4 0 1 1 12 18a4 4 0 1 1-7.967-.517', 'M6 18a4 4 0 0 1-2-7.464', 'M6.003 5.125a4 4 0 0 0-2.526 5.77'], 0.06],
  ['a code sign, a stock sign', ['m16 18 6-6-6-6', 'm8 6-6 6 6 6'], 0.05, 0.95, FRAMED],
  ['a code sign, a stock sign', ['M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5c0 1.1.9 2 2 2h1', 'M16 21h1a2 2 0 0 0 2-2v-5c0-1.1.9-2 2-2a2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1'], 0.05, 0.95, FRAMED],
  ['a code sign, a stock sign', ['m4 17 6-6-6-6', 'M12 19h8'], 0.05, 0.95, FRAMED],
];
const OUTLINE_POINTS = 160;
/** Evenly spaced points along every line, stretched to fill one square: a slim lock is a lock. A dot is the small ring it draws. */
function outline(parts) {
  const lines = parts.map((part) => {
    const length = part.slice(1).reduce((sum, p, i) => sum + Math.hypot(p[0] - part[i][0], p[1] - part[i][1]), 0);
    if (length >= LINE / 4) return { part, length };
    const [cx, cy] = part.reduce((sum, p) => [sum[0] + p[0] / part.length, sum[1] + p[1] / part.length], [0, 0]);
    const dot = Array.from({ length: 9 }, (_, k) => [cx + (LINE / 2) * Math.cos((k * Math.PI) / 4), cy + (LINE / 2) * Math.sin((k * Math.PI) / 4)]);
    return { part: dot, length: Math.PI * LINE };
  });
  const total = lines.reduce((sum, l) => sum + l.length, 0);
  if (!total) return [];
  const spacing = total / OUTLINE_POINTS;
  const points = [];
  for (const { part } of lines) {
    if (part.length === 1) points.push(part[0]);
    for (let i = 1; i < part.length; i++) {
      const [a, b] = [part[i - 1], part[i]];
      const steps = Math.max(1, Math.round(Math.hypot(b[0] - a[0], b[1] - a[1]) / spacing));
      for (let k = 0; k < steps; k++) points.push([a[0] + ((b[0] - a[0]) * k) / steps, a[1] + ((b[1] - a[1]) * k) / steps]);
    }
  }
  let [x0, x1, y0, y1] = [Infinity, -Infinity, Infinity, -Infinity];
  for (const [x, y] of points) [x0, x1, y0, y1] = [Math.min(x0, x), Math.max(x1, x), Math.min(y0, y), Math.max(y1, y)];
  const long = Math.max(x1 - x0, y1 - y0) || 1;
  const [w, h] = [Math.max(x1 - x0, long / 2), Math.max(y1 - y0, long / 2)]; // a thin drawing stays thin
  return points.map(([x, y]) => [(x - (x0 + x1) / 2) / w, (y - (y0 + y1) / 2) / h]);
}
/** How far apart two outlines are where they differ most, leaving out the worst tenth: 0 is the same. */
export function unlike(a, b) {
  const one = (from, to) => {
    const far = from.map((p) => {
      let best = Infinity;
      for (const q of to) best = Math.min(best, (p[0] - q[0]) ** 2 + (p[1] - q[1]) ** 2);
      return best;
    });
    far.sort((x, y) => x - y);
    return Math.sqrt(far[Math.floor(far.length * 0.9)]);
  };
  if (!a.length || !b.length) return Infinity;
  return Math.max(one(a, b), one(b, a));
}
const CELL = 0.035; // buckets for the nearest-point search, in the stretched square
/** The points of an outline in buckets, so "is any point within `near`" looks at a few buckets only. */
function bucket(points) {
  const grid = new Map();
  for (const p of points) {
    const key = (Math.floor(p[0] / CELL) + 64) * 256 + (Math.floor(p[1] / CELL) + 64);
    const list = grid.get(key);
    if (list) list.push(p);
    else grid.set(key, [p]);
  }
  return grid;
}
/** Exactly `one(from, to) < near` of `unlike`: at least nine in ten points have a neighbour nearer than `near`. */
function closeTo(from, grid, near, keep = 0.9) {
  const allowed = from.length - Math.floor(from.length * keep) - 1;
  const reach = Math.ceil(near / CELL);
  const limit = near * near;
  let missed = 0;
  for (const [x, y] of from) {
    const [ix, iy] = [Math.floor(x / CELL) + 64, Math.floor(y / CELL) + 64];
    let hit = false;
    for (let dx = -reach; dx <= reach && !hit; dx++)
      for (let dy = -reach; dy <= reach && !hit; dy++) {
        const list = grid.get((ix + dx) * 256 + iy + dy);
        if (list) for (const q of list) if ((x - q[0]) ** 2 + (y - q[1]) ** 2 < limit) { hit = true; break; }
      }
    if (!hit && ++missed > allowed) return false;
  }
  return true;
}
/** Whether two outlines are nearer than `near` in the sense of `unlike`, without measuring how near. */
export const alike = (a, b, near) => a.length > 0 && b.length > 0 && closeTo(a.shape ?? a, b.grid ?? bucket(b), near) && closeTo(b.shape ?? b, a.grid ?? bucket(a), near);
/** A reference: its name, outline, how near counts, and whether a copy is fine for one id. */
export const reference = (name, parts, near = 0.035, self, keep = 0.9, mode = 'whole') => {
  const shape = outline(parts);
  // Every part of a sign must be in the drawing (the ! of a warning, the hand of a clock), while the
  // drawing may carry a little of its own: so the sign's side asks more than the drawing's.
  return { name, shape, grid: bucket(shape), near, self, keep, whole: self === undefined ? 0.97 : keep, mode };
};
const parse24 = (paths) => paths.flatMap((d) => flatten(readPath(d)));
// A simple sign is told apart by a small part (the dot of a !, the hand of a clock), so nineteen
// points in twenty must agree with it, not nine in ten.
export const SIGN_REFERENCES = SIGNS.map(([name, paths, near, keep, mode]) => reference(name, parse24(paths), near, undefined, keep, mode));

/**
 * The pictures a drawing could be read as: the whole, every group of its parts that carries at least
 * half of its lines (a lock with a flourish is still a lock), and, for signs that stay themselves in a
 * frame, the same again with the frame taken away (a lock drawn on a card is still a lock).
 */
export function views(marks) {
  const all = marks.flatMap((m) => m.parts).map((part) => {
    const length = part.slice(1).reduce((sum, p, i) => sum + Math.hypot(p[0] - part[i][0], p[1] - part[i][1]), 0);
    const box = [Infinity, Infinity, -Infinity, -Infinity];
    for (const [x, y] of part) [box[0], box[1], box[2], box[3]] = [Math.min(box[0], x), Math.min(box[1], y), Math.max(box[2], x), Math.max(box[3], y)];
    return { parts: [part], length, box, center: [(box[0] + box[2]) / 2, (box[1] + box[3]) / 2] };
  });
  const subsets = (groups) => {
    // At most six groups: the smallest part joins the part nearest to it.
    while (groups.length > 6) {
      groups = [...groups].sort((a, b) => a.length - b.length);
      const [small, ...rest] = groups;
      const far = (g) => Math.hypot(g.center[0] - small.center[0], g.center[1] - small.center[1]);
      let near = 0;
      rest.forEach((g, i) => far(g) < far(rest[near]) && (near = i));
      rest[near] = { ...rest[near], parts: [...rest[near].parts, ...small.parts], length: rest[near].length + small.length };
      groups = rest;
    }
    const total = groups.reduce((sum, g) => sum + g.length, 0);
    const out = [];
    for (let pick = (1 << groups.length) - 1; pick > 0; pick--) {
      const chosen = groups.filter((_, i) => pick & (1 << i));
      if (pick === (1 << groups.length) - 1 || chosen.reduce((sum, g) => sum + g.length, 0) >= total * 0.5) out.push(outline(chosen.flatMap((g) => g.parts)));
    }
    return out;
  };
  // A frame: a closed part whose box holds every other part.
  const closed = (g) => Math.hypot(g.parts[0][0][0] - g.parts[0].at(-1)[0], g.parts[0][0][1] - g.parts[0].at(-1)[1]) < 0.01;
  const frames = all.filter((f) => all.length > 1 && closed(f) && all.every((g) => g === f || (g.box[0] >= f.box[0] - 0.01 && g.box[1] >= f.box[1] - 0.01 && g.box[2] <= f.box[2] + 0.01 && g.box[3] <= f.box[3] + 0.01)));
  const whole = subsets(all);
  return { whole: whole.slice(0, 1), parts: whole, framed: [...whole, ...frames.flatMap((f) => subsets(all.filter((g) => g !== f)))] };
}
/** The first reference the drawing reads as, or nothing. */
export function lookalike(marks, references, self) {
  const seen = views(marks);
  const ready = {};
  for (const mode of ['whole', 'parts', 'framed']) ready[mode] = seen[mode].filter((v) => v.length).map((shape) => ({ shape, grid: bucket(shape) }));
  for (const ref of references) {
    if (self !== undefined && ref.self === self) continue;
    for (const view of ready[ref.mode ?? 'whole']) if (closeTo(view.shape, ref.grid, ref.near, ref.keep) && closeTo(ref.shape, view.grid, ref.near, ref.whole)) return ref;
  }
  return null;
}
/** The points of a path, as the checks see it. */
export const partsOf = (d) => flatten(readPath(d));
export const outlineOf = (marks) => outline(marks.flatMap((m) => m.parts ?? flatten(readPath(m.d))));

// ---------------------------------------------------------------------------------------------
// 6. The whole check.
// ---------------------------------------------------------------------------------------------

/**
 * @param source the file, as bytes or a string
 * @param options.own   references of Biorouter's own item icons; a copy of one is refused
 * @param options.self  the id of the item being read, so its own compiled icon is not refused as a copy
 * @param options.listed references of listed icons; a near twin is a note, not a refusal
 * @returns {{ok: boolean, problems: string[], notes: string[], icon?: object, clean?: string, measured?: object}}
 * `icon` is what travels to the page: `{color, accents?, marks: [{d, stroke?, fill?}]}`, where stroke is
 * 0 (the line colour) and fill is 0 for the line colour or 1 and 2 for an accent.
 */
export function readIcon(source, options = {}) {
  try {
    return check(source, options);
  } catch (error) {
    if (error instanceof Refusal) return { ok: false, problems: [error.message], notes: [] };
    throw error;
  }
}
function check(source, { own = [], self, listed = [] }) {
  const problems = [];
  const notes = [];
  const done = () => {
    const shown = [...new Set(problems)];
    return { ok: false, problems: shown.length > LIMITS.problems ? [...shown.slice(0, LIMITS.problems), 'Fix these first: there may be more.'] : shown, notes };
  };
  const markup = readMarkup(asText(source));
  problems.push(...markup.problems);

  for (const [key, value] of markup.root) {
    if (!Object.hasOwn(ROOT, key)) problems.push(/^on/i.test(key) ? 'Remove the on... attributes from <svg>: an icon may not run anything.' : Object.hasOwn(WHY_ATTRIBUTE, key) ? WHY_ATTRIBUTE[key] : 'Remove the attributes Biorouter does not use from <svg>.');
    else if (ROOT[key] && !ROOT[key](value)) {
      const want = { xmlns: 'http://www.w3.org/2000/svg', fill: 'none', stroke: 'currentColor', 'stroke-width': '1.25', 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }[key];
      problems.push(`Write ${key}="${want}" on <svg>.`);
    }
  }
  const box = markup.root.get('viewBox');
  if (box === undefined || !/^[ \t\r\n]*0[ \t\r\n,]+0[ \t\r\n,]+16[ \t\r\n,]+16[ \t\r\n]*$/.test(box)) problems.push('Draw on a 16 by 16 grid: write viewBox="0 0 16 16".');

  const hex = (value) => {
    const text = value.trim().toLowerCase();
    if (/^#[0-9a-f]{6}$/.test(text)) return text;
    if (/^#[0-9a-f]{3}$/.test(text)) return '#' + [...text.slice(1)].map((c) => c + c).join('');
    return null;
  };
  const chosen = markup.root.get('color');
  const color = chosen === undefined ? null : hex(chosen);
  if (chosen === undefined) problems.push('Choose the tile colour: write color="#2a7d75", or any hex colour, on <svg>.');
  else if (!color) problems.push('Write color as a hex colour, such as #2a7d75.');

  const accents = [];
  const paint = (value, what) => {
    const text = value.trim();
    if (text === 'none') return undefined;
    if (/^currentcolor$/i.test(text)) return 0;
    const ownColor = hex(text);
    if (!ownColor) refuse(`Write ${what} as none, currentColor or a hex colour.`);
    if (!accents.includes(ownColor)) accents.push(ownColor);
    return accents.indexOf(ownColor) + 1;
  };

  if (!markup.shapes.length) problems.push('The icon is empty: draw something inside <svg>.');
  if (markup.shapes.length > LIMITS.shapes) problems.push(`The icon has ${markup.shapes.length} shapes. Keep it to ${LIMITS.shapes}, and aim for 2 to 5.`);
  const marks = [];
  for (const shape of markup.shapes.slice(0, LIMITS.shapes)) {
    try {
      const path = shapePath(shape);
      const fill = paint(shape.at.get('fill') ?? 'none', 'fill');
      const stroke = paint(shape.at.get('stroke') ?? 'currentColor', 'stroke');
      if (fill === undefined && stroke === undefined) refuse(`Remove the <${shape.element}> with no fill and no stroke: nobody can see it.`);
      if (stroke > 0) refuse('Give an accent colour to a small filled part, not to a line: a thin coloured line disappears at 16px.');
      marks.push({ path, parts: flatten(path), ...(stroke === undefined ? {} : { stroke }), ...(fill === undefined ? {} : { fill }) });
    } catch (error) {
      if (!(error instanceof Refusal)) throw error;
      problems.push(error.message);
    }
  }
  if (accents.length > LIMITS.accents) problems.push(`The icon uses ${accents.length} colours of its own. Keep it to ${LIMITS.accents} besides the tile colour.`);
  const count = marks.reduce((sum, m) => sum + m.path.length, 0);
  if (count > LIMITS.segments) problems.push(`The lines have ${count} points. Keep it under ${LIMITS.segments}: draw simpler curves.`);
  // Nothing below can help a file with a problem above, and the numbers below are bounded by it.
  if (problems.length || !marks.length) return done();

  const bounds = [Infinity, Infinity, -Infinity, -Infinity];
  for (const m of marks) for (const part of m.parts) for (const [x, y] of part) [bounds[0], bounds[1], bounds[2], bounds[3]] = [Math.min(bounds[0], x), Math.min(bounds[1], y), Math.max(bounds[2], x), Math.max(bounds[3], y)];
  const [from, to] = LIMITS.edge;
  if (!(bounds[0] >= from - 0.01 && bounds[1] >= from - 0.01 && bounds[2] <= to + 0.01 && bounds[3] <= to + 0.01)) {
    problems.push(`The drawing runs from ${tidy(Math.min(bounds[0], bounds[1]))} to ${tidy(Math.max(bounds[2], bounds[3]))}. Keep every line between ${from} and ${to}, so it has air in the tile.`);
    return done();
  }
  const span = Math.max(bounds[2] - bounds[0], bounds[3] - bounds[1]);
  if (span < LIMITS.span) problems.push(`The drawing is only ${tidy(span)} units across. Make it 11 to 13, as wide or tall as its neighbours.`);
  else if (span < LIMITS.fill) notes.push(`It is ${tidy(span)} units across, a little small beside its neighbours, which are 11 to 13.`);

  // The page receives every mark as one absolute path; it has to fit the page's own gate.
  const wire = marks.map((m) => writePath(m.path));
  if (wire.some((d) => d.length > LIMITS.wire || !WIRE_PATH.test(d))) problems.push('One shape has too many fine curves to send: draw simpler curves, or split it in two.');

  const weight = weigh(marks);
  const area = (Math.min(bounds[2] - bounds[0], 16) + LINE) * (Math.min(bounds[3] - bounds[1], 16) + LINE);
  const share = weight.black / area;
  if (weight.black < LIMITS.ink) problems.push('There is too little to see at 16px. Draw the thing itself with lines, not a few dots.');
  // The share of its own box only says something about a drawing with some width both ways.
  const thin = Math.min(bounds[2] - bounds[0], bounds[3] - bounds[1]) < 4;
  if (weight.closed > LIMITS.closed || (share > LIMITS.share && !thin && weight.solid <= LIMITS.solid && span >= LIMITS.span)) problems.push('At 16px the lines run together. Leave at least 2 units between lines, or take a shape out.');
  if (weight.solid > LIMITS.solid) problems.push('Too much of it is solid. Draw the outline, and fill only a small part.');
  marks.forEach((m, i) => m.fill > 0 && weight.own[i] < LIMITS.accentArea && problems.push('Make each coloured part bigger, at least a dot of radius 1: smaller ones disappear at 16px.'));
  // Likeness costs the most, so it is asked only of a drawing that is otherwise good.
  const like = problems.length ? null : lookalike(marks, [...SIGN_REFERENCES, ...own], self);
  if (like) problems.push(like.self === undefined ? `This looks like ${like.name}. Draw a thing from the work instead.` : `This looks like ${like.name}, one of Biorouter's own. Draw a thing from your own work instead.`);
  if (problems.length) return done();

  const drawn = hold(color, BANDS.tile);
  const held = accents.map((a) => hold(a, BANDS.accent));
  const measured = measureContrast(drawn, held);
  // The bands make both true for every hue; this is the guard if a theme moves.
  if (measured.line < 4.5) problems.push('Choose another tile colour: the lines are hard to see on it.');
  if (measured.accents.some((v) => v < 3)) problems.push('Choose another accent colour: it is hard to see on the tile.');
  if (problems.length) return done();
  const moved = (a, b) => Math.hypot(...oklab(a).map((v, i) => v - oklab(b)[i])) > 0.02; // a difference one can see
  if (moved(drawn, color)) notes.push(`The tile colour ${color} is drawn as ${drawn}, to sit with the others.`);
  accents.forEach((a, i) => moved(held[i], a) && notes.push(`The colour ${a} is drawn as ${held[i]}, so it shows on light and dark.`));
  if (marks.length > 6) notes.push(`It has ${marks.length} shapes. Most icons here have 2 to 5.`);
  if (listed.length) {
    const twin = lookalike(marks, listed.map((l) => ({ ...l, self: undefined })), undefined);
    if (twin) notes.push(`It looks a lot like the icon of ${twin.name}. Add the one detail that tells them apart.`);
  }

  const icon = { color: drawn, ...(held.length ? { accents: held } : {}), marks: marks.map(({ stroke, fill }, i) => ({ d: wire[i], ...(stroke === undefined ? {} : { stroke }), ...(fill === undefined ? {} : { fill }) })) };
  const name = (index) => (index === 0 ? 'currentColor' : accents[index - 1]);
  const clean = [
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="${color}" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">`,
    ...icon.marks.map((m) => `  <path d="${m.d}"${m.fill === undefined ? '' : ` fill="${name(m.fill)}"`}${m.stroke === undefined ? ' stroke="none"' : ''}/>`),
    '</svg>',
    '',
  ].join('\n');
  return { ok: true, problems, notes, icon, clean, measured: { ...weight, own: undefined, share, span, shapes: marks.length, points: count, contrast: measured, bounds } };
}

/**
 * An icon as the page receives it (the route, icons.json, a cache on disk), checked as if it were a file.
 * Anything not exactly the reader's own output is refused, so a swapped map shows only what a file could.
 */
export function readWireIcon(value, options = {}) {
  const no = (why) => ({ ok: false, problems: [why], notes: [] });
  if (!value || typeof value !== 'object' || Array.isArray(value)) return no('An icon is an object.');
  if (Object.keys(value).some((k) => !['color', 'accents', 'marks'].includes(k))) return no('An icon holds color, accents and marks only.');
  const { color, accents = [], marks } = value;
  if (typeof color !== 'string' || !WIRE_COLOR.test(color)) return no('An icon colour is a lower case hex colour.');
  if (!Array.isArray(accents) || accents.length > LIMITS.accents || accents.some((a) => typeof a !== 'string' || !WIRE_COLOR.test(a))) return no('Accents are up to two lower case hex colours.');
  if (!Array.isArray(marks) || !marks.length || marks.length > LIMITS.shapes) return no(`An icon has 1 to ${LIMITS.shapes} marks.`);
  const shapes = [];
  for (const m of marks) {
    if (!m || typeof m !== 'object' || Object.keys(m).some((k) => !['d', 'stroke', 'fill'].includes(k))) return no('A mark holds d, stroke and fill only.');
    if (typeof m.d !== 'string' || !WIRE_PATH.test(m.d)) return no('A mark is a plain absolute path.');
    if (m.stroke !== undefined && m.stroke !== 0) return no('A mark is stroked in the line colour or not at all.');
    if (m.fill !== undefined && !(m.fill === 0 || (Number.isInteger(m.fill) && m.fill >= 1 && m.fill <= accents.length))) return no('A mark is filled with the line colour or an accent.');
    if (m.stroke === undefined && m.fill === undefined) return no('A mark has a stroke or a fill.');
    shapes.push(`<path d="${m.d}"${m.fill === undefined ? '' : ` fill="${m.fill ? accents[m.fill - 1] : 'currentColor'}"`}${m.stroke === undefined ? ' stroke="none"' : ''}/>`);
  }
  const text = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="${color}" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">${shapes.join('')}</svg>`;
  const result = readIcon(text, options);
  if (!result.ok) return result;
  // Colours already held may move by one step of 8 bits when held again; anything more is not the reader's output.
  const step = (a, b) => rgb(a).every((v, i) => Math.abs(v - rgb(b)[i]) <= 1.5 / 255);
  const same = step(result.icon.color, color) && (result.icon.accents ?? []).length === accents.length && (result.icon.accents ?? []).every((a, i) => step(a, accents[i])) && result.icon.marks.every((m, i) => m.d === marks[i].d);
  return same ? { ...result, icon: value } : no('The icon is not in the form Biorouter writes.');
}

// ---------------------------------------------------------------------------------------------
// 7. A picture without a browser: 16, 36 and 56px, light above dark, at three times the size, with
//    the closest listed icons to its right so the maker can see what it will sit beside.
// ---------------------------------------------------------------------------------------------

export function sheet(icons, zoom = 3) {
  const rows = (Array.isArray(icons) ? icons : [{ icon: icons }]).map((row) => ({ ...row, all: [row.icon, ...(row.near ?? [])].map((i) => ({ ...i, parts: i.marks.map((m) => ({ ...m, parts: flatten(readPath(m.d)) })) })) }));
  const across = Math.max(...rows.map((r) => r.all.length));
  const [width, height] = [(196 + (across - 1) * 52) * zoom, 160 * rows.length * zoom];
  const pixels = Buffer.alloc(width * height * 3);
  rows.forEach((row, r) =>
    ['light', 'dark'].forEach((mode, half) => {
      const [ground, text] = FAMILIES.Parchment[mode];
      const top = (r * 2 + half) * 80;
      const spots = row.all.flatMap((icon, k) => {
        const { tile, ink, accents } = tileFor(icon.color, icon.accents ?? [], 'Parchment', mode);
        const colours = { tile, ink, accents, text };
        return k === 0
          ? [
              { x: 20, box: 0, size: 16, line: 1.25, plain: true, icon, ...colours },
              { x: 56, box: 36, size: 20, line: 1.25, icon, ...colours },
              { x: 112, box: 56, size: 28, line: 1.5, icon, ...colours },
            ]
          : [{ x: 196 + (k - 1) * 52, box: 36, size: 20, line: 1.25, icon, ...colours }];
      });
      for (let py = top * zoom; py < (top + 80) * zoom; py++)
        for (let px = 0; px < width; px++) {
          const [x, y] = [(px + 0.5) / zoom, (py + 0.5) / zoom - top];
          let color = rgb(ground);
          for (const s of spots) {
            if (x < s.x - 2 || x > s.x + Math.max(s.box, s.size) + 2) continue;
            if (s.box) {
              const [dx, dy] = [Math.abs(x - s.x - s.box / 2) - s.box / 2 + 6, Math.abs(y - 40) - s.box / 2 + 6];
              if (Math.hypot(Math.max(dx, 0), Math.max(dy, 0)) + Math.min(Math.max(dx, dy), 0) <= 6) color = rgb(s.tile);
            }
            const [ox, oy] = [s.box ? s.x + (s.box - s.size) / 2 : s.x, 40 - s.size / 2];
            const unit = s.size / GRID;
            const [gx, gy] = [(x - ox) / unit, (y - oy) / unit];
            if (gx < -1 || gy < -1 || gx > 17 || gy > 17) continue;
            const look = (index) => rgb(s.plain ? s.text : index ? s.accents[index - 1] : s.ink);
            for (const m of s.icon.parts) {
              if (m.fill !== undefined && inside(gx, gy, m.parts)) color = look(m.fill);
              if (m.stroke !== undefined) {
                let near = 99;
                for (const p of m.parts) for (let k = p.length > 1 ? 1 : 0; k < p.length; k++) near = Math.min(near, toSegment(gx, gy, p[Math.max(0, k - 1)], p[k]));
                const cover = Math.max(0, Math.min(1, (s.line / 2 - near * unit) * zoom + 0.5));
                const over = look(m.stroke);
                color = color.map((v, i) => v * (1 - cover) + over[i] * cover);
              }
            }
          }
          color.forEach((v, i) => (pixels[(py * width + px) * 3 + i] = Math.round(v * 255)));
        }
    }),
  );
  return png(width, height, pixels);
}
function png(width, height, pixels) {
  const table = Array.from({ length: 256 }, (_, n) => {
    for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
    return n >>> 0;
  });
  const chunk = (kind, data) => {
    const body = Buffer.concat([Buffer.from(kind), data]);
    let c = 0xffffffff;
    for (const b of body) c = table[(c ^ b) & 255] ^ (c >>> 8);
    const [size, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
    size.writeUInt32BE(data.length);
    sum.writeUInt32BE((c ^ 0xffffffff) >>> 0);
    return Buffer.concat([size, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const rows = Buffer.alloc((width * 3 + 1) * height);
  for (let y = 0; y < height; y++) pixels.copy(rows, y * (width * 3 + 1) + 1, y * width * 3, (y + 1) * width * 3);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

// ---------------------------------------------------------------------------------------------
// 8. Finding the icons: a file, a folder, a .zip or .brxt, a workflow. Never more than 4,097 bytes
//    of an icon are read, never through a link, never from anything but a plain file.
// ---------------------------------------------------------------------------------------------

const ICON = 'icon.svg';
/** A name that a person meant as icon.svg but is not exactly it. */
const almost = (name) => name !== ICON && name.normalize('NFKC').toLowerCase().replace(/[\s.:$]+$/u, '').replace(/::\$data$/i, '').replace(/[ı]/g, 'i') === ICON;

/** At most `limit` bytes of a plain file, or the reason it cannot be read. Links are never followed. */
export function readPlain(path, limit = LIMITS.bytes + 1) {
  let fd;
  try {
    fd = openSync(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
  } catch (error) {
    return { why: error.code === 'ELOOP' || error.code === 'EMLINK' ? 'is a link. Put the icon itself there, not a link to it.' : 'cannot be opened.' };
  }
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile()) return { why: 'is not a plain file.' };
    if (stat.nlink > 1) return { why: 'is linked from somewhere else. Put a copy of its own there.' };
    const bytes = Buffer.alloc(limit);
    let got = 0;
    for (let n; got < limit && (n = readSync(fd, bytes, got, limit - got, null)) > 0; ) got += n;
    return { bytes: bytes.subarray(0, got) };
  } finally {
    closeSync(fd);
  }
}

/** The entries of a .zip or .brxt: name, whether it is a link, and a reader that stops at `limit` bytes. */
function zipEntries(path) {
  const whole = readPlain(path, 64 * 1024 * 1024);
  if (!whole.bytes) return { why: whole.why };
  const z = whole.bytes;
  let end = -1;
  for (let i = z.length - 22; i >= Math.max(0, z.length - 22 - 65535); i--) if (z.readUInt32LE(i) === 0x06054b50) { end = i; break; }
  if (end < 0) return { why: 'is not a zip archive.' };
  const total = z.readUInt16LE(end + 10);
  let at = z.readUInt32LE(end + 16);
  const entries = [];
  for (let k = 0; k < total; k++) {
    if (at + 46 > z.length || z.readUInt32LE(at) !== 0x02014b50) return { why: 'is not a readable zip archive.' };
    const [method, size, nameLength, extra, comment, external, local] = [z.readUInt16LE(at + 10), z.readUInt32LE(at + 20), z.readUInt16LE(at + 28), z.readUInt16LE(at + 30), z.readUInt16LE(at + 32), z.readUInt32LE(at + 38), z.readUInt32LE(at + 42)];
    const raw = z.subarray(at + 46, at + 46 + nameLength);
    const name = raw.toString('utf8');
    const kind = (external >>> 16) & 0o170000;
    entries.push({
      name,
      ascii: raw.every((b) => b >= 32 && b < 127),
      link: kind === 0o120000,
      folder: name.endsWith('/') || kind === 0o040000,
      read: (limit) => {
        if (local + 30 > z.length || z.readUInt32LE(local) !== 0x04034b50) return null;
        const start = local + 30 + z.readUInt16LE(local + 26) + z.readUInt16LE(local + 28);
        const data = z.subarray(start, Math.min(z.length, start + size));
        if (method === 0) return data.subarray(0, limit);
        if (method !== 8) return null;
        try {
          return inflateRawSync(data, { maxOutputLength: limit });
        } catch (error) {
          return error.code === 'ERR_BUFFER_TOO_LARGE' ? Buffer.alloc(limit) : null;
        }
      },
    });
    at += 46 + nameLength + extra + comment;
  }
  return { entries };
}

/** The icon text of a workflow: the block under `icon: |`. */
function workflowIcon(text) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((l) => /^icon:/.test(l));
  if (start < 0) return null;
  if (!/^icon:[ \t]*\|[-+]?[ \t]*$/.test(lines[start])) return { why: 'Write the icon as a block: icon: | with the SVG lines indented below it.' };
  const body = [];
  let indent = null;
  for (const line of lines.slice(start + 1)) {
    if (!line.trim()) {
      body.push('');
      continue;
    }
    const own = /^[ ]*/.exec(line)[0].length;
    if (indent === null) indent = own;
    if (own < indent || own === 0) break;
    body.push(line.slice(indent));
  }
  return { text: body.join('\n').trim() + '\n' };
}

/** Every icon a path holds, with a label, and the notes about icons it should hold. */
export function findIcons(path) {
  const found = [];
  const notes = [];
  let stat;
  try {
    stat = lstatSync(path);
  } catch {
    return { found, notes: [`${path}: not found.`] };
  }
  if (stat.isDirectory()) {
    const walk = (folder, label, depth) => {
      let names;
      try {
        names = readdirSync(folder);
      } catch {
        return;
      }
      const here = names.includes(ICON);
      for (const name of names) if (almost(name)) notes.push(`${join(label, name)}: rename it icon.svg, exactly.`);
      if (here) {
        const got = readPlain(join(folder, ICON));
        found.push({ label: join(label, ICON), ...(got.bytes ? { bytes: got.bytes } : { why: `${join(label, ICON)} ${got.why}` }) });
      } else if (names.includes('SKILL.md') && depth === 0) notes.push(`${label}: has no icon.svg yet, so it shows a plain one.`);
      if (depth < 3) for (const name of names.sort()) if (!name.startsWith('.') && lstatSync(join(folder, name)).isDirectory()) walk(join(folder, name), join(label, name), depth + 1);
    };
    walk(path, basename(path), 0);
  } else if (/\.(zip|brxt)$/i.test(path)) {
    const zip = zipEntries(path);
    if (!zip.entries) return { found, notes: [`${path} ${zip.why}`] };
    const names = new Map();
    const collide = new Set();
    for (const e of zip.entries) {
      const key = e.name.replace(/\/$/, '').toLowerCase();
      if (names.has(key) && names.get(key) !== e.name) collide.add(key);
      names.set(key, e.name);
    }
    if (collide.size) notes.push(`${basename(path)}: two entries differ only in capital letters, so which one is installed depends on the computer. Keep one.`);
    for (const e of zip.entries) {
      const leaf = e.name.replace(/\/$/, '').split('/').pop();
      if (!e.ascii || leaf !== ICON) {
        if (almost(leaf) || (!e.ascii && /icon/i.test(leaf))) notes.push(`${basename(path)}: an entry is named almost but not exactly icon.svg. Rename it icon.svg.`);
        continue;
      }
      if (e.name.split('/').some((s) => s === '..' || s === '.')) {
        notes.push(`${basename(path)}: an icon.svg sits outside the package. Put it in the package's own folder.`);
        continue;
      }
      if (collide.has(e.name.replace(/\/$/, '').toLowerCase())) found.push({ label: e.name, why: `${e.name} has a twin that differs only in capital letters. Keep one.` });
      else if (e.link) found.push({ label: e.name, why: `${e.name} is a link. Put the icon itself there.` });
      else if (e.folder) found.push({ label: e.name, why: `${e.name} is a folder. icon.svg must be a file.` });
      else {
        const bytes = e.read(LIMITS.bytes + 1);
        found.push({ label: e.name, ...(bytes ? { bytes } : { why: `${e.name} cannot be read from the archive.` }) });
      }
    }
  } else if (/\.ya?ml$/i.test(path)) {
    const got = readPlain(path, 1024 * 1024);
    if (!got.bytes) return { found, notes: [`${path} ${got.why}`] };
    const block = workflowIcon(got.bytes.toString('utf8'));
    if (!block) notes.push(`${basename(path)}: has no icon yet, so it shows a plain one.`);
    else if (block.why) found.push({ label: basename(path), why: `${basename(path)}: ${block.why}` });
    else found.push({ label: basename(path), bytes: Buffer.from(block.text) });
  } else {
    const got = readPlain(path);
    found.push({ label: path, ...(got.bytes ? { bytes: got.bytes } : { why: `${path} ${got.why}` }) });
  }
  if (!found.length && !notes.length) notes.push(`${basename(path)}: no icon.svg found.`);
  return { found, notes: [...new Set(notes)] };
}

/** Icons to compare against, from a folder of <kind>/<id>/icon.svg, as references named by id. */
export function listedReferences(folder) {
  const out = [];
  for (const kind of ['skill', 'extension', 'workflow', 'builtin-skill', 'builtin-extension'])
    for (const id of (() => {
      try {
        return readdirSync(join(folder, kind));
      } catch {
        return [];
      }
    })()) {
      const got = readPlain(join(folder, kind, id, ICON));
      const result = got.bytes && readIcon(got.bytes);
      if (result?.ok) out.push({ ...reference(id, result.icon.marks.flatMap((m) => flatten(readPath(m.d))), 0.035, `${kind}:${id}`), icon: result.icon, kind });
    }
  return out;
}

const here = dirname(fileURLToPath(import.meta.url));
/** Where the app keeps Biorouter's own item icons, from this file. */
export const OWN_ICONS = join(here, '..', '..', '..', 'crates', 'biorouter', 'src', 'icons', 'builtin');
/**
 * Biorouter's own item icons (crates/biorouter/src/icons/builtin/{skills,extensions}/<id>.svg, with each
 * folder's names.json). A listed item that copies one is refused. An absent folder gives no references.
 */
export function ownReferences(folder = OWN_ICONS) {
  const out = [];
  for (const kind of ['skills', 'extensions']) {
    const names = (() => {
      const got = readPlain(join(folder, kind, 'names.json'), 64 * 1024);
      try {
        return got.bytes ? JSON.parse(got.bytes.toString('utf8')) : {};
      } catch {
        return {};
      }
    })();
    for (const file of (() => {
      try {
        return readdirSync(join(folder, kind)).filter((f) => f.endsWith('.svg'));
      } catch {
        return [];
      }
    })()) {
      const got = readPlain(join(folder, kind, file));
      const result = got.bytes && readIcon(got.bytes);
      const id = file.replace(/\.svg$/, '');
      if (result?.ok) out.push(reference(`the icon of ${names[id]?.[0] ?? id.replace(/[-_]/g, ' ')}`, result.icon.marks.flatMap((m) => flatten(readPath(m.d))), 0.035, `${kind === 'skills' ? 'skill' : 'extension'}:${id}`));
    }
  }
  return out;
}

function main(argv) {
  const value = (flag) => (argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : undefined);
  const picture = value('-o') ?? value('--output');
  const listedFolder = value('--listed');
  const self = value('--self');
  const skip = new Set([picture, listedFolder, self].filter(Boolean));
  const paths = argv.filter((a) => !a.startsWith('-') && !skip.has(a));
  if (!paths.length) {
    console.error('Usage: node landing/scripts/lib/icon-check.mjs <icon.svg | folder | .zip | .brxt | .yaml> ... [--json] [--write] [-o picture.png] [--listed folder] [--self kind:id]');
    return 2;
  }
  const own = ownReferences();
  const listed = listedFolder ? listedReferences(listedFolder) : [];
  let bad = 0;
  const shown = [];
  for (const path of paths) {
    const { found, notes } = findIcons(path);
    for (const note of notes) console.log(note);
    for (const item of found) {
      const result = item.bytes ? readIcon(item.bytes, { own, self, listed: listed.filter((l) => l.self !== self) }) : { ok: false, problems: [item.why], notes: [] };
      if (argv.includes('--json')) console.log(JSON.stringify(result.ok ? result.icon : { problems: result.problems }));
      else if (result.ok) {
        console.log(`${item.label}: good.`);
        for (const note of result.notes) console.log(`  ${note}`);
      } else {
        console.log(`${item.label}: not yet.`);
        for (const problem of result.problems) console.log(`  ${problem}`);
      }
      if (!result.ok) bad++;
      else {
        if (argv.includes('--write') && item.label === path && path.endsWith('.svg')) writeFileSync(path, result.clean);
        const near = listed
          .filter((l) => l.self !== self)
          .map((l) => ({ l, far: unlike(outlineOf(result.icon.marks), l.shape) }))
          .sort((a, b) => a.far - b.far)
          .slice(0, 3)
          .map(({ l }) => l.icon);
        shown.push({ icon: result.icon, near });
      }
    }
    if (!found.length) bad++;
  }
  if (picture && shown.length) {
    writeFileSync(picture, sheet(shown));
    console.log(`Picture: ${picture}${listed.length ? ' (to the right of each icon, the three listed icons closest to it)' : ''}`);
  }
  return bad ? 1 : 0;
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) process.exitCode = main(process.argv.slice(2));
