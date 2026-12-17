// The arithmetic of a figure: text, ticks, colours, label placement and what the pointer is near, with no DOM.
// Both renderers run this one file: Rust puts it into every HTML figure (without the word `export`), and the
// app's own charts import it. `S` is figure-style.json; `measure(text, size)` answers a width in px for plain
// text in the figure font. Every number here comes from `S`, so another style file is another look.
export const figureCore = (S, measure) => {
  const A = S.axis, P = S.marks;

  // Text. "log2", "x_{i}" and "m^{2}" become real subscripts and superscripts; a hyphen before a number or a log is a minus.
  const parts = (text) =>
    String(text)
      .replace(/(^|[\s(])-(?=[\d.]|log)/g, '$1−')
      .replace(/\blog(2|10)(?=\D|$)/g, 'log_{$1}')
      .split(/([_^]\{[^}]*\})/)
      .filter(Boolean)
      .map((p) => (/^[_^]\{/.test(p) ? { text: p.slice(2, -1), sub: p[0] === '_' ? 1 : -1 } : { text: p }));
  const widthOf = (text, size) => parts(text).reduce((w, p) => w + measure(p.text, p.sub ? size * 0.72 : size), 0);
  const wrap = (text, width, size, most = A.labelLines) => {
    const lines = [''];
    for (const word of String(text).split(/ +/)) {
      const next = lines.at(-1) ? lines.at(-1) + ' ' + word : word;
      if (!lines.at(-1) || widthOf(next, size) <= width) lines[lines.length - 1] = next;
      else lines.push(word);
    }
    return { lines, fits: lines.length <= most && lines.every((l) => widthOf(l, size) <= width) };
  };
  const namesFit = (names, band, size) => names.every((n) => wrap(n, band - A.nameGap, size).fits);
  // The angle names across the bottom are turned to so that neighbours `pitch` px apart clear each other: `axis.turn` (45°)
  // where that is enough, steeper up to 90° where they need it, null where even upright text would touch.
  const turnOf = (pitch, size) => {
    const s = (A.turnClear * size) / pitch;
    return s <= Math.sin((A.turn * Math.PI) / 180) ? A.turn : s <= 1 ? Math.ceil((Math.asin(s) * 180) / Math.PI) : null;
  };
  // Names stand under upright marks when they fit their band, or turned where they are short enough that turning costs the
  // plot little. A kind with a choice lays its marks on their side for the rest; no name is ever left out.
  const namesStand = (names, band, size) => namesFit(names, band, size) || (turnOf(band, size) != null && Math.max(...names.map((n) => widthOf(n, size))) <= A.turnedUpTo * size);
  // What a figure says where it prints only every nth of its names: never a name dropped without a word.
  const printedEvery = (every, what) => `Every ${['', '', 'second', 'third'][every] ?? every + 'th'} ${what} is printed, for room; reading a mark and the data give them all.`;
  // Labels that are one rising run ("12", "Week 12", "50 mg", "2024", "2024-03-01") are places on a scale, not names, and a
  // scale may print every nth. A word before the number counts only where it names a time or a dose: "Group 1" to
  // "Group 12" are names, each printed.
  const TIMES = /^(?:t|d|w|m|q|y|h|s|day|days|week|weeks|wk|wks|month|months|mo|year|years|yr|yrs|hour|hours|hr|hrs|minute|minutes|min|mins|second|seconds|sec|secs|visit|cycle|time|timepoint|passage|generation|round|session|age|dose|lap|stage)$/i;
  const runOf = (labels) => {
    const found = labels.map((t) => /^([^\d+-]*)([-+]?\d+(?:\.\d+)?)(\D*)$/.exec(String(t).trim())), days = labels.every((t) => /^\d{4}-\d\d(-\d\d)?$/.test(t));
    if (!labels.length || (!days && !found.every((m) => m && m[1] === found[0][1] && m[3] === found[0][3]))) return null;
    const word = days ? '' : found[0][1].trim().replace(/[\s:#.-]+$/, '');
    if (word && !TIMES.test(word)) return null;
    const at = days ? labels.map((t) => Date.parse(t) / 864e5) : found.map((m) => Number(m[2])), order = at.map((_, j) => j);
    if (!at.every((v, j) => Number.isFinite(v) && (!j || v > at[j - 1]))) return null;
    const plain = !days && !found[0][1] && !found[0][3], years = plain && at.every((v) => Number.isInteger(v) && v >= 1500 && v <= 2200);
    // Steps that multiply (1, 10, 100) would crowd at one end of a scale, so those stay evenly spaced.
    const some = at.filter((v, j) => j || v), grows = !days && some.length > 2 && some.every((v, j) => v > 0 && (!j || v >= 2.9 * some[j - 1]));
    return { labels, at: grows ? order : at, every: days || grows ? order : at, numbers: plain && !years && !grows };
  };

  // Numbers. Steps are 1, 2 or 5 times a power of ten, so a tick is never -3.68.
  // Making a formatter costs far more than using one, and a figure of 10,000 points uses it that often.
  const formatters = new Map();
  const format = (n, step = 0) => {
    const digits = step ? Math.min(6, Math.max(0, -Math.floor(Math.log10(step) + 1e-9))) : -1;
    if (!formatters.has(digits))
      formatters.set(digits, new Intl.NumberFormat('en-US', step ? { minimumFractionDigits: digits, maximumFractionDigits: digits } : { maximumSignificantDigits: 3 }));
    return formatters.get(digits).format(n === 0 ? 0 : n).replace('-', '−');
  };
  // At least three, since two do not show a scale: when the step gives fewer, the next finer one is taken if its
  // numbers fit. `room(text)` is the px one number needs along the axis.
  const STEPS = [0.1, 0.2, 0.5, 1, 2, 5, 10];
  const ticks = (min, max, length, every, room = () => 0) => {
    const raw = (max - min) / Math.max(3, Math.round(length / every)), ten = 10 ** Math.floor(Math.log10(raw));
    const at = (m) => {
      const step = Number((ten * m).toPrecision(12)), values = [];
      for (let i = Math.ceil(min / step - 1e-9); i * step <= max + step * 1e-9; i++) values.push(Number((i * step).toPrecision(12)));
      return { values, step, text: values.map((v) => format(v, step)) };
    };
    let k = STEPS.findIndex((m) => m >= 1 && m * ten >= raw * 0.75), got = at(STEPS[k]);
    while (got.values.length < 3 && k > 0) {
      const finer = at(STEPS[--k]);
      if ((finer.step / (max - min)) * length < Math.max(...finer.text.map(room))) break;
      got = finer;
    }
    // On an axis too short for its numbers, as beside long names on a phone, they take the next coarser step while two
    // remain: two numbers that can be read are better than three that touch.
    while (k < STEPS.length - 1 && (got.step / (max - min)) * length < Math.max(...got.text.map(room))) {
      const coarser = at(STEPS[++k]);
      if (coarser.values.length < 2) break;
      got = coarser;
    }
    return got;
  };
  const ticksAt = (values) => ({ values, step: 0, text: values.map((v) => format(v)) });
  const domain = (values, zero = false) => {
    let min = Infinity, max = -Infinity;
    for (const v of values) { if (v < min) min = v; if (v > max) max = v; }
    if (zero) { min = Math.min(0, min); max = Math.max(0, max); }
    if (min === max) { min -= Math.abs(min) * 0.1 || 1; max += Math.abs(max) * 0.1 || 1; }
    const pad = (max - min) * A.pad;
    return [zero && min === 0 ? 0 : min - pad, zero && max === 0 ? 0 : max + pad];
  };
  // One number of decimals for a table column, so its points line up.
  const places = (values) => Math.min(3, Math.max(0, ...values.map((v) => (String(Number((v ?? 0).toPrecision(3))).split('.')[1] || '').length)));

  // Size. One text size for everything in a plot: ticks, axis titles, key, names and the reading. It steps with the width,
  // and in the answer it is the size of the words around it (`places.chat`, which a reader merges into `S` first).
  const step = (steps, width) => (Array.isArray(steps) ? steps.find((t) => width <= (t.upTo ?? Infinity)).size : steps);
  const textSize = (width) => step(S.type.text, width);
  const titleSize = (width) => step(S.type.title ?? S.type.text, width);
  const height = (width) => Math.round(Math.min(S.size.maxHeight, Math.max(S.size.minHeight, width * S.size.aspect)));
  // More than 300 points also shrink on a narrow page, where they would otherwise close up.
  const diameter = (count, width = 720) => P.points.find((p) => count <= (p.upTo ?? Infinity)).diameter * (count > 300 && width < 480 ? P.narrowDense : 1);

  // Colour. Ramps are a straight line in OKLab; a label on a cell takes whichever of the two label inks reads better.
  // A script writes colour in many forms, and every one is read as #RRGGBB: #rgb, #rgba, #rrggbb and #rrggbbaa (the alpha
  // set aside, see `alphaOf`), rgb() and hsl() with commas or spaces, a CSS name, a figure variable (var(--fig-series-2),
  // whose value is the look's), what body() and dot() answer ({fill, stroke}), [r, g, b] (0 to 255, or 0 to 1) and a number
  // 0xRRGGBB. `colorOf` answers null for anything else; the helpers below never throw on one: they draw it in the house ink
  // and keep it in `strays()`, so a figure can say which colour it did not read.
  const CSS = Object.fromEntries('aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc bisque ffe4c4 black 000000 blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 cadetblue 5f9ea0 chartreuse 7fff00 chocolate d2691e coral ff7f50 cornflowerblue 6495ed cornsilk fff8dc crimson dc143c cyan 00ffff darkblue 00008b darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 darkkhaki bdb76b darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 darksalmon e9967a darkseagreen 8fbc8f darkslateblue 483d8b darkslategray 2f4f4f darkturquoise 00ced1 darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dodgerblue 1e90ff firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc ghostwhite f8f8ff gold ffd700 goldenrod daa520 gray 808080 green 008000 greenyellow adff2f honeydew f0fff0 hotpink ff69b4 indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa lavenderblush fff0f5 lawngreen 7cfc00 lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff lightgoldenrodyellow fafad2 lightgray d3d3d3 lightgreen 90ee90 lightpink ffb6c1 lightsalmon ffa07a lightseagreen 20b2aa lightskyblue 87cefa lightslategray 778899 lightsteelblue b0c4de lightyellow ffffe0 lime 00ff00 limegreen 32cd32 linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa mediumblue 0000cd mediumorchid ba55d3 mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee mediumspringgreen 00fa9a mediumturquoise 48d1cc mediumvioletred c71585 midnightblue 191970 mintcream f5fffa mistyrose ffe4e1 moccasin ffe4b5 navajowhite ffdead navy 000080 oldlace fdf5e6 olive 808000 olivedrab 6b8e23 orange ffa500 orangered ff4500 orchid da70d6 palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 purple 800080 rebeccapurple 663399 red ff0000 rosybrown bc8f8f royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 sandybrown f4a460 seagreen 2e8b57 seashell fff5ee sienna a0522d silver c0c0c0 skyblue 87ceeb slateblue 6a5acd slategray 708090 snow fffafa springgreen 00ff7f steelblue 4682b4 tan d2b48c teal 008080 thistle d8bfd8 tomato ff6347 turquoise 40e0d0 violet ee82ee wheat f5deb3 white ffffff whitesmoke f5f5f5 yellow ffff00 yellowgreen 9acd32'.match(/\S+ \S+/g).map((p) => p.split(' ')));
  const HEX6 = /^#[0-9a-f]{6}$/i, house = { vars: {}, ink: Object.values(S.families)[0]?.light?.ink ?? '#000000' }, strayed = new Set();
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const asHex = (rgb) => '#' + rgb.map((v) => Math.round(clamp(v, 0, 255)).toString(16).padStart(2, '0')).join('').toUpperCase();
  const argsOf = (t) => t.split(/[\s,/]+/).filter(Boolean);
  const hslHex = ([h, s, l]) => {
    const a = s * Math.min(l, 1 - l), f = (n) => { const k = (n + h / 30) % 12; return 255 * (l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1))); };
    return asHex([f(0), f(8), f(4)]);
  };
  const colorOf = (c, vars = house.vars, depth = 0) => {
    if (c == null || depth > 3) return null;
    if (typeof c === 'number') return Number.isInteger(c) && c >= 0 && c <= 0xffffff ? asHex([c >> 16, (c >> 8) & 255, c & 255]) : null;
    if (Array.isArray(c)) {
      const v = c.slice(0, 3);
      if (c.length < 3 || c.length > 4 || !v.every((n) => typeof n === 'number' && Number.isFinite(n))) return null;
      return asHex(v.every((n) => n >= 0 && n <= 1) ? v.map((n) => n * 255) : v);
    }
    if (typeof c === 'object') { for (const k of ['fill', 'color', 'stroke']) { const h = colorOf(c[k], vars, depth + 1); if (h) return h; } return null; }
    if (typeof c !== 'string') return null;
    const s = c.trim().toLowerCase();
    let m = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.exec(s);
    if (m) return '#' + (m[1].length <= 4 ? [...m[1].slice(0, 3)].map((d) => d + d).join('') : m[1].slice(0, 6)).toUpperCase();
    if ((m = /^var\(\s*(--[\w-]+)\s*(?:,(.*))?\)$/.exec(s))) return colorOf(vars[m[1]], vars, depth + 1) ?? colorOf(m[2], vars, depth + 1);
    if ((m = /^rgba?\((.*)\)$/.exec(s))) {
      const v = argsOf(m[1]).slice(0, 3).map((t) => (t.endsWith('%') ? parseFloat(t) * 2.55 : parseFloat(t)));
      return v.length === 3 && v.every(Number.isFinite) ? asHex(v) : null;
    }
    if ((m = /^hsla?\((.*)\)$/.exec(s))) {
      const [h, sat, l] = argsOf(m[1]), turn = { turn: 360, rad: 180 / Math.PI, grad: 0.9 }[/[a-z]+$/.exec(h ?? '')?.[0]] ?? 1;
      const v = [((parseFloat(h) * turn) % 360 + 360) % 360, parseFloat(sat) / 100, parseFloat(l) / 100];
      return v.every(Number.isFinite) ? hslHex([v[0], clamp(v[1], 0, 1), clamp(v[2], 0, 1)]) : null;
    }
    const w = s.replace(/[\s_-]/g, '').replace(/grey/g, 'gray');
    return CSS[w] ? '#' + CSS[w].toUpperCase() : ['currentcolor', 'inherit', 'ink'].includes(w) ? colorOf(vars['--fig-ink'] ?? house.ink, {}, depth + 1) : null;
  };
  // The transparency a colour was written with (#3b6fb680, rgba(...)), from 0 to 1; 1 when it says none.
  const alphaOf = (c) => {
    if (typeof c !== 'string') return Array.isArray(c) && c.length === 4 && c[3] >= 0 && c[3] <= 1 ? c[3] : 1;
    const s = c.trim().toLowerCase(), h = /^#(?:[0-9a-f]{3}([0-9a-f])|[0-9a-f]{6}([0-9a-f]{2}))$/.exec(s);
    if (h) return parseInt(h[1] ? h[1] + h[1] : h[2], 16) / 255;
    const m = /^(?:rgb|hsl)a?\((.*)\)$/.exec(s), a = m && argsOf(m[1])[3];
    const v = a == null ? NaN : a.endsWith('%') ? parseFloat(a) / 100 : parseFloat(a);
    return Number.isFinite(v) ? clamp(v, 0, 1) : 1;
  };
  // A colour as #RRGGBB, or the house ink for one that is not a colour, kept so the figure can name it.
  const toneOf = (c, vars = house.vars, ink = house.ink) => {
    if (typeof c === 'string' && HEX6.test(c)) return c;
    const h = colorOf(c, vars);
    if (h) return h;
    let said;
    try { said = typeof c === 'function' ? 'a function' : JSON.stringify(c) ?? String(c); } catch { said = Object.prototype.toString.call(c); } // a cycle or a BigInt
    strayed.add(said.slice(0, 40));
    return ink;
  };
  const strays = () => [...strayed];
  const dec = (v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  const enc = (v) => (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055);
  const linear = (c) => { const h = toneOf(c); return [1, 3, 5].map((i) => dec(parseInt(h.slice(i, i + 2), 16) / 255)); };
  const luminance = (h) => linear(h).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
  const contrast = (a, b) => { const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
  const lab = (h) => {
    const [r, g, b] = linear(h);
    const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b), m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b), s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
    return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
  };
  const mix = (from, to, t) => {
    const a = lab(from), b = lab(to), [L, M, N] = a.map((v, i) => v + (b[i] - v) * (Number.isFinite(t) ? t : 0));
    const l = (L + 0.3963377774 * M + 0.2158037573 * N) ** 3, m = (L - 0.1055613458 * M - 0.0638541728 * N) ** 3, s = (L - 0.0894841775 * M - 1.291485548 * N) ** 3;
    return '#' + [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s]
      .map((v) => Math.round(255 * enc(Math.min(1, Math.max(0, v)))).toString(16).padStart(2, '0')).join('').toUpperCase();
  };
  const isQuiet = (name) => S.quiet.includes(String(name).trim().toLowerCase());
  // One dash a line, k for the k-th series. Past the style's own (the tenth), the lines are gray, so each takes the
  // dashed patterns in turn and no two gray lines side by side look alike.
  const dashed = S.dash.filter(Boolean);
  const dashes = (n) => Array.from({ length: n }, (_, k) => (k < S.dash.length ? S.dash[k] : dashed[(k - S.dash.length) % dashed.length]));
  // Everything a figure needs to know about one theme family and mode. `place` is where the figure sits: the side
  // panel has its own ground, everywhere else the conversation's. The page itself is never painted; this is only
  // the colour that a label's edge, a box and a cell gap take so that they read as the ground behind them.
  const look = (family, mode, place = 'chat') => {
    const M = S.modes[mode], own = S.families[family] ?? S.families.parchment, F = own[mode];
    const ground = place === 'panel' ? F.panel : F.ground, same = (a, b) => String(a).toLowerCase() === String(b).toLowerCase();
    // The figure's variables, as the page sets them (--fig-ink, --fig-series-1...), so var(--fig-series-2) reads as this look's.
    const vars = Object.fromEntries([
      ...Object.entries({ ...F, ...M, ground }).filter(([k, v]) => typeof v === 'string' && ['ground', 'ink', 'muted', 'hairline', 'fill', 'focus', 'other', 'up', 'down'].includes(k)).map(([k, v]) => ['--fig-' + k, v]),
      ...M.series.map((c, i) => [`--fig-series-${i + 1}`, c]),
    ]);
    Object.assign(house, { vars, ink: F.ink });
    // Every helper below reads any colour a script writes in this look; one that is no colour is drawn in the ink.
    const tone = (c) => toneOf(c, vars, F.ink);
    const at = (hex) => M.series.findIndex((c) => same(c, hex));
    // The thin edge of a filled mark: its own hue, a step nearer the ink in light and the ground in dark.
    const edgeOf = (c) => { const hex = tone(c); return same(hex, M.other) || same(hex, M.otherPoint) || same(hex, M.otherArea) ? (mode === 'light' ? M.other : ground) : mix(hex, mode === 'light' ? F.ink : ground, P.edge[mode]); };
    // A line or a stroke of colour has no edge, so it takes the series' line value, which reaches 3:1 itself.
    const lineOf = (c) => { const hex = tone(c), i = at(hex); return i >= 0 ? M.lines?.[i] ?? hex : same(hex, M.up) ? M.upLine ?? hex : same(hex, M.down) ? M.downLine ?? hex : hex; };
    return {
      ...F, ...M, ground, font: own.font,
      edge: mode === 'light' ? F.ink : ground,
      edgeOf, lineOf,
      // Words in a series' colour: its line value, moved toward the ink until it reads as text.
      wordOf: (hex) => { const own = lineOf(hex); let c = own; for (let t = 1; contrast(c, ground) < 4.5 && t <= 10; t++) c = mix(own, F.ink, t / 10); return c; },
      // A quiet name never uses up a colour, so the group being shown is always the first one.
      colors: (names) => { let i = 0; return names.map((n) => (isQuiet(n) || i >= M.series.length ? M.other : M.series[i++])); }, // past the tenth, gray: a repeated hue would name two series alike
      ramp: (t) => mix(F.low, M.high, Math.min(1, Math.max(0, t))),
      diverge: (t) => mix(F.zero, t < 0 ? M.negative : M.positive, Math.min(1, Math.abs(t))),
      inkOn: (c) => { const hex = tone(c); return contrast(M.onFill[0], hex) >= contrast(M.onFill[1], hex) ? M.onFill[0] : M.onFill[1]; },
      // A point: its colour with the thin edge. The grey background group gets a lighter body and a grey edge.
      dot: (c) => { const color = tone(c); return same(color, M.other) ? { fill: M.otherPoint, stroke: mode === 'light' ? M.other : ground } : { fill: color, stroke: edgeOf(color) }; },
      // A bar: the hue a step nearer the ground, so a block is never louder than a line, and its edge. A slice or a
      // stacked layer (`wide`) is a field, a further step nearer, since it fills much of the plot.
      body: (c, wide = false) => { const color = tone(c); return same(color, M.other) ? { fill: M.otherArea, stroke: edgeOf(M.other), 'stroke-width': P.areaEdge } : { fill: mix(ground, color, (wide ? P.region ?? P.area : P.area)[mode]), stroke: edgeOf(color), 'stroke-width': P.areaEdge }; },
      // The same reading for a script's own colour: #RRGGBB in this look, or null.
      colorOf: (c) => colorOf(c, vars),
    };
  };

  // Placement.
  const box = (values) => {
    const v = [...values].sort((a, b) => a - b);
    const at = (p) => { const i = (v.length - 1) * p, k = Math.floor(i); return v[k] + (v[Math.min(k + 1, v.length - 1)] - v[k]) * (i - k); };
    const q1 = at(0.25), median = at(0.5), q3 = at(0.75), reach = 1.5 * (q3 - q1);
    return { values: v, q1, median, q3, low: v.find((x) => x >= q1 - reach), high: v.findLast((x) => x <= q3 + reach) };
  };
  // Points sit beside each other instead of jittering, at the largest size that stays within `room` px.
  const swarm = (groups, y, room) => {
    let d, out;
    for (const size of P.points) {
      d = size.diameter;
      let fits = true;
      out = groups.map((values) => {
        const put = [];
        for (const v of [...values].sort((a, b) => a - b)) {
          const py = y(v), near = put.filter((p) => Math.abs(p.y - py) < d);
          let dx = 0;
          for (let k = 1; near.some((p) => Math.hypot(p.dx - dx, p.y - py) < d * 0.98); k++) dx = (k % 2 ? 1 : -1) * Math.ceil(k / 2) * d * 0.25;
          const most = room / 2 - d / 2;
          if (Math.abs(dx) > most) { fits = false; dx = ((dx + most) % (2 * most)) - most; }
          put.push({ v, dx, y: py });
        }
        return put;
      });
      if (fits) break;
    }
    return { diameter: d, groups: out };
  };
  // Names at line ends, pushed apart by `gap` and kept above `bottom`. Adds `at` to each item.
  const spread = (items, gap, bottom) => {
    const put = items.map((it) => ({ ...it, at: it.y })).sort((a, b) => a.y - b.y);
    for (let i = 1; i < put.length; i++) put[i].at = Math.max(put[i].at, put[i - 1].at + gap);
    if (put.length && put.at(-1).at > bottom) { put.at(-1).at = bottom; for (let i = put.length - 2; i >= 0; i--) put[i].at = Math.min(put[i].at, put[i + 1].at - gap); }
    return put;
  };
  // Does a box [x0, y0, x1, y1] touch a segment? Tested along it, close enough for a label `pad` px off a line.
  const crosses = (b, [p, q], pad = 3) => {
    if (Math.max(p.x, q.x) <= b[0] - pad || Math.min(p.x, q.x) >= b[2] + pad || Math.max(p.y, q.y) <= b[1] - pad || Math.min(p.y, q.y) >= b[3] + pad) return false;
    const n = Math.max(2, Math.ceil(Math.hypot(q.x - p.x, q.y - p.y) / 3));
    for (let i = 0; i <= n; i++) { const x = p.x + ((q.x - p.x) * i) / n, y = p.y + ((q.y - p.y) * i) / n; if (x > b[0] - pad && x < b[2] + pad && y > b[1] - pad && y < b[3] + pad) return true; }
    return false;
  };
  const meets = (a, b, pad = 0) => a[0] < b[2] + pad && a[2] > b[0] - pad && a[1] < b[3] + pad && a[3] > b[1] - pad;
  // Names beside marks: at most `marks.namesUpTo`, highest first. Each takes the first of eight places that touches
  // no other mark, no line given in `avoid` (thresholds, links) and no name already placed; with none free the name
  // is left to the reading. `lines` is how many lines a name may wrap to inside `width`.
  const placeNames = (picks, marks, size, plot, avoid = {}) => {
    const { lines: segments = [], boxes = [], width = Infinity, most = P.namesUpTo ?? 8 } = avoid, taken = [...boxes], out = [];
    for (const m of picks) {
      if (out.length >= most) break;
      const text = wrap(m.name, width, size, 2).lines, w = Math.max(...text.map((t) => widthOf(t, size))), h = size * (1 + (text.length - 1) * S.type.lineHeight), g = (m.r ?? 4) + 4;
      const near = marks.filter((o) => o !== m && Math.abs(o.x - m.x) < w + g + (o.r ?? 3) + 4 && Math.abs(o.y - m.y) < 2 * h + g + (o.r ?? 3) + 4);
      const spots = [[g, -h / 2, 'start'], [-g, -h / 2, 'end'], [0, -g - h, 'middle'], [0, g, 'middle'], [g * 0.75, -g * 0.75 - h, 'start'], [-g * 0.75, -g * 0.75 - h, 'end'], [g * 0.75, g * 0.75, 'start'], [-g * 0.75, g * 0.75, 'end']];
      const spot = spots
        .map(([dx, dy, anchor]) => { const x = m.x + dx, top = m.y + dy, l = anchor === 'start' ? x : anchor === 'end' ? x - w : x - w / 2; return { name: m.name, lines: text, mark: m, x, y: top + size * 0.8, anchor, box: [l, top, l + w, top + h] }; })
        .find(({ box: b }) => b[0] > plot.left + 2 && b[2] < plot.right && b[1] > plot.top - size * 0.4 && b[3] < plot.bottom - 2
          && !taken.some((t) => meets(t, b, 3)) && !near.some((o) => meets([o.x - (o.r ?? 3), o.y - (o.r ?? 3), o.x + (o.r ?? 3), o.y + (o.r ?? 3)], b, 1.5))
          && !segments.some((s) => crosses(b, s)));
      if (spot) { taken.push(spot.box); out.push(spot); }
    }
    return out;
  };
  // How far apart rows of names down the side must stand so that no name reaches the next: every row is as tall as its
  // tallest pair of neighbours.
  const apartOf = (text, line) => { const halves = text.map((t) => (t.length * line) / 2); return Math.max(0, ...halves.map((half, i) => half + Math.max(halves[i - 1] ?? half, halves[i + 1] ?? half))); };
  // Names down the side wrap at a little over a third of the width. Where one would take more than two lines there, the
  // names take more of the width, while the plot keeps at least four times the text size (`room` is the width beside the
  // axis): as much as two lines each need, else as much as makes the rows least tall. One name of four lines would make
  // every row that tall, and twelve such rows are longer than an answer shows; at a phone's width two lines each are what
  // keep a dozen long names within it.
  const sideNames = (names, room, width, size, line) => {
    const at = (share) => names.map((n) => wrap(n, width * share, size).lines), lines = (text) => Math.max(...text.map((t) => t.length));
    const first = at(0.36), widest = (room - 4 * size) / width;
    if (lines(first) <= 2 || widest <= 0.36) return first;
    let best = first;
    for (let share = Math.min(0.38, widest); ; share = Math.min(widest, share + 0.02)) {
      const text = at(share);
      if (lines(text) <= 2) return text;
      if (apartOf(text, line) < apartOf(best, line)) best = text;
      if (share >= widest) return best;
    }
  };
  // Where both axes go. An axis is numbers ({domain, title, values}) or names ({names}, titled only where the names need it); names on y give bars on their side.
  // `left` is the least room beside the plot, for a table under it; the axis title stays by its numbers (`inset`).
  const layout = ({ width, height: tall, size, x, y, left: least = 0, right = 0 }) => {
    const line = size * S.type.lineHeight;
    const scale = (axis, length, every, room) => (axis.values && axis.values.length <= A.valuesUpTo ? ticksAt(axis.values) : ticks(...axis.domain, length, every, room));
    const xTitle = x.title ? wrap(x.title, width, size).lines : [], yTitle = y.title ? wrap(y.title, tall, size).lines : [];
    const yt = y.names ? { values: y.names.map((_, i) => i), text: sideNames(y.names, width - Math.max(right, 2) - (y.title ? yTitle.length * line + A.titleGap : 0) - A.tickGap - A.tick - 1, width, size, line) } : scale(y, tall - 4 * line, A.yEvery, () => line);
    const own = Math.ceil((y.title ? yTitle.length * line + A.titleGap : 0) + Math.max(0, ...yt.text.flat().map((t) => widthOf(t, size))) + A.tickGap + A.tick + 1);
    let left = Math.max(own, Math.ceil(least)), end = width - Math.max(right, 2);
    // Names across the bottom wrap into their band; when one still does not fit, they stay on one line and stagger over
    // two or three rows; when those touch too, every name is turned (`xTicks.turn`, in degrees) and ends under its tick. A
    // name on a names axis is never left out. `deep` is the room turned names take below the axis, and `grow` how much more
    // that is than one row of names: a page grows by it, so the plot keeps its height. `at` is where each upright name is
    // printed, kept inside the figure, and the check is made there, so a kind that forgot to check `namesFit` cannot print
    // two names over each other.
    const band = (end - left) / (x.names?.length || 1) - A.nameGap, crowded = !!x.names && !x.names.every((n) => wrap(n, band, size).fits);
    let levels = 1, xt, deep = 0;
    if (crowded) {
      const n = x.names.length, w = x.names.map((t) => widthOf(t, size)), at = w.map((wi, i) => Math.max(wi / 2, Math.min(width - wi / 2, left + ((i + 0.5) * (end - left)) / n)));
      const clear = (rows) => w.every((wi, b) => b < rows || at[b] - at[b - rows] >= (wi + w[b - rows]) / 2 + 10);
      levels = [2, 3].find(clear) ?? 0;
      const values = x.names.map((_, i) => i), text = x.names.map((t) => [t]);
      if (levels) xt = { values, text, dodge: values.map((i) => i % levels), at };
      else {
        // The first names run down to the left of their ticks, so the plot may start further in; twice, since that narrows the pitch.
        // Only where even upright names would touch is every nth printed, and the figure says so (`note`).
        let turn = 90, every = 1;
        const base = left;
        for (let k = 0; k < 2; k++) {
          const pitch = (end - left) / n, cos = Math.cos(((turn = turnOf(pitch, size) ?? 90) * Math.PI) / 180);
          every = turnOf(pitch, size) == null ? Math.ceil((A.turnClear * size) / pitch) : 1;
          left = Math.max(left, Math.ceil(Math.max(...w.map((wi, i) => (i % every ? 0 : wi * cos + size * 0.4 - (i + 0.5) * pitch)))));
        }
        // Long names turned less than upright run far to the left, and the room they take there can crowd them out. Hanging
        // straight down they take none, so where every name clears its neighbours at 90°, all of them are printed.
        if (every > 1 && (end - base) / n >= A.turnClear * size) [turn, every, left] = [90, 1, base];
        const r = (turn * Math.PI) / 180, kept = w.filter((_, i) => i % every === 0);
        deep = Math.ceil(Math.max(...kept) * Math.sin(r) + size * (0.8 * Math.cos(r) + 0.3));
        levels = 1; xt = { values, text: text.map((t, i) => (i % every ? [] : t)), turn };
        if (every > 1) Object.assign(xt, { every, note: printedEvery(every, 'name along the bottom') });
      }
    } else xt = x.names ? { values: x.names.map((_, i) => i), text: x.names.map((t) => wrap(t, band, size).lines) } : scale(x, end - left, A.xEvery, (t) => widthOf(t, size) + size * 0.75);
    if (!x.names && !right) end = Math.min(end, width - widthOf(xt.text.at(-1) ?? '', size) / 2);
    const rows = x.names ? (crowded ? levels : Math.max(...xt.text.map((t) => t.length))) : 1, under = deep || rows * line;
    const plot = { left, right: end, top: Math.ceil(size * 0.5), bottom: Math.floor(tall - (A.tick + A.tickGap + under + (x.title ? A.titleGap + xTitle.length * line : 0))) };
    const w = plot.right - plot.left, h = plot.bottom - plot.top;
    // Names down the side wrap too. `needs` is the height at which none of them reaches the next; a page grows to it.
    // A place on a names axis is a name or its number in the list, so a drawing may say either.
    const say = (n) => String(n).trim().toLowerCase(), nth = (names, v) => {
      if (typeof v !== 'string') return v;
      const exact = names.indexOf(v), k = exact < 0 ? names.findIndex((n) => say(n) === say(v)) : exact;
      return k < 0 ? NaN : k;
    };
    const apart = y.names ? apartOf(yt.text, line) : 0;
    const needs = y.names ? Math.ceil(tall - h + (apart + size * 0.25) * y.names.length) : 0;
    return {
      plot, line, needs, grow: deep ? Math.max(0, deep - line) : 0, inset: left - own, xTitle, yTitle, xTicks: xt, yTicks: yt, grid: !!A.grid && !x.names && !y.names,
      band: x.names ? w / x.names.length : y.names ? h / y.names.length : 0,
      x: x.names ? (v) => plot.left + ((nth(x.names, v) + 0.5) * w) / x.names.length : (v) => plot.left + ((v - x.domain[0]) / (x.domain[1] - x.domain[0])) * w,
      y: y.names ? (v) => plot.top + ((nth(y.names, v) + 0.5) * h) / y.names.length : (v) => plot.bottom - ((v - y.domain[0]) / (y.domain[1] - y.domain[0])) * h,
    };
  };

  // What the pointer and the keys reach. A mark is {x, y, r} or {box: [x0, y0, x1, y1]}, in px of the drawing.
  // The nearest mark within `reach` px of a point; inside a bar or a cell counts as on it. `free(m)` leaves marks out.
  const nearest = (marks, x, y, reach = P.hit / 2 + 2, free = () => true) => {
    let best = -1, d = reach;
    marks.forEach((m, i) => {
      if (!free(m)) return;
      const q = m.inside ? (m.inside(x, y) ? 0 : Infinity) : m.box ? (x >= m.box[0] && x <= m.box[2] && y >= m.box[1] && y <= m.box[3] ? 0 : Infinity) : Math.hypot(m.x - x, m.y - y) - (m.r > 8 ? m.r : 0);
      if (q < d) { d = q; best = i; }
    });
    return best;
  };
  // A mark in words: what the reading says, and what a question about it quotes.
  const told = (m) => [m.value, m.name].filter(Boolean).join(', ') || String(m.text ?? '').replace(/\n/g, ', ');
  // Where a label of `w` by `h` px goes beside the box `b` of what it reads: the place that hides least, never on `b`
  // itself. `hides(x, y, w, h)` scores a place; `kind` is 'up' for a bar, 'along' for a bar on its side, 'cell' for a cell
  // of a grid, which is read from just above or below it and never from a corner of the plot.
  const placeLabel = (w, h, b, { plot, width, size, hides = () => 0, kind, inside = false }) => {
    const g = 6, mid = (b[1] + b[3]) / 2, cx = (b[0] + b[2]) / 2;
    const near = kind === 'up' ? [[cx - w / 2, b[1] - h], [b[2] + g, b[1] - 3], [b[0] - g - w, b[1] - 3]] : kind === 'along' ? [[b[2] + g, mid - h / 2], [cx - w / 2, b[1] - h], [cx - w / 2, b[3]]]
      : kind === 'cell' ? [[cx - w / 2, b[1] - h - 2], [cx - w / 2, b[3] + 2], [b[2] + 2, mid - h / 2], [b[0] - 2 - w, mid - h / 2], [b[2] + 2, b[1] - h - 2], [b[0] - 2 - w, b[1] - h - 2], [b[2] + 2, b[3] + 2], [b[0] - 2 - w, b[3] + 2]]
      : [[b[2] + g, mid - h / 2], [b[0] - g - w, mid - h / 2], [cx - w / 2, b[1] - h], [cx - w / 2, b[3]], [b[0], b[1] - h], [b[2] - w, b[1] - h], [b[0], b[3]], [b[2] - w, b[3]]];
    if (inside) near.push([b[0] + 4, b[1] + 3], [b[2] - w - 4, b[1] + 3], [b[0] + 4, b[3] - h - 3], [b[2] - w - 4, b[3] - h - 3]);
    const far = kind === 'cell' ? [] : [[plot.right - w, plot.top], [plot.left + 8, plot.top], [plot.left + 8, plot.bottom - h - 4], [plot.right - w, plot.bottom - h - 4]];
    let best = near[0], low = Infinity, at = 0, hidden = 0;
    for (const [i, [x, y]] of [...near, ...far].entries()) {
      const nx = Math.min(width - w, Math.max(Math.min(plot.left + 4, width - w), x)), ny = Math.min(plot.bottom - h - 2, Math.max(-size * 0.4, y));
      if (!inside && nx < b[2] && nx + w > b[0] && ny < b[3] - 1 && ny + h > b[1] + 1) continue; // never on the mark being read
      const n = hides(nx, ny, w, h), cost = n * 4 + i * 1.5 + (i >= near.length ? 10 : 0);
      if (cost < low) { low = cost; best = [nx, ny]; at = i; hidden = n; }
    }
    // `far`: no place beside the mark was free; `hidden`: what the chosen place covers. A bar then reads inside its end.
    return Object.assign(best.map(Math.round), { far: at >= near.length, hidden });
  };
  // What a dragged stretch or patch holds, and how a question names it.
  const within = (marks, [x0, y0, x1, y1], free = () => true) => marks.filter((m) => free(m) && m.x >= x0 && m.x <= x1 && m.y >= y0 && m.y <= y1);
  const rangeWords = (inside, cursor) => {
    if (cursor) { const t = [...inside].sort((q, r) => q.x - r.x), a = t[0].at, b = t.at(-1).at; return (a === b ? a : `${a} to ${String(b).replace(/^\D+/, '')}`).toLowerCase(); }
    return inside.length === 1 ? 'this point' : `these ${format(inside.length, 1)} points`;
  };
  const question = (what, inside) => {
    const some = [...inside].sort((q, r) => (r.rank ?? 0) - (q.rank ?? 0)).slice(0, 20);
    return `Tell me about ${what}:\n${some.map(told).join('\n')}${inside.length > 20 ? `\nand ${format(inside.length - 20, 1)} more` : ''}`.slice(0, 1900);
  };

  return { parts, widthOf, wrap, namesFit, turnOf, namesStand, printedEvery, runOf, format, ticks, domain, places, textSize, titleSize, height, diameter, mix, contrast, colorOf, alphaOf, strays, isQuiet, dashes, look, box, swarm, spread, crosses, placeNames, layout, nearest, told, placeLabel, within, rangeWords, question };
};
