// The look layer: what a person or the model asks a figure to look like, beyond its default.
// No DOM and no dependency. Every renderer runs this one file: Rust puts it into each HTML figure
// (without the word `export`), the app's native charts import it, and Rust ports `check` for the tool result.
// `W` is look-words.json (the vocabulary), `S` figure-style.json (the default), `A` look-adapters.json (where each kind's marks are).
// A look is data: every value is parsed into a number, a closed word or a #rrggbb colour before anything is drawn.
export const lookLayer = (words, S, A = {}) => {
  // Tables are asked for words a person typed, so they answer only what they hold ("constructor" is no color).
  const bare = (o) => (o && typeof o === 'object' && !Array.isArray(o) ? Object.assign(Object.create(null), Object.fromEntries(Object.entries(o).map(([k, v]) => [k, bare(v)]))) : o);
  const W = bare(words);
  // Case is folded the way people type (ß is ss); an exact-case match still wins where two names differ only in case.
  const lower = (s) => String(s).trim().toLowerCase().replace(/ß/g, 'ss').replace(/[\s_]+/g, ' ');
  const LIM = W.limits;
  const clamp = (v, [a, b]) => Math.min(b, Math.max(a, v));
  // Names stay exact (a gene "<A>" or "HLA-DRB1*15:01" must still match); only control characters go. Every
  // place that shows a name writes it as text, never as markup.
  const plain = (s, most = 80) => String(s).replace(/[\u0000-\u001f\u007f]/g, '').trim().slice(0, most);
  const quote = (s) => `"${plain(s, 40)}"`;
  const listOf = (v) => (Array.isArray(v) ? v : v == null ? [] : [v]);

  // ---- Colour arithmetic (OKLab), enough to tune a word to the palette and keep it readable on the ground.
  const dec = (v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4), enc = (v) => (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055);
  const rgbOf = (h) => [1, 3, 5].map((i) => dec(parseInt(h.slice(i, i + 2), 16) / 255));
  const lab = (h) => {
    const [r, g, b] = rgbOf(h);
    const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b), m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b), s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
    return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
  };
  const lch = (h) => { const [L, a, b] = lab(h); return [L, Math.hypot(a, b), ((Math.atan2(b, a) * 180) / Math.PI + 360) % 360]; };
  const rgbFromLab = ([L, M, N]) => {
    const l = (L + 0.3963377774 * M + 0.2158037573 * N) ** 3, m = (L - 0.1055613458 * M - 0.0638541728 * N) ** 3, s = (L - 0.0894841775 * M - 1.291485548 * N) ** 3;
    return [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s];
  };
  const hexOf = (rgb) => '#' + rgb.map((v) => Math.round(255 * enc(Math.min(1, Math.max(0, v)))).toString(16).padStart(2, '0')).join('').toUpperCase();
  // The nearest colour inside sRGB with this lightness and hue: chroma comes down until it fits.
  const fromLch = (L, C, H) => {
    const t = (H * Math.PI) / 180;
    for (let c = C; ; c *= 0.94) { const rgb = rgbFromLab([L, c * Math.cos(t), c * Math.sin(t)]); if (c < 0.002 || rgb.every((v) => v > -1e-4 && v < 1 + 1e-4)) return hexOf(rgb); }
  };
  const lum = (h) => rgbOf(h).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
  const contrast = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
  // Lighter on a dark ground, darker on a light one, until the colour reads at `want`:1. Hue and chroma stay.
  const reach = (hex, ground, want = 3, light = lum(ground) < 0.18) => {
    if (contrast(hex, ground) >= want) return hex;
    const [L, C, H] = lch(hex), up = light ? 1 : -1;
    // White (L = 1) on white and black (L = 0) on black start just inside the range, so they move too.
    for (let l = clamp(L, [0.02, 0.99]); l >= 0.02 && l <= 0.99; l += up * 0.01) { const h = fromLch(l, C, H); if (contrast(h, ground) >= want) return h; }
    return up > 0 ? '#FFFFFF' : '#000000';
  };
  const mix = (a, b, t) => { const x = lab(a), y = lab(b); return hexOf(rgbFromLab(x.map((v, i) => v + (y[i] - v) * t))); };
  const hueGap = (a, b) => Math.abs(((a - b + 540) % 360) - 180);

  // ---- Words to values. Each parser answers a canonical value, or `null` and says why in `issues`.
  // Amounts: a bare number is absolute in the stated unit; "x1.5", "150%" and "twice" are times the default; "+2" adds to it.
  // "larger" and "a bit smaller" are times the default too, and step on from a size the figure already has (`step`).
  const unitPx = { px: 1, pt: 96 / 72, mm: 96 / 25.4, cm: 96 / 2.54, in: 96, '': 1 };
  const amount = (v, steps = W.steps, units = ['px', 'pt']) => {
    if (typeof v === 'number' && Number.isFinite(v)) return { abs: v };
    if (typeof v !== 'string') return null;
    const s = lower(v).replace(/^(make it |make them |a size of |size )/, '');
    if (/^(default|normal|original|reset|auto)$/.test(s)) return { reset: true };
    let m;
    if ((m = s.match(/^([+-])\s*(\d*\.?\d+)\s*(px|pt)?$/))) return { add: (m[1] === '-' ? -1 : 1) * Number(m[2]) * unitPx[m[3] || 'px'] };
    if ((m = s.match(/^(\d*\.?\d+)\s*(px|pt|mm|cm|in)?$/)) && (!m[2] || units.includes(m[2]))) return { abs: Number(m[1]) * unitPx[m[2] || 'px'], unit: m[2] };
    if ((m = s.match(/^(?:x|×|\*)\s*(\d*\.?\d+)$/) || s.match(/^(\d*\.?\d+)\s*(?:x|×|times)(?: (?:as \w+|bigger|larger|thicker|wider))?$/))) return { mul: Number(m[1]) };
    if ((m = s.match(/^(\d*\.?\d+)\s*%$/))) return { mul: Number(m[1]) / 100 };
    const words = { twice: 2, double: 2, doubled: 2, triple: 3, half: 0.5, halved: 0.5, quarter: 0.25 };
    for (const [w, k] of Object.entries(words)) if (new RegExp(`(^| )${w}( |$)`).test(s)) return { mul: k };
    const key = Object.keys(steps).filter((k) => s === k || s.endsWith(' ' + k) || s.startsWith(k + ' ') || s.includes(' ' + k + ' ')).sort((a, b) => b.length - a.length)[0];
    return key ? { mul: steps[key], ...(/er$/.test(key) && { step: true }) } : null;
  };
  // A bare number no size in px could mean (a text of 1.4) is times the default.
  const times = (a, under) => (a && a.abs > 0 && !a.unit && a.abs <= under ? { mul: a.abs } : a);
  const applyAmount = (a, base, range) => (a == null || base == null || a.reset ? base : clamp(a.abs ?? (a.add != null ? base + a.add : base * clamp(a.mul, LIM.multiplier)), range));
  // A later amount after an earlier one. A size said outright stands alone, so the same look sent again changes nothing; only
  // a word that compares ("larger") goes on from the size there is. `base` is the default in px, where it is known.
  const composeAmount = (old, next, base) => {
    if (!old || !next.step || old.reset) return next;
    if (old.abs != null) return { abs: old.abs * next.mul };
    const from = old.mul ?? (base ? (base + old.add) / base : null);
    return from == null ? next : { mul: clamp(from * next.mul, LIM.multiplier) };
  };
  const amountText = (a) => (a.reset ? 'default' : a.abs != null ? (a.unit && a.unit !== 'px' ? Number((a.abs / unitPx[a.unit]).toFixed(2)) + a.unit : Number(a.abs.toFixed(2))) : a.mul != null ? 'x' + Number(a.mul.toFixed(3)) : (a.add >= 0 ? '+' : '') + Number(a.add.toFixed(2)));

  // Colours. Plain words (green, light blue, navy) take the palette's own tuned version in each mode;
  // a CSS name, a brand name and a hex are exact; {light, dark} pins each mode; "lighter" shifts what is there.
  const shadeOf = (words) => words.reduce((s, w) => s + (W.shadeWords[w] ?? 0), 0);
  const color = (v) => {
    if (v && typeof v === 'object' && !Array.isArray(v) && ('light' in v || 'dark' in v)) {
      const light = color(v.light ?? v.dark), dark = color(v.dark ?? v.light);
      return light && dark ? { pair: { light, dark }, said: `{light, dark}` } : null;
    }
    if (typeof v !== 'string') return null;
    const s = lower(v).replace(/^(make it |in |colou?r )/, '');
    let m;
    if ((m = s.match(/^#([0-9a-f]{3})$/))) return { exact: '#' + [...m[1]].map((c) => c + c).join('').toUpperCase(), said: v };
    if ((m = s.match(/^#([0-9a-f]{6})([0-9a-f]{2})?$/))) return { exact: '#' + m[1].toUpperCase(), ...(m[2] && { alpha: parseInt(m[2], 16) / 255 }), said: v };
    if ((m = s.match(/^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*(?:,\s*(\d*\.?\d+)\s*)?\)$/))) return { exact: '#' + m.slice(1, 4).map((n) => Math.min(255, +n).toString(16).padStart(2, '0')).join('').toUpperCase(), ...(m[4] && { alpha: clamp(+m[4], [0, 1]) }), said: v };
    if (W.brands[s]) return { exact: W.brands[s].toUpperCase(), said: v };
    if (['none', 'transparent', 'no', 'off'].includes(s)) return { none: true, said: v };
    // "default" takes back a colour an earlier look set.
    if (['default', 'normal', 'original', 'reset', 'auto'].includes(s)) return { reset: true, said: 'default' };
    let shade = 0, t = s;
    for (const [re, k] of [[/\b(slightly|a bit|a little|somewhat|a touch) (lighter|darker)\b/, 0.05], [/\b(much|far|a lot) (lighter|darker)\b/, 0.2]]) { const m2 = t.match(re); if (m2) { shade += (m2[2] === 'lighter' ? 1 : -1) * k; t = t.replace(re, ' '); } }
    const words = t.replace(/-/g, ' ').split(' ').filter(Boolean).map((w) => (w === 'gray' ? 'grey' : w));
    shade += shadeOf(words.filter((w) => w in W.shadeWords));
    const rest = words.filter((w) => !(w in W.shadeWords) && !['slightly', 'a', 'bit', 'little', 'more', 'shade', 'of', 'colour', 'color', 'tone', 'ish'].includes(w));
    if (rest.length === 0 && shade) return { shade, said: v };
    const word = rest.join(' ') || (words.length === 1 ? words[0] : ''), role = W.roles[word];
    if (role) return { role, shade, said: v };
    if (W.hues[word] != null) return { hue: W.hues[word], light: W.hueLight[word], ...(W.hueChroma[word] != null && { chroma: W.hueChroma[word] }), shade: shade + (W.hueShade[word] ?? 0), said: v };
    if (W.css[word.replace(/ /g, '')]) return { exact: W.css[word.replace(/ /g, '')], said: v };
    return null;
  };
  const shape = (v) => {
    if (typeof v !== 'string' && typeof v !== 'number') return null;
    let s = lower(v), hollow = false;
    if (/^(hollow|open|empty|unfilled) /.test(s) || /[- ](open|hollow|empty)$/.test(s)) { hollow = true; s = s.replace(/^(hollow|open|empty|unfilled) |[- ](open|hollow|empty)$/g, ''); }
    if (s === 'pch ' + s.slice(4)) s = s.slice(4);
    const name = W.shapes.includes(s) ? s : W.shapeWords[s] ?? W.shapeWords[s.replace(/s$/, '')] ?? (W.shapes.includes(s.replace(/s$/, '')) ? s.replace(/s$/, '') : null);
    return name ? { shape: name, ...(hollow && { hollow: true }) } : null;
  };
  const dash = (v) => {
    if (typeof v === 'boolean') return v ? W.dashes.dashed : '';
    const s = lower(v);
    if (s in W.dashes) return W.dashes[s];
    if (W.dashWords[s]) return W.dashes[W.dashWords[s]];
    const n = s.split(/[ ,]+/).map(Number);
    return n.length >= 2 && n.length <= 6 && n.every((x) => x >= 0.5 && x <= 24) ? n.join(' ') : null;
  };
  const opacity = (v) => {
    if (typeof v === 'number') return { abs: clamp(v > 1 ? v / 100 : v, LIM.opacity) };
    const s = lower(v);
    if (/^(opaque|solid|full|not transparent|no transparency)$/.test(s)) return { abs: 1 };
    if (/^(less transparent|more solid|more opaque|stronger)$/.test(s)) return { mul: 1.5, step: true };
    if (/^(slightly |a bit |a little )?(more )?(transparent|see through|translucent|faint|faded|lighter)$/.test(s)) return { mul: /slightly|a bit|a little/.test(s) ? 0.8 : 0.55, ...(/ |lighter/.test(s.replace('see through', '')) && { step: true }) };
    const a = amount(s.replace(/%$/, '') + (s.endsWith('%') ? '%' : ''), {});
    return a?.mul != null ? a : a?.abs != null ? { abs: clamp(a.abs > 1 ? a.abs / 100 : a.abs, LIM.opacity) } : null;
  };

  // ---- Keys. Names are forgiving (aliases, any case); a key nobody knows is said and skipped.
  const keyOf = (k, known, aliases) => { const s = String(k); if (known.includes(s)) return s; const t = Object.keys(aliases).find((a) => a.toLowerCase() === s.toLowerCase()); return t ? aliases[t] : known.find((n) => n.toLowerCase() === s.toLowerCase()) ?? null; };
  const markTypeOf = (s) => {
    const t = lower(s);
    const table = { point: ['point', 'points', 'dot', 'dots', 'circle', 'circles', 'marker', 'markers', 'symbols', 'genes', 'samples'], line: ['line', 'lines', 'curve', 'curves', 'trace', 'traces'], bar: ['bar', 'bars', 'column', 'columns'], area: ['area', 'areas', 'band', 'bands', 'fill'], box: ['box', 'boxes', 'boxplot', 'boxplots', 'whisker', 'whiskers'], name: ['name', 'names', 'label', 'labels', 'annotation', 'annotations', 'gene names', 'point labels'], rule: ['rule', 'rules', 'threshold', 'thresholds', 'threshold lines', 'cutoff', 'cutoffs', 'reference line', 'reference lines', 'dashed lines'], cell: ['cell', 'cells', 'tile', 'tiles', 'square', 'squares'], node: ['node', 'nodes'], edge: ['edge', 'edges', 'link', 'links', 'connections'], slice: ['slice', 'slices', 'wedge', 'wedges', 'segment', 'segments', 'sector', 'sectors'], region: ['region', 'regions', 'country', 'countries', 'state', 'states', 'counties'], word: ['word', 'words'], task: ['task', 'tasks'], step: ['step', 'steps', 'period', 'periods'], event: ['event', 'events'], censor: ['censor', 'censors', 'censor mark', 'censor marks', 'censor ticks', 'censored'], error: ['error', 'errors', 'error bar', 'error bars', 'errorbar', 'errorbars'], raw: ['raw', 'raw point', 'raw points', 'raw value', 'raw values', 'raw data', 'data points', 'observation', 'observations', 'replicate', 'replicates', 'individual points', 'individual values'], risk: ['risk', 'at risk', 'risk table', 'at risk table', 'number at risk', 'numbers at risk'], arc: ['arc', 'dial', 'gauge arc'], title: ['title', 'heading', 'figure title'], axis: ['axis', 'axes', 'axis title', 'axis titles', 'axis label', 'axis labels'], tick: ['tick', 'ticks', 'tick label', 'tick labels', 'numbers', 'axis numbers'], key: ['key', 'legend', 'keys'], caption: ['caption', 'note', 'notes', 'footnote'] };
    return Object.keys(table).find((k) => table[k].includes(t)) ?? null;
  };
  const CAN = {
    point: ['color', 'size', 'shape', 'hollow', 'opacity', 'edge', 'label', 'hidden', 'order', 'ring', 'key'],
    line: ['color', 'width', 'dash', 'opacity', 'label', 'hidden', 'order', 'key'],
    bar: ['color', 'size', 'opacity', 'edge', 'label', 'hidden', 'ring', 'hollow', 'key'],
    area: ['color', 'opacity', 'hidden', 'key'],
    box: ['color', 'width', 'opacity', 'hidden'],
    name: ['color', 'size', 'hidden', 'label'],
    rule: ['color', 'width', 'dash', 'opacity', 'hidden'],
    cell: ['color', 'opacity', 'ring', 'label', 'hidden'],
    node: ['color', 'size', 'shape', 'hollow', 'opacity', 'edge', 'label', 'hidden', 'ring', 'key'],
    edge: ['color', 'width', 'dash', 'opacity', 'label', 'hidden'],
    slice: ['color', 'opacity', 'label', 'hidden', 'ring', 'key'],
    region: ['color', 'edge', 'opacity', 'label', 'hidden'],
    word: ['color', 'size', 'hidden'],
    text: ['color', 'size', 'hidden'],
    panel: [],
    task: ['color', 'label', 'hidden', 'ring'],
    step: ['color', 'label', 'hidden', 'ring'],
    event: ['color', 'label', 'hidden', 'ring'],
    censor: ['color', 'size', 'shape', 'opacity', 'hidden'],
    error: ['color', 'width', 'opacity', 'hidden'],
    raw: ['color', 'size', 'shape', 'hollow', 'opacity', 'edge', 'hidden'],
    risk: ['color', 'size', 'hidden'],
    arc: ['color', 'width', 'opacity'],
    threshold: ['color', 'hidden'],
    column: ['color', 'hidden', 'label', 'order'],
    title: ['color', 'size', 'hidden', 'label'], axis: ['color', 'size', 'hidden'], tick: ['color', 'size', 'hidden'], key: ['size', 'hidden'], caption: ['size', 'hidden'],
  };
  // Strokes and text, which have no fill to carry an edge, and the filled marks drawn a step nearer the ground than their color.
  const THIN = ['line', 'rule', 'edge', 'link', 'name', 'title', 'axis', 'tick', 'error', 'raw', 'risk'], BODY = { bar: 'area', box: 'region', area: 'region', slice: 'region' };
  // The mark type a word names in this kind: a bar chart's points are its raw ones, its whiskers are error bars, and a
  // plot's edges are its links. `has` says whether the figure has a type.
  const typeIn = (has, s) => { const t = markTypeOf(s), other = { raw: 'point', point: 'raw', box: 'error', edge: 'link' }[t]; return other && !has(t) && has(other) ? other : t; };
  // A word that means the same thing for a mark that has no such property: "bigger lines" are thicker.
  const SAME = { error: { size: 'width' }, line: { size: 'width' }, rule: { size: 'width' }, edge: { size: 'width' }, link: { size: 'width' }, box: { size: 'width' }, title: { width: 'size' }, axis: { width: 'size' }, tick: { width: 'size' }, name: { width: 'size' }, risk: { width: 'size' } };

  // ---- normalize: a raw look (object, JSON text, or a bare list of rules) to its canonical form plus issues.
  // A look the model or a stored record sends may be anything: a cycle, a getter that throws, nesting past any use.
  // It is copied into plain data first (depth 8, 2,000 entries); what cannot be copied leaves the default in place.
  const plainData = (o) => {
    let n = 0;
    const copy = (x, d) => {
      if (++n > 2000 || d > 8) throw new Error('deep');
      if (x == null || typeof x === 'number' || typeof x === 'boolean') return x;
      if (typeof x === 'string') return x.slice(0, 2000);
      if (Array.isArray(x)) return x.slice(0, 256).map((y) => copy(y, d + 1));
      if (typeof x === 'object') { const out = {}; for (const k of Object.keys(x).slice(0, 64)) if (k !== '__proto__') out[k] = copy(x[k], d + 1); return out; }
      return undefined;
    };
    return copy(o, 0);
  };
  const isDefaultWord = (v) => v === null || (typeof v === 'string' && /^(default|normal|original|reset|auto)$/.test(lower(v)));
  // Which way bars run, from a word or a short request ("vertical", "make the bars horizontal", "turn the chart sideways"):
  // one way, and every other word one that only says what is turned. Anything else reads as no way at all. Rust has the same.
  const BAR_WAYS = { upright: ['upright', 'vertical', 'vertically', 'standing', 'stand', 'up', 'column', 'columns'], sideways: ['sideways', 'horizontal', 'horizontally', 'side', 'lying', 'flat'] };
  const BAR_FILLER = ['make', 'the', 'bars', 'bar', 'chart', 'charts', 'graph', 'plot', 'figure', 'turn', 'rotate', 'flip', 'it', 'a', 'lay', 'on', 'its', 'their', 'them', 'put', 'draw', 'show', 'set', 'please', 'be', 'to', 'run', 'should', 'with', 'so', 'they', 'are', 'in'];
  const barsOf = (v) => {
    if (typeof v !== 'string') return null;
    let way = null;
    for (const word of lower(v).split(/[^a-z]+/).filter(Boolean)) {
      const here = Object.keys(BAR_WAYS).find((w) => BAR_WAYS[w].includes(word));
      if (here && way && here !== way) return null;
      if (here) way = here;
      else if (!BAR_FILLER.includes(word)) return null;
    }
    return way;
  };
  // One look that works, given with whatever could not be read, so the next call lands.
  const EXAMPLE = '{"text": "larger", "only": {"top": 2}, "rules": [{"marks": "TP53", "color": "navy"}]}';
  // Where the model finds every word a look takes.
  const EVERY_WORD = 'describe_figure with look: true lists every word';
  // Names a model gives the marks of a rule.
  const SELECTORS = ['marks', 'mark', 'select', 'selector', 'target', 'targets', 'match', 'which', 'for', 'on', 'apply_to', 'applyTo', 'where_marks'];
  // A key that names marks the way a model writes one ("error_bars", "errorBars", "error-bars"), with the change after it
  // where one is written ("error_bar_width"): the mark word and the change's name. Rust has the same.
  const markKey = (k) => {
    const words = lower(String(k).replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/-/g, ' ')).split(' ').filter(Boolean), whole = words.join(' ');
    if (markTypeOf(whole)) return { word: whole };
    for (let cut = words.length - 1; cut >= 1; cut--) {
      const head = words.slice(0, cut).join(' ');
      if (!markTypeOf(head)) continue;
      const change = [words.slice(cut).join(' '), words.slice(cut).join('')].find((n) => keyOf(n, W.keys.set, W.keys.setAliases));
      if (change) return { word: head, change };
    }
    return null;
  };
  // What a bare value given to a mark word changes, where that is plain: false hides the marks, a size word or a number
  // sizes them, a color word colors them, a dash or a shape word draws them so. Null where it is not plain, or the marks
  // take no such change.
  const HIDE = ['hide', 'hidden', 'none', 'off', 'no', 'remove', 'invisible'], SHOW = ['show', 'shown', 'on', 'yes', 'visible'];
  const markChange = (mark, v) => {
    const can = CAN[mark];
    if (!can) return null;
    const sized = ['size', 'width'].find((k) => can.includes(k));
    let key = null, value = v;
    if (typeof v === 'boolean') { key = 'hidden'; value = !v; }
    else if (typeof v === 'number' && Number.isFinite(v)) key = sized;
    else if (typeof v === 'string') {
      const w = lower(v), c = color(v);
      if (HIDE.includes(w)) { key = 'hidden'; value = true; }
      else if (SHOW.includes(w)) { key = 'hidden'; value = false; }
      else if (isDefaultWord(v)) return null;
      else if (amount(v)) key = sized;
      else if (c && !c.none) key = 'color';
      else if (can.includes('dash') && dash(v) != null) key = 'dash';
      else if (can.includes('shape') && shape(v)) key = 'shape';
    }
    return key && can.includes(key) ? [key, value] : null;
  };
  // A setting named for marks, where its meaning is plain: {"error_bars": false}, {"points": "terracotta"},
  // {"error_bar_width": 2} or {"caption": {"size": "smaller"}}. It is the rule a model would have written.
  const markRule = (k, v) => {
    const m = markKey(k), mark = m && markTypeOf(m.word);
    if (!mark) return null;
    if (m.change) return { marks: m.word, [m.change]: v };
    // An object of changes; one that also says which of the marks ({"top": 3}) is a rule to write out.
    const selects = (n) => SELECTORS.includes(n) || (keyOf(n, W.keys.marks, W.keys.marksAliases) && !W.keys.set.includes(n));
    if (v && typeof v === 'object' && !Array.isArray(v)) return !Object.keys(v).length || Object.keys(v).some(selects) ? null : { marks: m.word, ...v };
    const c = markChange(mark, v);
    return c ? { marks: m.word, [c[0]]: c[1] } : null;
  };
  // Why a setting named for marks was not read, with the rule that would be.
  const unreadMarkRule = (k, v) => {
    const m = markKey(k), mark = m && markTypeOf(m.word);
    if (!mark) return null;
    if (v && typeof v === 'object' && !Array.isArray(v)) return `${quote(k)} was not read; to change some of the ${m.word}, write a rule, such as {"rules": [{"marks": {"mark": "${m.word}", "top": 3}, "color": "navy"}]}`;
    const change = CAN[mark]?.includes('hidden') ? '"hidden": true' : '"color": "navy"';
    return `${quote(k)}: ${quote(typeof v === 'object' ? JSON.stringify(v) : v)} was not read; to change the ${m.word}, write a rule, such as {"rules": [{"marks": "${m.word}", ${change}}]}`;
  };
  const normalize = (raw, issues = []) => {
    let o = raw;
    if (o == null || o === '') return { look: null, issues };
    // A look that is only a request about the bars ("make the bars vertical") is that setting.
    if (typeof o === 'string') { try { o = JSON.parse(o); } catch { const way = barsOf(o); if (!way) { issues.push({ at: 'look', say: `look is not JSON, so the default look stays; it takes settings, such as ${EXAMPLE} (${EVERY_WORD})` }); return { look: null, issues }; } o = { bars: way }; } }
    try { o = plainData(o); } catch { issues.push({ at: 'look', say: `look is not usable (nested too deeply or not plain data), so the default look stays; send plain settings, such as ${EXAMPLE}` }); return { look: null, issues }; }
    if (Array.isArray(o)) o = { rules: o };
    if (!o || typeof o !== 'object') { issues.push({ at: 'look', say: `look must be an object of settings, such as ${EXAMPLE}` }); return { look: null, issues }; }
    // Over the size limit, later rules are kept and the earliest dropped until it fits; settings are never dropped.
    if (JSON.stringify(o).length > LIM.bytes) {
      const rs = Array.isArray(o.rules) ? [...o.rules] : [];
      let cut = 0;
      while (rs.length && JSON.stringify({ ...o, rules: rs }).length > LIM.bytes) { rs.shift(); cut++; }
      if (JSON.stringify({ ...o, rules: rs }).length > LIM.bytes) { issues.push({ at: 'look', say: `look is over ${LIM.bytes / 1024} KiB even without rules, so the default look stays; send only what differs, such as ${EXAMPLE}` }); return { look: null, issues }; }
      o = { ...o, rules: rs };
      issues.push({ at: 'rules', say: `look was over ${LIM.bytes / 1024} KiB, so the first ${cut} rule${cut > 1 ? 's were' : ' was'} dropped` });
    }
    const out = {}, loose = {}, reset = [], strange = [];
    // Settings named for marks ({"error_bars": false}) are rules, each with a number of its own below the others'.
    const marked = [], byMarks = (r) => { const x = rule(r, -3 - marked.length, issues); if (x) marked.push(x); };
    let only = null;
    for (const [k0, v] of Object.entries(o)) {
      let k = keyOf(k0, W.keys.look, W.keys.lookAliases);
      // "highlight": [{"marks": ..., "color": ...}] is a list of rules; "highlight": ["TP53"] names what keeps its color.
      if (k === 'only' && listOf(v).some((r) => r && typeof r === 'object' && Object.keys(r).some((n) => !keyOf(n, W.keys.marks, W.keys.marksAliases)))) k = 'rules';
      if (!k) {
        const s = W.keys.markShortcuts[k0] ?? keyOf(k0, W.keys.set, W.keys.setAliases);
        if (s) { loose[k0] = v; continue; }
        const byName = markRule(k0, v);
        if (byName) { byMarks(byName); continue; }
        // A word that is not look at all gets its own answer: what does that job instead.
        const not = W.keys.notLook?.[lower(k0)] ?? W.keys.notLook?.[lower(k0).replace(/s$/, '')], unread = not ? null : unreadMarkRule(k0, v);
        if (not) issues.push({ at: k0, say: `${quote(k0)} is not a look setting: ${not}` });
        else if (unread) issues.push({ at: k0, say: unread });
        else strange.push(k0);
        continue;
      }
      // "auto" is a place and an amount of its own for these two, so there it is kept; the other words take the setting back.
      if (k !== 'rules' && k !== 'reset' && isDefaultWord(v) && !((k === 'legend' || k === 'labels') && (v === null || lower(v) === 'auto'))) { reset.push(k); continue; }
      // "bars": "terracotta" is about the bars themselves, not which way they run. A bare number or true is
      // neither, so it is refused as before.
      const barsRule = k === 'bars' && (typeof v === 'string' || (v && typeof v === 'object' && !Array.isArray(v))) && !barsOf(v) ? markRule('bars', v) : null;
      if (barsRule) { byMarks(barsRule); continue; }
      const bad = (what) => issues.push({ at: k, say: `${k} ${quote(typeof v === 'object' ? JSON.stringify(v) : v)} is not ${what}` });
      if (k === 'text') { const a = times(amount(v, W.textSteps), LIM.multiplier[1]); a ? (out.text = a) : bad('a text size (a number of px, "8pt", "larger", "x1.2")'); }
      else if (k === 'only') { if (v === false) reset.push(k); else only = onlyRule(v, issues); }
      else if (k === 'gap') { const a = typeof v === 'string' && /^(none|no|0|touching)$/.test(lower(v)) ? { abs: 0 } : amount(v, W.steps); a ? (out.gap = a) : bad('a gap between bars ("larger", "x2", "smaller", "none")'); }
      else if (k === 'width') { const a = typeof v === 'string' && /^(full|column|half|third|two thirds)$/.test(lower(v)) ? { frac: { full: 1, column: 1, half: 0.5, third: 0.34, 'two thirds': 0.67 }[lower(v)] } : times(amount(v, W.steps, ['px', 'mm', 'cm', 'in']), LIM.multiplier[1]); a ? (out.width = a) : bad('a width (px, "85mm", "half", "wider")'); }
      else if (k === 'height') {
        const s = typeof v === 'string' ? lower(v) : '', r = s.match(/^(\d+(?:\.\d+)?)\s*[:/x]\s*(\d+(?:\.\d+)?)$/);
        const a = r ? { aspect: Number(r[2]) / Number(r[1]) } : s === 'square' ? { aspect: 1 } : /^(wide|landscape)$/.test(s) ? { aspect: 0.5 } : /^(tall|portrait)$/.test(s) ? { aspect: 1.25 } : typeof v === 'number' && v <= LIM.aspect[1] ? { aspect: v } : amount(v, W.steps, ['px', 'mm', 'cm', 'in']);
        a ? (out.height = a.aspect != null ? { aspect: clamp(a.aspect, LIM.aspect) } : a) : bad('a height (px, "4:3", "square", "shorter")');
      }
      else if (k === 'font') { const f = W.fonts.find((n) => n.toLowerCase() === lower(v)); f ? (out.font = f) : bad(`a font Biorouter has (${W.fonts.join(', ')})`); }
      else if (k === 'legend') { const s = lower(v === false ? 'none' : v === true || v == null ? 'auto' : v), p = W.legend.includes(s) ? s : W.legendWords[s]; p ? (out.legend = p) : bad(`a key place (${W.legend.join(', ')})`); }
      else if (k === 'grid') { typeof v === 'boolean' ? (out.grid = v) : /^(on|yes|true|show)$/.test(lower(v)) ? (out.grid = true) : /^(off|no|false|none|hide|remove)$/.test(lower(v)) ? (out.grid = false) : bad('true or false'); }
      else if (k === 'labels') { const s = typeof v === 'number' ? null : lower(v === false ? 'none' : v === true || v == null ? 'auto' : v), p = typeof v === 'number' ? Math.round(clamp(v, [0, LIM.labelsMax])) : W.labels.includes(s) ? s : W.labelWords[s] ?? (/^\d+$/.test(s ?? '') ? Math.round(clamp(+s, [0, LIM.labelsMax])) : null); p != null ? (out.labels = p) : bad(`a label amount (${W.labels.join(', ')}, or a number)`); }
      else if (k === 'bars') { const way = barsOf(v); way ? (out.bars = way) : bad('upright or sideways'); }
      else if (k === 'shapes') { typeof v === 'boolean' ? (out.shapes = v) : /^(on|yes|true)$/.test(lower(v)) ? (out.shapes = true) : /^(off|no|false|none)$/.test(lower(v)) ? (out.shapes = false) : bad('true or false'); }
      else if (k === 'preset') { const ps = listOf(v).map((p) => { const s = lower(p); return W.presets[s] ? s : W.presetWords[s]; }); ps.every(Boolean) && ps.length ? (out.preset = [...new Set(ps)]) : bad(`a preset (${Object.keys(W.presets).join(', ')})`); }
      else if (k === 'palette') { const p = palette(v, issues); if (p) out.palette = p; }
      else if (k === 'x' || k === 'y') { const a = axis(k, v, issues); if (a) out[k] = a; }
      else if (k === 'rules') { const list = listOf(v); const rs = list.slice(-LIM.rules).map((r, i) => rule(r, i + Math.max(0, list.length - LIM.rules), issues)).filter(Boolean); if (list.length > LIM.rules) issues.push({ at: 'rules', say: `only the last ${LIM.rules} rules are used` }); if (rs.length) out.rules = rs; }
      else if (k === 'reset') { if (v === true) out.reset = true; else reset.push(...listOf(v).map((x) => keyOf(x, W.keys.look, W.keys.lookAliases)).filter(Boolean)); }
    }
    if (strange.length) issues.push({ at: strange[0], say: `${strange.slice(0, 4).map(quote).join(' and ')} ${strange.length > 1 ? 'are not look settings' : 'is not a look setting'}; use text, only, palette or rules, such as ${EXAMPLE} (${EVERY_WORD})` });
    if (reset.length && out.reset !== true) out.reset = [...new Set(reset)];
    hold(out, issues);
    // They come before the rules written as rules, so those win.
    if (marked.length) out.rules = [...marked, ...(out.rules || [])].slice(-LIM.rules);
    // {"color": "green"} with no rule is a rule for the kind's main marks.
    if (Object.keys(loose).length) { const r = rule({ marks: 'main', ...loose }, -1, issues); if (r) out.rules = [r, ...(out.rules || [])].slice(-LIM.rules); }
    // `only` is drawn as a rule: everything it does not name turns gray. It comes first, so the other rules of the same look win.
    if (only) out.rules = [only, ...(out.rules || [])];
    return { look: Object.keys(out).length ? out : null, issues };
  };
  const onlyRule = (v, issues, i = -2) => {
    const from = issues.length, marks = selector(v, issues, 'only');
    return !marks || marks.all || issues.slice(from).some((x) => x.unread) ? null : { at: i, only: true, marks, set: { color: { role: 'other', shade: 0, said: 'other' } } };
  };
  const AXIS = bare({ title: 'title', label: 'title', name: 'title', min: 'min', from: 'min', start: 'min', max: 'max', to: 'max', end: 'max', log: 'log', scale: 'log', zero: 'zero', reverse: 'reverse', reversed: 'reverse', ticks: 'ticks' });
  const axis = (k, v, issues) => {
    if (typeof v === 'string') { const s = lower(v); v = /^(log|log10|log scale|logarithmic)$/.test(s) ? { log: true } : /^(linear|lin)$/.test(s) ? { log: false } : /^(reverse|reversed|flip)$/.test(s) ? { reverse: true } : { title: v }; }
    if (!v || typeof v !== 'object') { issues.push({ at: k, say: `${k} must be an object such as {"title": "...", "log": true}` }); return null; }
    const out = {};
    for (const [n, x] of Object.entries(v)) {
      const key = AXIS[n];
      if (!key) { issues.push({ at: `${k}.${n}`, say: `${k}.${quote(n)} is not an axis setting (title, min, max, log, zero, reverse, ticks)` }); continue; }
      if (key === 'title') out.title = x === false ? false : plain(x);
      else if (key === 'log') out.log = x === true || /^log/.test(lower(x));
      else if (key === 'ticks') { const t = listOf(x).map(Number).filter(Number.isFinite).slice(0, 12); if (t.length) out.ticks = t; }
      else if (key === 'min' || key === 'max') { const n2 = Number(x); Number.isFinite(n2) ? (out[key] = n2) : issues.push({ at: `${k}.${key}`, say: `${k}.${key} must be a number` }); }
      else out[key] = !!x;
    }
    return Object.keys(out).length ? out : null;
  };
  const palette = (v, issues) => {
    if (typeof v === 'string') { const s = lower(v), name = W.palettes[s] ? s : W.paletteWords[s]; if (name) return { name }; const c = color(s); if (c) return { list: [c] }; issues.push({ at: 'palette', say: `palette ${quote(v)} is not known (palettes: ${Object.keys(W.palettes).join(', ')}, a list of colors, or {"group": "color"})` }); return null; }
    // A list is taken whole or not at all: one word that is no color would otherwise shift every color after it.
    if (Array.isArray(v)) { const list = v.slice(0, 24).map(color), bad = v.slice(0, 24).filter((_, i) => !list[i]); if (bad.length) { issues.push({ at: 'palette', say: `${bad.slice(0, 4).map(quote).join(' and ')} ${bad.length > 1 ? 'are not colors' : 'is not a color'}, so the palette was not changed` }); return null; } return list.length ? { list } : null; }
    if (v && typeof v === 'object') { const map = {}; for (const [g, c] of Object.entries(v).slice(0, 64)) { const p = color(c); p ? (map[plain(g, 60)] = p) : issues.push({ at: 'palette', say: `${quote(c)} for ${quote(g)} is not a color` }); } return Object.keys(map).length ? { map } : null; }
    issues.push({ at: 'palette', say: 'palette must be a name, a list of colors, or {"group": "color"}' });
    return null;
  };
  // Tests read the way people write them: "y > 2", "|log2fc| > 1 and p < 0.05", "(y > 1)", "p < 0.01 or y > 8",
  // "group = Control". `or` joins alternatives, each a list of tests that must all hold. Answers [[test]], or null when
  // a test could not be read: the issue says `unread`, and its rule is skipped rather than reach marks nobody named.
  const where = (v, issues, at) => {
    const from = issues.length;
    const one = (s, out) => {
      s = String(s).trim().replace(/≥/g, '>=').replace(/≤/g, '<=').replace(/−/g, '-');
      while (/^\(.*\)$/.test(s) && !/^\(.*\).*\(.*\)$/.test(s)) s = s.slice(1, -1).trim();
      let m = s.match(/^(abs\(\s*)?\|?\s*([a-z0-9 _\-.()]+?)\s*\|?\s*\)?\s+between\s+(-?[\d.]+(?:e-?\d+)?)\s+and\s+(-?[\d.]+(?:e-?\d+)?)$/i);
      if (m) return out.push({ field: m[2].trim(), abs: !!m[1] || /^\|/.test(s), op: 'in', a: +m[3], b: +m[4] });
      m = s.match(/^(abs\(\s*|\|\s*)?([a-z0-9 _\-.]+?(?:\(p\))?)\s*(\)|\|)?\s*(>=|<=|!=|==|=|>|<)\s*(.+)$/i);
      if (!m) { issues.push({ at, unread: true, say: `where ${quote(s)} is not a test such as "y > 2", "p < 1e-10" or "group = Control"` }); return; }
      const rhs = m[5].trim().replace(/^\((.*)\)$/, '$1'), num = Number(rhs), text = rhs.replace(/^["']|["']$/g, '');
      out.push({ field: m[2].trim(), abs: !!m[1], op: m[4] === '==' ? '=' : m[4], ...(Number.isFinite(num) && rhs !== '' ? { a: num } : { text: plain(text, 80) }) });
    };
    // The "and" of "between 1 and 2" joins nothing: what follows it is a number and no test.
    const all = (s) => { const out = []; String(s).split(/\s+(?:and|&&|&)\s+(?!\s*-?[\d.]+(?:e-?\d+)?\s*(?:$|\s(?:and|&&|&)\s))/i).forEach((x) => one(x, out)); return out; };
    let alts = [];
    if (typeof v === 'string') alts = v.split(/\s+(?:or|\|\|)\s+/i).map(all);
    else if (Array.isArray(v)) { const out = []; v.forEach((x) => (typeof x === 'string' ? all(x).forEach((t) => out.push(t)) : null)); alts = [out]; }
    else if (v && typeof v === 'object') {
      const out = [];
      for (const [f, t] of Object.entries(v)) {
        if (t && typeof t === 'object') for (const [op, n] of Object.entries(t)) { const o2 = W.keys.tests[op] ?? W.keys.tests[lower(op)]; o2 && o2 !== 'in' && o2 !== 'out' ? one(`${f} ${o2} ${n}`, out) : o2 === 'in' && Array.isArray(n) && n.length === 2 ? one(`${f} between ${n[0]} and ${n[1]}`, out) : o2 === 'out' && Array.isArray(n) && n.length === 2 ? alts.push([...out, ...all(`${f} < ${Math.min(...n)}`)], [...out, ...all(`${f} > ${Math.max(...n)}`)]) : issues.push({ at, unread: true, say: `where test ${quote(op)} is not known` }); }
        else one(typeof t === 'number' ? `${f} = ${t}` : /^\s*(>=|<=|!=|=|>|<)/.test(t) ? `${f} ${t}` : `${f} = ${t}`, out);
      }
      if (out.length) alts.unshift(out);
    }
    alts = alts.filter((a) => a.length).slice(0, 8);
    if (!alts.length && issues.length === from) one(typeof v === 'object' ? JSON.stringify(v) : v, []);
    return issues.length > from ? null : alts;
  };
  // "top 2", "the two tallest bars", "lowest 3": a count from one end of the values.
  const COUNTS = ['one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine', 'ten'];
  const ENDS = { top: 'top', tallest: 'top', highest: 'top', largest: 'top', biggest: 'top', longest: 'top', greatest: 'top', bottom: 'bottom', shortest: 'bottom', lowest: 'bottom', smallest: 'bottom', least: 'bottom' };
  const counted = (s) => {
    const t = lower(s).replace(/^the /, ''), n = `(\\d{1,4}|${COUNTS.join('|')})`, end = `(${Object.keys(ENDS).join('|')})`;
    const m = t.match(new RegExp(`^${end}(?: ${n})?(?: ([a-z]+))?$`)), q = m ? null : t.match(new RegExp(`^${n} ${end}(?: ([a-z]+))?$`));
    const [word, count, mark] = m ? [m[1], m[2], m[3]] : q ? [q[2], q[1], q[3]] : [];
    if (!word || (mark && !markTypeOf(mark) && !/^(values?|ones?|groups?)$/.test(mark)) || (!count && (!mark || word === 'top' || word === 'bottom'))) return null;
    const many = !count ? 1 : COUNTS.includes(count) ? COUNTS.indexOf(count) + 1 : Number(count);
    return many > 0 ? { [ENDS[word]]: Math.min(many, 1000) } : null;
  };
  const selector = (v, issues, at) => {
    if (v == null || v === true || ['all', '*', 'everything', 'all marks'].includes(lower(v ?? ''))) return { all: true };
    if (typeof v === 'string' || typeof v === 'number') return { any: [plain(v, 80)] };
    if (Array.isArray(v)) {
      if (v.every((x) => typeof x === 'string' || typeof x === 'number')) return { any: v.slice(0, LIM.namesPerSelector).map((x) => plain(x, 80)) };
      const parts = v.slice(0, 8).map((x) => selector(x, issues, at)).filter(Boolean);
      return parts.length > 1 ? { or: parts } : parts[0] ?? { any: [] };
    }
    if (typeof v !== 'object') return null;
    const out = {}, from = issues.length;
    for (const [k0, x] of Object.entries(v)) {
      const k = keyOf(k0, W.keys.marks, W.keys.marksAliases);
      if (!k) { issues.push({ at, say: `marks.${quote(k0)} is not a selector (mark, name, group, where, top, bottom, by, not), such as {"top": 2} or {"name": ["TP53"]}` }); continue; }
      if (k === 'mark') { const ts = listOf(x).map(markTypeOf); ts.every(Boolean) ? (out.mark = ts) : issues.push({ at, unread: true, say: `mark ${quote(x)} is not a mark type (${Object.keys(CAN).join(', ')})` }); }
      else if (k === 'name' || k === 'group') out[k] = listOf(x).slice(0, LIM.namesPerSelector).map((n) => plain(n, 80));
      else if (k === 'where') { const w = where(x, issues, at); if (w) out.where = w; }
      else if (k === 'top' || k === 'bottom') { const n = Math.round(Number(x)); n > 0 ? (out[k] = Math.min(n, 1000)) : issues.push({ at, unread: true, say: `${k} must be a whole number` }); }
      else if (k === 'by') out.by = plain(x, 40);
      else if (k === 'not') { const not = selector(x, issues, at); if (not) out.not = not; }
      else if (k === 'all') out.all = !!x;
    }
    if (!Object.keys(out).length && issues.length > from) issues.at(-1).unread = true;
    return out;
  };
  const rule = (r, i, issues) => {
    if (!r || typeof r !== 'object' || Array.isArray(r)) { issues.push({ at: `rules[${i}]`, say: `rule ${i + 1} must be an object such as {"marks": "TP53", "size": "larger"}` }); return null; }
    if (i >= 0 && 'only' in r && Object.keys(r).length === 1) return onlyRule(r.only, issues, i);
    const at = i < 0 ? 'look' : `rules[${i}]`, out = { at: i }, set = {};
    // The changes may sit beside "marks" or inside one object under it ({"marks": "TP53", "changes": {"size": "larger"}}):
    // both are read the same, so a model that nests them is not refused.
    const NEST = ['changes', 'change', 'set', 'style', 'styles', 'with', 'apply', 'properties', 'props', 'look', 'do', 'make'];
    const SEL = SELECTORS;
    const selKey = SEL.find((k) => k in r && (k !== 'mark' || typeof r[k] !== 'string' || !markTypeOf(r[k]) || !('marks' in r)));
    let sel = selKey ? r[selKey] : undefined;
    const bits = {}, flat = { ...r };
    for (const n of NEST) if (flat[n] && typeof flat[n] === 'object' && !Array.isArray(flat[n])) { const inner = flat[n]; delete flat[n]; Object.assign(flat, inner); }
    if (selKey === 'mark' && typeof sel === 'string' && markTypeOf(sel)) sel = { mark: sel };
    const said = issues.length;
    for (const [k0, v] of Object.entries(flat)) {
      if (k0 === selKey || k0 === 'why' || k0 === 'note' || k0 === 'comment') continue;
      const sk = keyOf(k0, W.keys.marks, W.keys.marksAliases);
      if (sk && sk !== 'not' && !selKey) { bits[sk] = v; continue; }
      let k = W.keys.markShortcuts[k0] ?? keyOf(k0, W.keys.set, W.keys.setAliases);
      if (!k) { issues.push({ at, say: `${quote(k0)} is not something a rule can set (${W.keys.set.join(', ')}), such as {"marks": "TP53", "color": "navy"}` }); continue; }
      let val = v;
      if (k0 === 'visible') val = !v;
      if (k0 === 'filled') val = !v;
      const bad = (what) => issues.push({ at, say: `${k} ${quote(typeof v === 'object' ? JSON.stringify(v) : v)} is not ${what}` });
      if (k === 'color' || k === 'edge') { const c = color(val); c ? (set[k] = c) : bad(k === 'color' ? 'a color (green, light blue, #1b9e77, a CSS name, {light, dark} or "default")' : 'a color or "none"'); }
      else if (k === 'ring') { if (typeof val === 'boolean') set.ring = val; else { const c = color(val); c ? (set.ring = c) : bad('true, false or a color'); } }
      else if (k === 'size' || k === 'width') { const a = k === 'size' ? times(amount(val), 1.99) : amount(val); a ? (set[k] = a) : bad('a size (a number of px, "larger", "2x", "+2")'); }
      else if (k === 'shape') { const s = isDefaultWord(val) ? { shape: { reset: true } } : shape(val); s ? Object.assign(set, s) : bad(`a shape (${W.shapes.join(', ')})`); }
      else if (k === 'hollow' || k === 'hidden') set[k] = isDefaultWord(val) ? { reset: true } : val === true || /^(true|yes|on|hollow|open|hide|hidden)$/.test(lower(val));
      else if (isDefaultWord(val)) set[k] = { reset: true };
      else if (k === 'opacity') { const o = opacity(val); o ? (set.opacity = o) : bad('an opacity from 0.15 to 1, or "more transparent"'); }
      else if (k === 'dash') { const d = dash(val); d != null ? (set.dash = d) : bad(`a dash (${Object.keys(W.dashes).join(', ')}, or numbers such as "4 2")`); }
      else if (k === 'label') set.label = typeof val === 'boolean' ? val : /^(true|yes|on|show)$/.test(lower(val)) ? true : /^(false|no|off|hide|none)$/.test(lower(val)) ? false : plain(val);
      else if (k === 'order') { const s = lower(val), to = /^(front|top|above|first|raise)$/.test(s) ? 'front' : /^(back|bottom|below|behind|last|lower)$/.test(s) ? 'back' : null; to ? (set.order = to) : bad('front or back (to put the groups in another order, send the data in that order)'); }
      else if (k === 'key') set.key = val === false ? false : plain(val, 60);
    }
    // A rule with no change at all is shown one; a change it could not read has already been said.
    const quiet = issues.length === said;
    if (sel === undefined && Object.keys(bits).length) sel = bits;
    // A rule that names no marks is for the kind's main marks (points in a volcano, bars in a bar chart).
    const from = issues.length;
    out.marks = sel === 'main' || sel === undefined ? { main: true } : selector(sel, issues, at) ?? { all: true };
    if (issues.slice(from).some((x) => x.unread)) { issues.push({ at, say: `rule ${i + 1} was skipped, since its marks could not be read` }); return null; }
    out.set = set;
    if (!Object.keys(set).length) { if (i >= 0) issues.push({ at, say: `rule ${i + 1} sets nothing, so it was skipped${quiet ? '; give it a change, such as {"marks": "TP53", "color": "navy"}' : ''}` }); return null; }
    return out;
  };

  // ---- canonical: a normalized look back to look JSON, the form stored with the figure and shown to the model.
  const colorText = (c) => (c.pair ? { light: colorText(c.pair.light), dark: colorText(c.pair.dark) } : c.said);
  const selText = (s) => (s.all ? 'all' : s.main ? undefined : s.any ? (s.any.length === 1 ? s.any[0] : s.any) : s.or ? s.or.map(selText) : Object.fromEntries(Object.entries(s).map(([k, v]) => [k, k === 'where' ? v.map((alt) => alt.map((t) => `${t.abs ? `|${t.field}|` : t.field} ${t.op === 'in' ? `between ${t.a} and ${t.b}` : `${t.op} ${t.a ?? t.text}`}`).join(' and ')).join(' or ') : k === 'not' ? selText(v) : k === 'mark' && v.length === 1 ? v[0] : v])));
  const canonical = (look) => {
    if (!look) return null;
    const out = {};
    for (const [k, v] of Object.entries(look)) {
      if (k === 'text' || k === 'width' || k === 'height' || k === 'gap') out[k] = v.frac != null ? { 1: 'full', 0.5: 'half', 0.34: 'third', 0.67: 'two thirds' }[v.frac] : v.aspect != null ? Number(v.aspect.toFixed(3)) : amountText(v);
      else if (k === 'palette') out.palette = v.name ?? (v.list ? v.list.map(colorText) : Object.fromEntries(Object.entries(v.map).map(([g, c]) => [g, colorText(c)])));
      else if (k === 'rules') { const rules = v.map((r) => { if (r.only) return { only: selText(r.marks) }; const o = {}; const m = selText(r.marks); if (m !== undefined) o.marks = m; for (const [sk, sv] of Object.entries(r.set)) o[sk] = sv?.reset ? 'default' : sk === 'color' || sk === 'edge' || (sk === 'ring' && typeof sv === 'object') ? colorText(sv) : sk === 'size' || sk === 'width' || sk === 'opacity' ? (sv.abs ?? amountText(sv)) : sv; return o; }); if (v[0].only) out.only = rules.shift().only; if (rules.length) out.rules = rules; }
      else if (k === 'preset') out.preset = v.length === 1 ? v[0] : v;
      else if (k !== 'reset') out[k] = v;
    }
    return Object.keys(out).length ? out : null;
  };

  // A size past a floor or a ceiling is drawn at it, and said. A relative text size is judged at the size words have in the
  // answer, where a figure is first seen. Text for print (a width in mm, cm or in, or the print preset) may go down to the
  // print floor, since 6 to 7 pt is what journals ask for.
  const forPrint = (look) => ['mm', 'cm', 'in'].includes(look?.width?.unit) || (look?.preset || []).includes('print');
  const textTimes = (look) => (look?.preset || []).reduce((k, p) => k * (W.presets[p].text ?? 1), 1);
  const CHAT_TEXT = S.places?.chat?.type?.text ?? 15;
  const hold = (look, issues) => {
    const print = forPrint(look);
    for (const [k, range] of [['text', print ? LIM.printText : LIM.text], ['width', LIM.width], ['height', LIM.height]]) {
      const a = look[k], relative = k === 'text' && a?.abs == null, own = CHAT_TEXT * textTimes(look);
      const px = !a ? null : !relative ? a.abs : a.mul != null ? own * a.mul : a.add != null ? own + a.add : null;
      if (px == null) continue;
      const v = clamp(px, range), low = px < v, size = `${Number(px.toFixed(1))} px`;
      if (v === px) continue;
      issues.push({ at: k, say: `${k} ${relative ? `${amountText(a)} (${size})` : size} is ${low ? 'below' : 'above'} the ${v} px ${low ? 'floor' : 'ceiling'}${k === 'text' && !print && low ? ` (${LIM.printText[0]} px when the width is in mm or the preset is print)` : ''}, so ${v} px is used` });
      look[k] = relative ? { abs: v } : { ...a, abs: v };
    }
    return look;
  };

  // ---- merge: a later look onto an earlier one. Settings replace, a word that compares steps on, axes merge, rules append (later wins).
  const merge = (a, b, issues = []) => {
    if (!b) return a ?? null;
    if (!a || b.reset === true) { const { reset, ...rest } = b; return Object.keys(rest).length ? rest : null; }
    const out = { ...a };
    if (Array.isArray(b.reset)) for (const k of b.reset) delete out[k];
    // One "only" at a time: the new one stands where it was said, after the rules before it, and they keep what it does not gray.
    if ((b.reset || []).includes?.('only') || b.rules?.some((r) => r.only)) { out.rules = (out.rules || []).filter((r) => !r.only); if (!out.rules.length) delete out.rules; }
    for (const [k, v] of Object.entries(b)) {
      if (k === 'reset') continue;
      if (k === 'rules') {
        // A rule for the same marks as a stored one joins it: its changes win, "default" takes a change away, and a
        // rule left with no change goes. Other rules append; later wins.
        const all = [...(out.rules || [])];
        for (const r of v) {
          const same = r.only ? -1 : all.findIndex((x) => !x.only && JSON.stringify(x.marks) === JSON.stringify(r.marks));
          if (same < 0) { all.push(r); continue; }
          const prev = all.splice(same, 1)[0], set = { ...prev.set };
          for (const [sk, sv] of Object.entries(r.set)) { if (sv?.reset) delete set[sk]; else set[sk] = sv?.step ? composeAmount(set[sk], sv) : sv; }
          if (Object.keys(set).length) all.push({ ...r, set });
          else issues.push({ at: 'rules', say: `the rule for ${JSON.stringify(selText(r.marks) ?? 'the main marks')} now changes nothing, so it was removed` });
        }
        if (all.length > LIM.rules) issues.push({ at: 'rules', say: `${all.length - LIM.rules} older rule${all.length - LIM.rules > 1 ? 's were' : ' was'} dropped (at most ${LIM.rules})` });
        out.rules = all.slice(-LIM.rules);
        if (!out.rules.length) delete out.rules;
      }
      else if (k === 'x' || k === 'y') out[k] = { ...(out[k] || {}), ...v };
      else if ((k === 'text' || k === 'width' || k === 'height') && out[k] && v.aspect == null && v.frac == null && out[k].aspect == null && out[k].frac == null) out[k] = composeAmount(out[k], v, k === 'text' ? CHAT_TEXT * textTimes(out) : undefined);
      else out[k] = v;
    }
    return hold(out, issues);
  };

  // ---- Marks from a payload, through the kind's adapter. The same walk runs in Rust for the tool result.
  // An item spec: {each: [keys], name, group, fields: {f: {at, words}}, keep, rank}. A ref is "key", "../key", ".", "#", "/key/#" or "/key/#0".
  let tdepth = 0;
  const ref = (r, stack, idx, root) => {
    if (r == null) return undefined;
    if (Array.isArray(r)) { for (const x of r) { const v = ref(x, stack, idx, root); if (v != null && v !== '') return v; } return undefined; }
    if (typeof r === 'object') return r.of.map((x) => ref(x, stack, idx, root)).filter((v) => v != null).join(r.join ?? ' ');
    if (r === '.') return stack.at(-1);
    if (r === '#') return idx.at(-1);
    if (r === '#depth') return tdepth;
    let a = r.match(/^\^(\d+)\.(.+)$/);
    if (a) return stack[Number(a[1])]?.[a[2]];
    a = r.match(/^((?:\.\.\/)+)(\w+)\/#$/);
    if (a) return stack.at(-1 - a[1].length / 3)?.[a[2]]?.[idx.at(-1)];
    let m = r.match(/^\/(\w+)\/#(\d*)$/);
    if (m) return root?.[m[1]]?.[m[2] === '' ? idx.at(-1) : idx[Number(m[2])]];
    let depth = 0; while (r.startsWith('../')) { depth++; r = r.slice(3); }
    const o = stack.at(-1 - depth);
    return o && typeof o === 'object' ? r.split('.').reduce((x, k) => (x == null ? x : x[k]), o) : undefined;
  };
  const COMPUTED = {
    // Up, down or not significant, by the payload's own thresholds. Rust has the same function.
    volcanoSide: (it, root) => { const fc = root.fcThreshold ?? 1, p = root.pThreshold ?? 1.301; return it.v.y > p && it.v.x >= fc ? 'Up' : it.v.y > p && it.v.x <= -fc ? 'Down' : 'Not significant'; },
    pow10neg: (it, root, d) => 10 ** -it.v[d?.from ?? 'y'],
    // A choropleth region's value: from the values map by id, else from the named property.
    choroName: (it, root) => { const f = it.raw; return f?.properties?.[root.nameProperty ?? 'name'] ?? f?.properties?.NAME ?? f?.id; },
    choroValue: (it, root) => { const f = it.raw, id = f?.properties?.[root.idProperty ?? 'id'] ?? f?.id; const v = root.values?.[id] ?? f?.properties?.[root.valueProperty ?? 'value']; return typeof v === 'number' ? v : undefined; },
    // The native VolcanoPlot gives P itself: up, down or not significant by its thresholds.
    volcanoSideP: (it, root) => { const fc = root.foldChangeThreshold ?? 1, p = root.pThreshold ?? 0.05; return it.v.p < p && it.v.x >= fc ? 'Up' : it.v.p < p && it.v.x <= -fc ? 'Down' : 'Not significant'; },
  };
  // A value of the payload as a mark's field: a number where it reads as one, nothing for a list or an object.
  const asField = (x) => { const n = typeof x === 'number' ? x : x != null && x !== '' && typeof x !== 'object' && !isNaN(+x) ? +x : x; return n != null && typeof n !== 'object' ? n : undefined; };
  // An open type's fields are its marks' own keys, as a plot's marks carry them: each takes its own name in any case.
  const ownFields = (items) => Object.fromEntries([...new Set(items.flatMap((it) => Object.keys(it.v)))].map((f) => [f, { words: [f] }]));
  const extract = (spec, root) => {
    const items = [];
    const emit = (stack, idx) => {
      const it = { i: items.length, path: idx, v: {}, raw: stack.at(-1) };
      for (const [f, d] of Object.entries(spec.fields || {})) { if (d.from || d.fn) continue; const n = asField(ref(d.at, stack, idx, root)); if (n !== undefined) it.v[f] = n; }
      const own = spec.open ? stack.at(-1)?.v : null;
      if (own && typeof own === 'object' && !Array.isArray(own)) for (const [f, x] of Object.entries(own)) { const n = asField(x); if (n !== undefined && f !== '__proto__' && !Object.hasOwn(it.v, f)) it.v[f] = n; }
      for (const [f, d] of Object.entries(spec.fields || {})) if (d.fn && COMPUTED[d.fn]) { const v = COMPUTED[d.fn](it, root, d); if (v != null) it.v[f] = v; }
      const nm = spec.name?.startsWith?.('@') ? COMPUTED[spec.name.slice(1)]?.(it, root) : ref(spec.name, stack, idx, root); if (nm != null && typeof nm !== 'object') it.name = String(nm);
      it.group = spec.group?.startsWith?.('@') ? COMPUTED[spec.group.slice(1)](it, root) : spec.group != null ? ref(spec.group, stack, idx, root) : undefined;
      if (it.group != null) it.group = String(it.group);
      if (!spec.keep || ref(spec.keep, stack, idx, root)) items.push(it);
    };
    const walk = (each, node, depth, stack, idx) => {
      if (depth === each.length) return emit(stack, idx);
      const key = each[depth];
      // "**children": this node and every node below it, depth first (trees: treemap, sunburst, dendrogram, mindmap).
      if (key.startsWith('**')) { const kid = key.slice(2), rec = (n, st, ix, d) => { tdepth = d; emit(st, ix); (n?.[kid] || []).forEach((c, k) => rec(c, [...st, c], [...ix, k], d + 1)); }; return rec(node, stack, idx, 0); }
      // ".key" steps into an object without iterating (a donut's {data: {...}}, a choropleth's geojson, a mindmap's root).
      if (key.startsWith('.')) { const x = node?.[key.slice(1)]; if (x != null && typeof x === 'object') walk(each, x, depth + 1, [...stack, x], idx); return; }
      const arr = key === '[]' ? node : node?.[key];
      if (Array.isArray(arr)) arr.forEach((x, k) => walk(each, x, depth + 1, [...stack, x], [...idx, k]));
    };
    // `each` may list alternatives (a donut's data is one chart or a list of charts): the first that finds items wins.
    for (const each of Array.isArray(spec.each[0]) ? spec.each : [spec.each]) { walk(each, root, 0, [root], []); if (items.length) break; }
    tdepth = 0;
    items.forEach((it, k) => { it.i = k; delete it.raw; });
    return items;
  };
  // A field the person named ("p", "fold change", "y") to the adapter's own field, or null.
  const fieldOf = (spec, name) => {
    const n = lower(name).replace(/^the /, '');
    for (const [f, d] of Object.entries(spec.fields || {})) if (f === n || (d.words || []).some((w) => lower(w) === n)) return f;
    return ['value', 'v'].includes(n) && spec.fields?.value ? 'value' : null;
  };
  const wild = (pat, s) => { const p = lower(pat), t = lower(s); if (!p.includes('*')) return p === t; const parts = p.split('*'); let at = 0; if (!t.startsWith(parts[0])) return false; at = parts[0].length; for (const q of parts.slice(1, -1)) { const k = t.indexOf(q, at); if (k < 0) return false; at = k + q.length; } return t.endsWith(parts.at(-1)) && t.length >= at + parts.at(-1).length; };
  const test = (t, it) => {
    if (t.f === 'group' || t.f === 'name') { const s = String(it[t.f] ?? ''); return t.op === '!=' ? !wild(String(t.text ?? t.a), s) : wild(String(t.text ?? t.a), s); }
    let x = it.v[t.f];
    if (t.text != null) return t.op === '!=' ? lower(x ?? '') !== lower(t.text) : wild(t.text, String(x ?? ''));
    if (typeof x !== 'number' || !Number.isFinite(x)) return false;
    if (t.abs) x = Math.abs(x);
    return t.op === '>' ? x > t.a : t.op === '<' ? x < t.a : t.op === '>=' ? x >= t.a : t.op === '<=' ? x <= t.a : t.op === '=' ? x === t.a : t.op === '!=' ? x !== t.a : t.op === 'in' ? x >= Math.min(t.a, t.b) && x <= Math.max(t.a, t.b) : false;
  };
  // Which items of one mark type a selector picks. Answers {hit: Set, why} where `why` says what matched nothing.
  const pick = (sel, type, spec, items, info) => {
    const all = () => new Set(items.map((it) => it.i));
    // An exact match wins over one that differs only in case.
    const by = (s, get) => { const exact = items.filter((it) => get(it) != null && !String(s).includes('*') && String(get(it)) === String(s)); return exact.length ? exact : items.filter((it) => get(it) != null && wild(s, get(it))); };
    // A word is a group first, then a mark's name, then any text field ("Healthy controls" on a bar chart). A `name` is a name first.
    const bySaid = (s) => items.filter((it) => Object.values(it.v).some((x) => typeof x === 'string' && wild(s, x)));
    const first = (...ways) => ways.reduce((found, way) => (found.length ? found : way()), []);
    if (sel.all) return { hit: all() };
    if (sel.main) return { hit: type === info.main ? all() : new Set(), typed: true };
    if (sel.or) { const hit = new Set(); let typed = false; for (const s of sel.or) { const r = pick(s, type, spec, items, info); r.hit.forEach((i) => hit.add(i)); typed ||= r.typed; } return { hit, typed }; }
    if (sel.any) {
      const hit = new Set(); let typed = false;
      for (const s of sel.any) {
        const t = info.typeOf(s);
        // A word that is both a mark word and a name in this figure ("points" as a group, "Lines" as a gene) is the name,
        // and the choice is said once; {"mark": "point"} always means the mark type.
        if (t) {
          const named = info.groups.some((g) => lower(g) === lower(s)) || Object.keys(info.types || {}).some((ty) => info.types[ty]?.each && info.itemsOf(ty).some((it) => it.name != null && lower(it.name) === lower(s)));
          if (!named) { typed = true; if (t === type) items.forEach((it) => hit.add(it.i)); continue; }
          info.clash?.add(s);
        }
        const found = first(() => by(s, (it) => it.group), () => by(s, (it) => it.name), () => bySaid(s));
        found.forEach((it) => hit.add(it.i));
        // "top 2" is a count only where nothing is called that.
        const c = found.length ? null : counted(s);
        if (c) pick(c, type, spec, items, info).hit.forEach((i) => hit.add(i));
      }
      return { hit, typed };
    }
    if (sel.mark && !sel.mark.some((m) => info.typeOf(m) === type)) return { hit: new Set(), typed: true };
    let list = items;
    if (sel.name) { const named = new Set(sel.name.flatMap((n) => first(() => by(n, (it) => it.name), () => bySaid(n), () => by(n, (it) => it.group)))); list = list.filter((it) => named.has(it)); }
    if (sel.group) list = list.filter((it) => it.group != null && sel.group.some((n) => wild(n, it.group)));
    if (sel.where) list = list.filter((it) => sel.where.some((alt) => alt.every((t) => { const f = ['group', 'name'].includes(lower(t.field)) ? lower(t.field) : fieldOf(spec, t.field); return f != null && test({ ...t, f }, it); })));
    // A plot's layers all hold the data's columns, so "top 10 by CD8" ranks the plot's own marks, not the histogram beside them.
    if ((sel.top || sel.bottom) && spec?.open && type !== info.main && !sel.mark) return { hit: new Set(), typed: false };
    if (sel.top || sel.bottom) { const by = sel.by ? fieldOf(spec, sel.by) : spec.rank; const n = sel.top ?? sel.bottom; list = list.filter((it) => typeof it.v[by] === 'number').sort((p, q) => (sel.top ? q.v[by] - p.v[by] : p.v[by] - q.v[by])).slice(0, n); }
    const hit = new Set(list.map((it) => it.i));
    if (sel.not) { const no = pick(sel.not, type, spec, items, info).hit; for (const i of no) hit.delete(i); if (!sel.name && !sel.group && !sel.where && !sel.top && !sel.bottom) { for (const it of items) if (!no.has(it.i)) hit.add(it.i); } }
    return { hit, typed: !!sel.mark };
  };
  // Every field a selector names that this mark type lacks: said once, with the fields it has.
  const unknownFields = (sel, spec) => {
    const out = [];
    for (const t of (sel.where || []).flat()) if (!['group', 'name'].includes(lower(t.field)) && !fieldOf(spec, t.field)) out.push(t.field);
    if (sel.by && !fieldOf(spec, sel.by)) out.push(sel.by);
    for (const s of [...(sel.or || []), ...(sel.not ? [sel.not] : [])]) out.push(...unknownFields(s, spec));
    return out;
  };
  // A selector that picks marks by their values (where, top, bottom, or "all but" those), not by their names.
  const byValue = (sel) => !!(sel && ((sel.any && sel.any.every((s) => counted(s))) || sel.where || sel.top || sel.bottom || (sel.or || []).some(byValue) || (sel.not && !sel.any && !sel.name && !sel.group)));
  const fieldWords = (spec) => Object.entries(spec.fields || {}).map(([f, d]) => (d.label ? `${f} (${d.label})` : f)).join(', ');

  const num = (x) => (x !== 0 && (Math.abs(x) < 1e-3 || Math.abs(x) >= 1e5) ? x.toExponential(1).replace('e+', 'e') : String(Math.round(x * 1000) / 1000));
  // ---- bind: one figure's look against its kind and payload. The drawing asks it for each mark's style.
  // env: {mode, family, colors: the figure's resolved colours (series, other, up, down, ink, ground, muted ...)}.
  const bind = (look, kind, payload, env) => {
    const adapter = A[kind] || { marks: {}, main: 'point' }, notes = [], said = [], noted = [];
    const mode = env.mode, P = env.colors, ground = P.ground, presets = (look?.preset || []).map((p) => W.presets[p]);
    const preset = Object.assign({}, ...presets);
    const textMul = textTimes(look), markMul = presets.reduce((k, p) => k * (p.marks ?? 1), 1), lineMul = presets.reduce((k, p) => k * (p.lines ?? 1), 1);
    const shapesOn = look?.shapes ?? preset.redundant ?? false;
    const paletteSpec = look?.palette ?? (preset.palette ? { name: preset.palette } : null);
    const legend = look?.legend ?? preset.legend ?? 'auto';
    const labels = look?.labels ?? preset.labels ?? 'auto';
    const grid = look?.grid ?? preset.grid;
    const types = { ...(adapter.marks || {}) }, info = { main: adapter.main || 'point', groups: [], types, clash: new Set() };
    const cache = {}, usedGiven = {};
    // Marks only the page knows (a histogram's bins, everything in a custom figure) cannot be judged before drawing.
    const deferred = (type) => !usedGiven[type] && (adapter.deferred || (adapter.computed || []).includes(type));
    const itemsOf = (type, given) => {
      if (cache[type] && !given) return cache[type];
      let spec = types[type];
      if (spec?.of) return (cache[type] = itemsOf(spec.of));
      let items = spec?.each ? extract(spec, payload) : spec?.single ? [{ i: 0, v: {} }] : [];
      if (given) usedGiven[type] = true;
      if (given) {
        items = given.map((g, k) => ({ ...(items[g.i ?? k] || { v: {} }), ...g, v: { ...(items[g.i ?? k]?.v || {}), ...(g.v || {}) }, i: k }));
        // A custom figure says its marks as it draws them; their value fields become the type's fields.
        if (!spec?.each) types[type] = spec = { ...(spec || {}), fields: ownFields(items), rank: spec?.rank ?? Object.keys(items[0]?.v || {})[0] };
        delete done[type];
      }
      if (spec?.open) types[type] = { ...spec, fields: ownFields(items) };
      for (const it of items) if (it.group != null && !info.groups.includes(it.group)) info.groups.push(it.group);
      return (cache[type] = items);
    };
    const done = {};
    info.itemsOf = itemsOf;
    // An open type with no marks is one this figure does not have: a bar plot's dots are its raw points.
    const has = (t) => !!types[t] && !(types[t].open && !itemsOf(t).length);
    info.typeOf = (s) => typeIn(has, s);
    // An open type's fields are known once its marks are, so they are read before any rule asks for one.
    for (const t of Object.keys(types)) if (types[t]?.open) itemsOf(t);


    // Colours: a word to the palette's tuned version in this mode; an exact colour kept; {light, dark} per mode.
    // A colour word becomes the palette's own colour of that hue and lightness when it has one (green is the palette green),
    // else that hue made at the word's own lightness, moved to where it reads on this ground (navy stays deep, gold stays gold).
    // A muted word (sage, slate) keeps its own low chroma; terracotta and clay are the style's own terracotta.
    const TONES = { accent: 'blue', info: 'blue', success: 'green', warning: 'amber' };
    const tuned = (hue, shade, light, chroma) => {
      // On the dark ground a word is a little lighter, as the dark palette is.
      const M = S.modes[mode], Ls = M.series.map((c) => lch(c)[0]), want = light ?? Ls.reduce((a, b) => a + b) / Ls.length;
      const t = mode === 'light' ? Math.min(want, 0.66) : clamp(want + 0.12, [0.62, 0.86]);
      let base = null, gap = 99;
      for (const c of [...M.series, M.up, M.down]) { const [L, C, H] = lch(c), d = hueGap(H, hue); if (C > 0.06 && d < gap && Math.abs(L - t) <= 0.12 && (chroma == null || Math.abs(C - chroma) <= 0.03)) { gap = d; base = c; } }
      if (!base || gap > 16) base = fromLch(t, chroma ?? 0.13, hue);
      if (shade) { const [L, C, H] = lch(base); base = fromLch(clamp(L + shade, [0.08, 0.96]), C * (shade > 0 ? Math.max(0.35, 1 - shade * 2) : 1), H); }
      return reach(base, ground, 3);
    };
    // The app's tones (accent, info, success, warning) are for interface parts; on a figure each is its own plain color.
    const roleColor = (role) => { if (role.startsWith('series:')) return P.series[Number(role.slice(7)) % P.series.length]; const word = TONES[role]; return word ? tuned(W.hues[word], 0, W.hueLight[word]) : P[role] ?? P.ink; };
    // An exact color is kept, except where it would vanish: under 3:1, or on the light ground under 1.6:1 for a filled mark, whose
    // darker edge carries it there (on the dark ground the edge is the darker side, so the fill stands alone). Then it moves
    // until it does read, at 3:1 and in its own hue, and that is said. A bar is drawn a step nearer the ground than its color, so
    // it is the drawn color that is measured. A color the person picked for this very mode is theirs: it stays, and the line
    // says what it is like there. `as` is the mark's type, or true for a line or a text.
    const paint = (c, current, as, picked) => {
      if (!c) return current;
      if (c.pair) return paint(c.pair[mode], current, as, c.pair.light.said !== c.pair.dark.said);
      if (c.none) return 'none';
      if (c.reset) return current;
      const thin = as === true || THIN.includes(as), share = (mode === 'dark' && S.marks?.[BODY[as]]?.dark) || 1, need = thin || mode === 'dark' ? 3 : 1.6;
      if (c.exact) {
        const seen = (h) => contrast(share < 1 ? mix(ground, h, share) : h, ground);
        if (seen(c.exact) >= need) return c.exact;
        if (picked) { noted.push(`${c.said} is hard to see on the ${mode} ground`); return c.exact; }
        let r = reach(c.exact, ground, 3);
        for (let want = 3.1; seen(r) < 3 && want < 6; want += 0.1) r = reach(c.exact, ground, want);
        noted.push(`${c.said} would be hard to see on the ${mode} ground, so ${mode} mode draws it ${r} (give {"light": ..., "dark": ...} to choose)`);
        return r;
      }
      if (c.role) {
        const r = roleColor(c.role), t = c.shade ? reach(fromLch(clamp(lch(r)[0] + c.shade, [0.08, 0.96]), lch(r)[1], lch(r)[2]), ground, 3) : r;
        // "white" is the ground's own color: on the light ground it would vanish, so it is moved and said.
        if (contrast(t, ground) < (thin ? 3 : 1.6) && c.role !== 'other' && c.role !== 'muted') { const m = reach(t, ground, 3); noted.push(`${c.said} is the ${mode} ground's own color, so ${mode} mode draws it ${m}`); return m; }
        return t;
      }
      if (c.hue != null) return c.apart ? standOut(c, current) : tuned(c.hue, c.shade, c.light, c.chroma);
      if (c.shade && current && current !== 'none') { const [L, C, H] = lch(current); return reach(fromLch(clamp(L + c.shade, [0.08, 0.96]), C, H), ground, 3); }
      return current;
    };
    // A word given to some of the marks must not land on the color the others have ("navy" on a dark page is the blue a
    // group already has): it then steps toward the word's own lightness, or away from the ground. The same word gets the
    // same answer everywhere, so a mark and its key entry agree.
    const drawn = new Map(), stood = new Map();
    let dressed = false, oneColor = null;
    const alike = (a, b) => { const x = lab(a), y = lab(b); return Math.hypot(...x.map((v, i) => v - y[i])) < 0.04; };
    const standOut = (c, current) => {
      const word = lower(c.said);
      if (stood.has(word)) return stood.get(word);
      const own = tuned(c.hue, c.shade, c.light, c.chroma), [L, C, H] = lch(own), rest = [...drawn].filter(([, g]) => g.word !== word).map(([, g]) => g.color);
      const taken = [...(dressed && info.groups.length ? rest : [current]), ...stood.values()].filter((t) => /^#[0-9A-F]{6}$/i.test(t || '')), free = (t) => contrast(t, ground) >= 3 && !taken.some((k) => alike(k, t));
      const to = c.light != null && Math.abs(c.light - L) > 0.12 ? Math.sign(c.light - L) : mode === 'light' ? -1 : 1;
      const drawnAs = [own, ...[to, -to].flatMap((d) => [0.16, 0.24].map((by) => fromLch(clamp(L + d * by, [0.08, 0.96]), C, H)))].find(free) ?? own;
      stood.set(word, drawnAs);
      return drawnAs;
    };
    // Greys from ink to a mid grey that still reads, handed out dark, light, then between, so neighbours differ.
    const greys = (n) => { const steps = Array.from({ length: n }, (_, i) => reach(mix(P.ink, ground, n === 1 ? 0 : (i / (n - 1)) * (mode === 'light' ? 0.6 : 0.5)), ground, 3)); const order = []; for (let a = 0, b = n - 1; a <= b; a++, b--) { order.push(steps[a]); if (b > a) order.push(steps[b]); } return order; };
    // Group colours for a list of names. `roles` names each group's default (["up", "down", "other"]).
    const colors = (names, roles) => {
      const base = roles ? roles.map(roleColor) : env.colors.defaultColors(names);
      if (!paletteSpec) return dress(names, base);
      const filled = THIN.includes(info.main) ? false : info.main; // a palette's color is kept on a line as on a fill
      const quiet = names.map((n, i) => (roles ? roles[i] === 'other' : base[i] === P.other));
      let k = 0;
      const p = paletteSpec, seen = [];
      const out = names.map((n, i) => {
        if (p.map) { const key = Object.keys(p.map).find((g) => g === n) ?? Object.keys(p.map).find((g) => lower(g) === lower(n)); return key ? paint(p.map[key], base[i], filled) : base[i]; }
        if (quiet[i]) return P.other;
        const at = k++;
        if (p.list) {
          const c = p.list[at % p.list.length], drawnAs = paint(c, base[i], filled), word = lower(c.said ?? '');
          // Two words that land on one color ("terracotta" and "clay") are named, so the receipt can say so.
          const same = seen.find(([color, w]) => color === drawnAs && w !== word);
          if (same && !oneColor) oneColor = [same[1], word];
          seen.push([drawnAs, word]);
          return drawnAs;
        }
        const def = W.palettes[p.name], alt = def?.from === 'quick' ? S.quick?.[p.name]?.modes?.[env.mode] : null;
        if (alt?.series) return roles && alt[roles[i]] ? alt[roles[i]] : alt.series[at % alt.series.length];
        if (def?.from === 'quick' && def.fallback) { const fb = W.palettes[def.fallback]; return reach(fb.colors[at % fb.colors.length], ground, 3); }
        if (!def || def.from === 'style') return base[i];
        if (def.grey) return greys(names.filter((_, j) => !quiet[j]).length)[at];
        if (def.colors) return def.exact ? paint({ exact: def.colors[at % def.colors.length], said: `${p.name}'s ${def.colors[at % def.colors.length]}` }, base[i], filled) : reach(def.colors[at % def.colors.length], ground, 3);
        if (def.ramp) return rampOf(def.ramp)(names.length < 2 ? 0.5 : at / (names.length - 1));
        return base[i];
      });
      if (p.map) for (const g of Object.keys(p.map)) if (!['low', 'high', 'negative', 'positive', 'zero', 'below', 'above'].includes(lower(g)) && !names.some((n) => lower(n) === lower(g)) && names.some(Boolean)) said.push(`palette names ${quote(g)}, which is not a group here (groups: ${names.slice(0, 6).map(quote).join(', ')})`);
      return dress(names, out);
    };
    // The groups with the rules laid over them. Those no word recolored are kept for the words to differ from.
    const dress = (names, list) => {
      ensureAll();
      stood.clear();
      dressed = true;
      names.forEach((n, i) => { const c = groupProps[n]?.color; if (c?.apart || !info.groups.includes(n)) drawn.delete(n); else drawn.set(n, { color: groupPaint(n, list[i]), word: c?.said && lower(c.said) }); });
      return list.map((c, i) => groupPaint(names[i], c));
    };
    const rampOf = (stops) => (t) => { const x = clamp(t, [0, 1]) * (stops.length - 1), k = Math.min(stops.length - 2, Math.floor(x)); return mix(stops[k], stops[k + 1], x - k); };
    // A continuous palette: ramps for one-sided values, diverging for signed ones. Stops come from the palette map or a ramp name.
    const ramp = (fallback) => {
      const p = paletteSpec;
      if (p?.name && W.palettes[p.name]?.ramp) return rampOf(W.palettes[p.name].ramp);
      if (p?.name === 'grey') return rampOf([ground, P.ink].map((c, i) => (i ? c : mix(ground, P.ink, 0.06))));
      if (p?.map && (p.map.low || p.map.high)) return rampOf([paint(p.map.low, P.low), paint(p.map.high, P.high)]);
      if (p?.list?.length >= 2) return rampOf(p.list.map((c) => paint(c, P.high)));
      return fallback;
    };
    const diverge = (fallback) => {
      const p = paletteSpec, m = p?.map;
      if (m && (m.negative || m.positive || m.below || m.above)) { const neg = paint(m.negative ?? m.below, P.negative), pos = paint(m.positive ?? m.above, P.positive), zero = paint(m.zero, P.zero); return (t) => mix(zero, t < 0 ? neg : pos, Math.min(1, Math.abs(t))); }
      if (p?.list?.length >= 2) { const neg = paint(p.list[0], P.negative), pos = paint(p.list.at(-1), P.positive), zero = p.list.length > 2 ? paint(p.list[1], P.zero) : P.zero; return (t) => mix(zero, t < 0 ? neg : pos, Math.min(1, Math.abs(t))); }
      if (p?.name === 'grey') return (t) => mix(P.zero, P.ink, Math.min(1, Math.abs(t)) * 0.85);
      return fallback;
    };

    // Per type and item: the properties the rules set, in order (later rules win). Whole groups also reach the key.
    const props = {}, groupProps = {}, extraKeys = [], ruleHits = [];
    const SHAPES = ['circle', 'square', 'triangle', 'diamond', 'cross', 'plus', 'triangle-down', 'star'], DASHES = ['', '6 4', '1.5 3.5', '8 4 2 4', '12 6', '3 3'];
    const rules = look?.rules || [], hitsOf = rules.map(() => 0), partsOnly = {};
    const PARTS = ['title', 'axis', 'tick', 'key', 'caption', 'name', 'rule'];
    // What a mark type takes in this kind: some drawings honor less of it than the type could.
    const canOf = (type) => types[type]?.can ?? CAN[type];
    const namesType = (sel, type) => (sel.mark || []).some((m) => info.typeOf(m) === type) || (sel.any || []).some((s) => info.typeOf(s) === type) || (sel.or || []).some((x) => namesType(x, type));
    // The rules for one mark type, evaluated once, the first time a mark of that type is drawn or checked.
    const ensure = (type) => {
      if (done[type]) return;
      done[type] = true;
      rules.forEach((r) => {
        const spec = types[type];
        if ((!spec && !PARTS.includes(type)) || idleHere(adapter, type)) return;
        const items = spec?.each || spec?.of || spec?.single || cache[type] ? itemsOf(type) : null;
        // Parts that go with a mark (its error bar, its raw points, the risk table) change only when a rule names them.
        if (spec?.aside && !namesType(r.marks, type)) return;
        let hit, kept = null;
        if (!items || (spec?.of && !namesType(r.marks, type))) {
          if (!namesType(r.marks, type)) return;
          hit = 'all';
        } else hit = pick(r.marks, type, spec?.of ? types[spec.of] : spec, items, info).hit;
        // "only" keeps whole marks in color. One that finds some points of a line but no line would gray the other points
        // and leave every line as it was, so it is said instead.
        const main = info.main, mainSpec = types[main];
        if (r.only && hit !== 'all' && hit.size && type !== main && mainSpec?.each && !deferred(main) && !namesType(r.marks, type) && !pick(r.marks, main, mainSpec, itemsOf(main), info).hit.size) { partsOnly[rules.indexOf(r)] ??= type; return; }
        // "only" is a rule for everything it does not name, and one that finds nothing grays nothing.
        if (r.only && hit !== 'all' && hit.size) { hitsOf[rules.indexOf(r)] += hit.size; kept = hit; hit = new Set(items.filter((it) => !kept.has(it.i)).map((it) => it.i)); }
        const size = hit === 'all' ? 1 : hit.size;
        if (!size) return;
        const set = {};
        for (const [k, v] of Object.entries(r.set)) { const can = canOf(type) ?? []; const k2 = can.includes(k) ? k : SAME[type]?.[k]; if (k2 && can.includes(k2)) set[k2] = v; }
        if (!Object.keys(set).length) return;
        hitsOf[rules.indexOf(r)] += size;
        // A rule over whole groups (or all) changes their key entry; a rule over part of a group adds one.
        const groups = hit === 'all' ? [] : [...new Set(items.filter((it) => hit.has(it.i)).map((it) => it.group))];
        const whole = groups.filter((g) => g != null && items.filter((it) => it.group === g).every((it) => hit.has(it.i)));
        if (hit !== 'all' && spec?.each && hit.size < items.length && set.color?.hue != null && adapter.colorBy !== 'value') set.color = { ...set.color, apart: true };
        props[type] ??= {};
        const put = (to) => { const o = { ...(to || {}) }; for (const [k, v] of Object.entries(set)) { if (v?.reset) { delete o[k]; o['reset:' + k] = true; } else { o[k] = v; delete o['reset:' + k]; } } return o; };
        if (hit === 'all') { props[type].all = put(props[type].all); for (const i of Object.keys(props[type])) if (i !== 'all') props[type][i] = put(props[type][i]); return; }
        for (const i of hit) props[type][i] = put(props[type][i] ?? props[type].all);
        // Names borrow their marks, so a rule for them says nothing about the groups those marks are in. The few names a rule
        // singles out are printed first, so that the change is seen.
        if (type === 'name') { if (size === items.length) props[type].all = put(props[type].all); else if (size <= (S.marks.namesUpTo ?? 8)) for (const i of hit) props[type][i].lift = true; return; }
        if (type === info.main || ['line', 'area'].includes(type)) for (const g of whole) groupProps[g] = { ...put(groupProps[g]), type };
        // Marks a rule singled out (some of a group, or chosen by value) draw in front and are named first.
        if (['color', 'size', 'shape', 'ring'].some((k) => set[k] && !set[k].reset) && (!whole.length || byValue(r.marks)) && spec?.each && items.length > 1) for (const i of kept ?? hit) (props[type][i] ??= { ...props[type].all }).lift = true;
        // A rule chosen by value ("p < 0.05", top 10) always says itself in the key, and groups that end up looking
        // the same as it are folded under its name; a rule over part of a group adds an entry too.
        const mainLike = type === info.main || (types[info.main]?.each == null && type === 'point');
        // What a later rule draws differently no longer belongs to an earlier rule's key entry.
        if (mainLike && (set.color || set.shape)) for (const x of extraKeys) for (const i of hit) if ((set.color && x.set.color) || (set.shape && x.set.shape)) x.hit.delete(i);
        if ((!whole.length || adapter.colorBy === 'value' || byValue(r.marks)) && ((set.color && !set.color.reset) || (set.shape && !set.shape.reset)) && set.key !== false && mainLike && !spec?.single) extraKeys.push({ name: set.key || (r.only || ((r.marks.not || quiet(set.color)) && !named(r.marks)) ? 'Others' : describe(r.marks, spec, hit.size)), set, type, rule: true, hit: new Set(hit), items });
        if (set.label === true || typeof set.label === 'string') labelRules.push({ value: byValue(r.marks), hits: hit.size });
      });
    };
    const ensureAll = () => { for (const t of [...Object.keys(types), ...PARTS]) ensure(t); };
    // Names on marks. Unset, the default names a few marks. A label rule chosen by value ("label the top 10",
    // "p < 1e-10") names exactly those marks; a label rule by name adds those names to the default's.
    const labelRules = [];
    const labelMode = () => { ensureAll(); if (look?.labels != null) return look.labels; if (preset.labels) return preset.labels; return labelRules.some((l) => l.value) ? 'none' : 'auto'; };
    // Marks a rule turns gray, or picks by what they are not ("all but TP53"), are the rest of the figure.
    const named = (sel) => !!(sel.any || sel.name || sel.where || sel.top || sel.bottom);
    const quiet = (c) => !!c && (c.pair ? quiet(c.pair.light) && quiet(c.pair.dark) : c.role === 'other' || c.role === 'muted' || (!!c.exact && lch(c.exact)[1] < 0.02));
    function describe(sel, spec, count) {
      const n = sel.any?.length === 1 && counted(sel.any[0]);
      if (n) sel = n;
      if (sel.any) return sel.any.slice(0, 3).join(', ') + (sel.any.length > 3 ? ` and ${sel.any.length - 3} more` : '');
      if (sel.name) return sel.name.slice(0, 3).join(', ') + (sel.name.length > 3 ? ` and ${sel.name.length - 3} more` : '');
      const label = (f) => spec?.fields?.[fieldOf(spec, f)]?.label ?? f;
      if (sel.where) return sel.where.map((alt) => alt.map((t) => `${t.abs ? '|' + label(t.field) + '|' : label(t.field)} ${{ '>': '>', '<': '<', '>=': '≥', '<=': '≤', '=': '=', '!=': '≠', in: 'from' }[t.op] ?? ''} ${t.op === 'in' ? `${t.a} to ${t.b}` : t.a ?? t.text}`).join(', ')).join(' or ');
      if (sel.top) return `Top ${sel.top}`;
      if (sel.bottom) return `Lowest ${sel.bottom}`;
      return `${count} marked`;
    }
    function notApplied(r, n) {
      const what = r.only ? 'only' : r.at < 0 ? 'the look' : `rule ${r.at + 1}`;
      const plural = (t) => ({ box: 'boxes', error: 'error bars', raw: 'raw points', risk: 'numbers at risk' })[t] ?? `${t}s`;
      const andList = (w, and = 'and') => (w.length > 1 ? `${w.slice(0, -1).join(', ')} ${and} ${w.at(-1)}` : w[0] ?? '');
      const drawn = () => Object.keys(types).filter((t) => types[t]?.open && itemsOf(t).length).map(plural);
      const drawnWords = () => (drawn().length ? ` (it draws ${andList(drawn())})` : '');
      const reach = r.marks.mark?.length ? r.marks.mark : r.marks.main ? [info.main] : Object.keys(types);
      if (adapter.deferred && !Object.keys(usedGiven).length) return null;
      if (partsOnly[n]) return `${what}: this picks ${partsOnly[n]} marks, not whole ${info.main}s; name the ${info.main}s to keep in color, such as {"only": [${info.groups.slice(0, 2).map(quote).join(', ')}]}`;
      const takes = (ty, k) => !!canOf(ty)?.includes(SAME[ty]?.[k] && !canOf(ty).includes(k) ? SAME[ty][k] : k), sets = Object.keys(r.set);
      const cannot = (t) => `${what}: ${sets.join(', ')} does not apply to ${r.marks.mark?.join(' or ') ?? t} marks here (${canOf(t) ? `they take ${canOf(t).filter((k) => k !== 'key').join(', ')}` : `marks here: ${Object.keys(types).join(', ')}`})`;
      const aims = [...(r.marks.mark || []), ...(r.marks.any || []).map(markTypeOf)].map((t) => (t ? info.typeOf(t) : t));
      const missing = (t) => idleHere(adapter, t) || (['error', 'raw', 'risk'].includes(t) && !adapter.deferred && !itemsOf(t).length);
      // A plot draws some kinds of marks and not others: a rule for one it lacks says what it draws.
      const undrawn = (t) => !!types[t]?.open && !idleHere(adapter, t) && !itemsOf(t).length;
      if (aims.length && aims.every(undrawn)) return `${what}: this figure draws no ${andList([...new Set(aims)].map(plural), 'or')}${drawnWords()}`;
      if (aims.length && aims.every(missing)) return `${what}: ${W.idle[aims[0]]}`;
      if (aims.length && aims.every((t) => types[t]) && !aims.some((t) => sets.some((k) => takes(t, k)))) return cannot(aims[0]);
      if (reach.length && reach.every((t) => deferred(t) || types[t]?.of && deferred(types[t].of))) return reach.some((t) => sets.some((k) => takes(t, k))) ? null : cannot(reach[0]);
      if (adapter.engine === 'mermaid' && !Object.values(types).some((sp) => sp.each)) return `${what}: ${adapter.note ?? 'this figure styles only as a whole'}`;
      const named = (r.marks.any && !r.marks.any.some(counted) && r.marks.any) || r.marks.name || r.marks.group;
      // Groups first, then mark names; each once; the closest by their first letters lead.
      // One group's marks go by their own label: "5 mg", not "5 mg, IL-6".
      const own = (it) => (info.groups.length === 1 && typeof it.v.category === 'string' ? it.v.category : it.name);
      const all = named ? [...new Set([...info.groups, ...Object.keys(types).filter((t) => types[t]?.each).flatMap((t) => itemsOf(t).map(own)).filter(Boolean)])] : [];
      const found = named && named.some((q) => markTypeOf(String(q)) || all.some((x) => wild(String(q), x)));
      if (named && !found) {
        const head = (x, q) => { const a = lower(x), b = lower(String(q)).replace(/\*/g, ''); let k = 0; while (k < a.length && a[k] === b[k]) k++; return k; };
        const near = all.map((x) => [x, Math.max(...named.map((q) => head(x, q)))]).filter(([, k]) => k >= 2).sort((a, b) => b[1] - a[1]).map(([x]) => x).slice(0, 4);
        const first = [...new Set([...near, ...info.groups, ...all])].slice(0, 6);
        return `${what}: nothing is named ${named.slice(0, 3).map(quote).join(' or ')} here ${all.length ? `(names include ${first.map(quote).join(', ')}${all.length > 6 ? ` and ${all.length - 6} more` : ''})` : '(this figure names no marks)'}`;
      }
      // The mark type a test was meant for: the first that has every field it names (points on a line chart).
      const wants = (r.marks.where || []).flat().map((c) => c.field).filter((f) => !['group', 'name'].includes(lower(f)));
      const t = r.marks.mark?.[0] ?? (wants.length ? Object.keys(types).find((ty) => types[ty]?.each && wants.every((f) => fieldOf(types[ty], f))) : null) ?? info.main, spec = types[t];
      const texty = (r.marks.where || []).flat().filter((c) => c.text != null && !['group', 'name'].includes(lower(c.field)) && spec && fieldOf(spec, c.field) && itemsOf(t).some((it) => typeof it.v[fieldOf(spec, c.field)] === 'number'));
      if (texty.length) return `${what}: ${texty.map((c) => c.field).join(' and ')} ${texty.length > 1 ? 'are numbers' : 'is a number'} here, so "${texty[0].field} ${texty[0].op} ${texty[0].text}" needs a number`;
      const bad = spec ? unknownFields(r.marks, spec) : [];
      if (bad.length) return `${what}: ${t} marks have no field ${bad.map(quote).join(' or ')} (fields: ${fieldWords(spec)})`;
      // A range the data never reaches: say where it does run, so the next try lands.
      if (r.marks.where && spec) {
        const parts = r.marks.where.flat().filter((c) => typeof c.a === 'number').map((c) => { const f = fieldOf(spec, c.field), v = itemsOf(t).map((it) => it.v[f]).filter((x) => typeof x === 'number').map((x) => (c.abs ? Math.abs(x) : x)); return v.length ? `${c.abs ? '|' + c.field + '|' : c.field} here runs from ${num(Math.min(...v))} to ${num(Math.max(...v))}` : null; }).filter(Boolean);
        if (parts.length) return `${what}: no ${t} matches ${describe(r.marks, spec, 0)}; ${parts.join(', ')}`;
      }
      // Top and bottom rank by the marks' own value: marks that hold none need "by".
      const ends = (r.marks.any?.length === 1 && counted(r.marks.any[0])) || r.marks, count = ends.top ?? ends.bottom;
      const byField = spec && count != null && ends.by != null ? fieldOf(spec, ends.by) : null;
      if (byField && !itemsOf(t).some((it) => typeof it.v[byField] === 'number')) {
        const first = Object.keys(spec.fields || {}).find((f) => itemsOf(t).some((it) => typeof it.v[f] === 'number'));
        return `${what}: ${t} marks have no numbers in ${quote(ends.by)} to rank by; say a field with numbers${first ? `, such as {"${ends.top != null ? 'top' : 'bottom'}": ${count}, "by": ${quote(first)}}` : ''} (fields: ${fieldWords(spec)})`;
      }
      if (spec && count != null && ends.by == null && spec.rank && !itemsOf(t).some((it) => typeof it.v[spec.rank] === 'number')) {
        const first = Object.keys(spec.fields || {}).find((f) => itemsOf(t).some((it) => typeof it.v[f] === 'number'));
        return `${what}: ${t} marks have no ${spec.rank} to rank by; say which field${first ? `, such as {"${ends.top != null ? 'top' : 'bottom'}": ${count}, "by": ${quote(first)}}` : ''} (fields: ${fieldWords(spec)})`;
      }
      if (!Object.keys(types).some((ty) => sets.some((k) => takes(ty, k))) || (r.marks.mark && !r.marks.mark.some((m) => types[m] || ['title', 'axis', 'tick', 'key', 'caption'].includes(m)))) return cannot(t);
      return `${what}: no mark matches it`;
    }

    // One mark's style. `base` is what the drawing would use with no look; anything the look does not set is kept as is.
    const style = (type, i, base = {}) => {
      ensure(type);
      const own = i != null ? props[type]?.[typeof i === 'object' ? i.i : i] : null;
      const p = { ...(props[type]?.all || {}), ...(own || {}) };
      const it = i != null && types[type]?.each ? itemsOf(type)[typeof i === 'object' ? i.i : i] : null;
      const out = { ...base };
      const thin = THIN.includes(type);
      if (shapesOn && it?.group != null && ['point', 'node'].includes(type)) { const k = info.groups.indexOf(it.group); out.shape = SHAPES[k % SHAPES.length]; }
      if (shapesOn && it?.group != null && type === 'line') { const k = info.groups.indexOf(it.group); out.dash = DASHES[k % DASHES.length] || undefined; }
      if (markMul !== 1 && out.size != null && ['point', 'node'].includes(type)) out.size = clamp(out.size * markMul, LIM.pointDiameter);
      if (lineMul !== 1 && out.width != null && thin) out.width = clamp(out.width * lineMul, LIM.lineWidth);
      if (p.color && adapter.tone) { const t = toneOf(p.color); if (t) out.tone = t; else said.push(`${quote(p.color.said)} is not one of the app's colors, so the text keeps its own; say muted, accent, info, success or warning`); }
      else if (p.color) out.color = paint(p.color, out.color, type);
      if (p.edge) out.edge = paint(p.edge, out.edge ?? P.ink, true);
      if (p.size) {
        const range = ['name', 'title', 'axis', 'tick', 'key', 'caption', 'word', 'risk'].includes(type) ? LIM.text : type === 'bar' ? [0.05, 3] : LIM.pointDiameter;
        out.size = applyAmount(p.size, out.size, range);
        // A point made larger grows by a step the eye catches among many: at least 6 px of diameter per doubling.
        if (['point', 'node', 'censor', 'raw'].includes(type) && p.size.mul > 1 && base.size != null) out.size = clamp(Math.max(out.size, base.size * (markMul || 1) + 6 * (Math.min(p.size.mul, LIM.multiplier[1]) - 1)), range);
        if (p.size.abs != null && out.size !== p.size.abs) said.push(`${type} size ${p.size.abs} px is outside ${range[0]} to ${range[1]} px, so ${out.size} px is used`);
        if (p.size.mul != null && (p.size.mul < LIM.multiplier[0] || p.size.mul > LIM.multiplier[1])) said.push(`size ${amountText(p.size)} is more than the layer allows, so x${clamp(p.size.mul, LIM.multiplier)} is used`);
      }
      if (p.width) out.width = applyAmount(p.width, out.width ?? 1, LIM.lineWidth);
      if (p.opacity) { const before = out.opacity ?? 1; out.opacity = clamp(p.opacity.abs ?? before * p.opacity.mul, LIM.opacity); if (p.opacity.mul > 1 && before >= 1) said.push(`${type} marks are already fully opaque`); }
      for (const k of ['shape', 'hollow', 'dash', 'label', 'hidden', 'order']) if (p[k] !== undefined) out[k] = p[k];
      if (p.ring) out.ring = p.ring === true ? P.ink : paint(p.ring, P.ink, true);
      // Marks a rule singled out (a colour, a size, a shape or a ring on some of them) draw in front and are named
      // first, so the change is seen; order "back" keeps them behind.
      if (own?.lift && out.order !== 'back' && !out.hidden) out.lift = true;
      for (const k of Object.keys(out)) if (out[k]?.reset) delete out[k];
      return out;
    };
    // Interface parts take the app's tones, never a colour: blue to info, green to success, amber to warning, grey to muted.
    function toneOf(c) {
      if (c.role === 'other') return 'muted';
      if (c.role === 'muted' || TONES[c.role]) return c.role;
      if (c.hue == null) return null;
      const h = c.hue;
      return h >= 200 && h < 300 ? 'info' : h >= 100 && h < 200 ? 'success' : h >= 40 && h < 100 ? 'warning' : 'accent';
    }
    const groupPaint = (name, c) => (ensureAll(), groupProps[name]?.color ? paint(groupProps[name].color, c, groupProps[name].type) : c);
    // The key follows the marks: colour and shape of whole groups, hidden groups gone, and one entry per partial highlight.
    const key = (entries) => {
      ensureAll();
      if (legend === 'none' || legend === 'marks') return null;
      const out = entries.filter((e) => !groupProps[e.group ?? e.name]?.hidden && groupProps[e.group ?? e.name]?.key !== false).map((e) => {
        const g = groupProps[e.group ?? e.name] || {}, k = info.groups.indexOf(e.group ?? e.name);
        return { ...e, ...(g.color && { color: paint(g.color, e.color, g.type) }), ...(g.opacity && { opacity: clamp(g.opacity.abs ?? g.opacity.mul, LIM.opacity) }), ...(shapesOn && k >= 0 && { shape: e.mark === 'line' ? undefined : SHAPES[k % SHAPES.length], dash: e.mark === 'line' ? DASHES[k % DASHES.length] || undefined : e.dash }), ...(g.shape && { shape: g.shape }), ...(g.hollow != null && { hollow: g.hollow }), ...(g.dash != null && { dash: g.dash }), ...(g.key && { name: g.key }) };
      });
      const mainMark = out[0]?.mark ?? (info.main === 'line' ? 'line' : info.main === 'bar' ? 'bar' : 'point');
      // A group whose every mark a rule with its own entry now draws is described by those entries, not its own.
      const live = extraKeys.filter((x) => x.hit.size);
      const covered = new Set(live.flatMap((x) => [...x.hit]));
      const items0 = live[0]?.items ?? [], orig = [...out];
      // A shape-only entry takes its marks' colour when they share one group, else the ink: the shape is what it names.
      const ownColor = (x) => { const gs = new Set(x.items.filter((m) => x.hit.has(m.i)).map((m) => m.group)), e = gs.size === 1 && orig.find((o) => (o.group ?? o.name) === [...gs][0]); return e ? e.color : gs.size > 1 ? P.ink : orig[0]?.color ?? P.ink; };
      for (let k = out.length - 1; k >= 0; k--) { const g = out[k].group ?? out[k].name, members = items0.filter((it) => it.group === g); if (members.length && members.every((it) => covered.has(it.i))) out.splice(k, 1); }
      for (const x of live) out.push({ name: x.name, color: x.set.color && !x.set.color.reset ? paint(x.set.color, P.ink, x.type) : ownColor(x), mark: x.type === 'line' ? 'line' : x.type === 'bar' ? 'bar' : mainMark, shape: x.set.shape?.reset ? undefined : x.set.shape, hollow: x.set.hollow, rule: true });
      // Entries that now look the same share one: "Up and Down", or the rule's own name when a rule made them alike.
      const same = (a, b) => a.color === b.color && (a.mark ?? 'point') === (b.mark ?? 'point') && (a.shape ?? 'circle') === (b.shape ?? 'circle') && !!a.hollow === !!b.hollow && (a.dash || '') === (b.dash || '');
      const merged = [];
      for (const e of out) { const m = merged.find((x) => same(x, e)); if (m) { (e.rule ? m.rules : m.names).push(e.name); } else merged.push({ ...e, names: e.rule ? [] : [e.name], rules: e.rule ? [e.name] : [] }); }
      const join = (ns) => [...new Set(ns)].reduce((t, n, k, a) => (k === 0 ? n : k === a.length - 1 ? `${t} and ${n}` : `${t}, ${n}`), '');
      return merged.map(({ names, rules: rs, rule: _r, ...e }) => ({ ...e, name: join([...rs, ...names]) }));
    };
    // The name a rule gives a whole group in the key, which the end of its line and its row of a table say too.
    const called = (name) => { ensureAll(); const own = groupProps[name]?.key; return typeof own === 'string' ? own : name; };
    // Figure-wide: text, size, font, axes. Each answers from the default the drawing passes in.
    const textRange = forPrint(look) ? LIM.printText : LIM.text;
    const text = (px) => (look?.text || textMul !== 1 ? clamp(applyAmount(look?.text, px * textMul, textRange), textRange) : px);
    // The share of a band a bar takes: "gap": "larger" widens the space between bars, "none" closes it.
    const gap = (share) => { const g = look?.gap; if (!g) return share; if (g.abs === 0) return 1; const space = clamp(applyAmount(g, 1 - share, [0, 0.8]), [0, 0.8]); return clamp(1 - space, [0.2, 1]); };
    const width = (avail, natural = avail) => { const w = look?.width; if (!w) return avail; const v = w.frac != null ? avail * w.frac : applyAmount(w, natural, LIM.width); return Math.max(LIM.width[0], Math.min(avail, v)); };
    const height = (w, natural, asked) => { const h = look?.height; if (!h) return natural; const out = h.aspect != null ? w * h.aspect : applyAmount(h, natural, LIM.height); return Math.round(clamp(out, LIM.height)); };
    const axisOf = (k) => look?.[k] || null;
    // The values on an axis, then the ends of the error bars and the raw points on it (`also`), where a logarithm can hold them.
    const range = (k) => {
      // An axis a log scale cannot draw has no range to take one from, so no page draws it.
      const f = adapter.axes?.[k]; if (!f || f.linear) return null;
      const v = itemsOf(f.mark).map((it) => it.v[f.field]).filter((x) => typeof x === 'number');
      if (!v.length) return null;
      const ends = v.some((x) => x <= 0) ? [] : Object.entries(f.also || {}).flatMap(([t, fields]) => itemsOf(t).flatMap((it) => fields.map((q) => it.v[q]))).filter((x) => typeof x === 'number' && x > 0);
      return [...v, ...ends].reduce(([a, b], x) => [Math.min(a, x), Math.max(b, x)], [Infinity, -Infinity]);
    };
    // What the figure says about its own look: hidden marks, a cut axis, a key moved into the text alternative.
    const note = (s) => notes.includes(s) || notes.push(s);
    const report = () => { ensureAll(); for (const c of info.clash) noted.push(`${quote(c)} is both a mark word and a name here, so the name was used; {"mark": "${markTypeOf(c)}"} means every ${markTypeOf(c)}`); return [...new Set([...rules.map((r, n) => (hitsOf[n] ? null : notApplied(r, n))).filter(Boolean), ...said])]; };
    const applied = () => (ensureAll(), rules.filter((_, n) => hitsOf[n] > 0));
    return { on: !!look, look, mode, paint, colors, ramp, diverge, style, key, called, text, width, height, axis: axisOf, range, font: look?.font, legend, get labels() { return labelMode(); }, grid, gap, bars: look?.bars, shapes: shapesOn, get oneColor() { return oneColor; }, noted: () => (ensureAll(), [...new Set(noted)]), clash: info.clash, items: itemsOf, singled: (type) => (ensure(type), new Set(Object.keys(props[type] ?? {}).filter((i) => props[type][i].lift).map(Number))), use: (type, items) => itemsOf(type, items), get groups() { for (const t of Object.keys(types)) if (types[t]?.each) itemsOf(t); ensureAll(); return info.groups; }, deferred, note, notes, report, applied, ensureAll };
  };

  // A setting, or a part of the page, that this kind never has: its adapter lists them, and a kind with no axes or no bars
  // needs no list. Nothing is known of a kind whose drawing is a script's.
  const idleHere = (adapter, k) => !adapter.deferred && !!(adapter.idle?.includes(k) || (['grid', 'tick', 'axis'].includes(k) && !adapter.axes) || (k === 'gap' && adapter.main !== 'bar') || (k === 'bars' && !adapter.turns));
  // What is left of a look without the settings that change nothing in this kind, and a line for each of those.
  const unfit = (look, kind, payload) => {
    const adapter = A[kind] || { marks: {} };
    const rest = { ...look }, left = [], drop = (k, why = W.idle[k]) => { left.push(`${k}: ${why}`); delete rest[k]; };
    for (const k of ['height', 'labels', 'shapes', 'gap', 'bars', 'palette']) if (look[k] != null && look[k] !== false && idleHere(adapter, k)) drop(k);
    // A figure that shows every name or none takes "none" alone.
    if (rest.labels != null && (typeof rest.labels === 'number' || ['fewer', 'more'].includes(rest.labels)) && idleHere(adapter, 'some')) drop('labels', W.idle.some);
    if (rest.palette && kind === 'mermaid' && /^\s*(graph|flowchart|sequenceDiagram|classDiagram|stateDiagram|erDiagram|mindmap)/m.test(payload?.code ?? '')) drop('palette', W.idle.plain);
    const named = W.palettes[look.palette?.name];
    if (rest.palette && adapter.colorBy === 'value' && (named?.colors || named?.from === 'quick')) drop('palette', W.idle.values);
    if (look.grid && idleHere(adapter, 'grid')) drop('grid');
    if (look.legend && look.legend !== 'auto' && idleHere(adapter, 'legend')) drop('legend');
    else if (['bottom', 'right'].includes(look.legend) && adapter.idle?.includes('place')) drop('legend', W.idle.place);
    if (idleHere(adapter, 'shapes') && look.preset?.length && look.preset.every((p) => W.presets[p].redundant && !W.presets[p].palette)) drop('preset', W.idle.shapes);
    return { look: rest, left };
  };
  // A custom figure's script draws what it likes. The page prints its title and caption, and Biorouter's helpers follow a
  // look by themselves; the rest reaches the drawing only through `useLook`. With no such call, this is what is left of the
  // look, and what it asks that the script will not do.
  const unread = (look, { html = '', css = '', script = '' } = {}) => {
    const text = [html, css, script].join('\n'), calls = (...names) => names.some((n) => new RegExp(`\\b${n}\\s*\\(`).test(text));
    if (calls('useLook')) return { look, left: [] };
    const figure = calls('figure'), axes = calls('axes'), keyed = figure && /\bkey\b/.test(text), tones = calls('colors', 'ramp', 'diverge');
    // Sizes the script fixes itself, as CSS, as an attribute or as a canvas font; and the series colors, which the page recolors.
    const sized = /font-?size[^0-9a-z_]{0,4}[0-9.]+ *(px|pt|['"`,;)}\s]|$)|\bfont[^0-9a-z_]{1,4}\{[^}]*\bsize[^0-9a-z_]{0,3}[0-9]|\bfont[^0-9a-z_]{1,5}[^;}\n]{0,60}[0-9] *p[xt]\b/i.test(text);
    const series = tones || /--fig-series|\bstyle\s*\.\s*series|\bseries\b[^;\n]*\bstyle\b/.test(text), presets = (look.preset || []).map((p) => W.presets[p]);
    const follows = {
      text: figure || !sized, height: figure, gap: false, shapes: false, bars: false, palette: look.palette?.map ? tones : series, legend: keyed, grid: axes, labels: calls('nameMarks'),
      x: axes && !look.x?.log, y: axes && !look.y?.log, preset: presets.every((p) => (p.palette ? series : !p.redundant)),
    };
    const parts = { title: true, caption: true, key: keyed, axis: axes, tick: axes, name: calls('nameMarks', 'endLabels'), rule: calls('rule') };
    const reads = ({ marks: m }) => { const aims = [...(m.mark || []), ...(m.any || []).map(markTypeOf)]; return aims.length > 0 && aims.every((t) => parts[t]); };
    const rest = { ...look, rules: look.rules?.filter(reads) }, left = [];
    for (const [k, on] of Object.entries(follows)) if (!on && look[k] != null) { left.push(k); delete rest[k]; }
    for (const r of look.rules || []) if (!reads(r)) left.push(r.only ? 'only' : r.at < 0 ? Object.keys(r.set).join(', ') : `rule ${r.at + 1}`);
    return { look: rest, left };
  };
  // ---- check: the tool result's one line, from the look and the payload only (no drawing). Rust ports this.
  const check = (raw, kind, payload, env) => {
    const { look: asked, issues } = normalize(raw), { look, left } = !asked ? { look: asked, left: [] } : kind === 'custom' ? unread(asked, payload) : unfit(asked, kind, payload);
    const lines = issues.map((i) => i.say), done = [];
    const untaken = kind !== 'custom' ? left : !left.length ? [] : [`this figure's own script does not follow ${left.length > 1 ? `${left.slice(0, -1).join(', ')} and ${left.at(-1)}` : left[0]}; start the script with const look = V.useLook('custom') and draw with look.colors and look.style (describe_figure has the words)`];
    const envs = Array.isArray(env) ? env : [env];
    if (look) {
      const adapter = A[kind] || { marks: {} };
      // Paint every mark once in each mode, so a colour that had to move on either ground is said.
      let b;
      for (const e of envs) {
        b = bind(look, kind, payload, e);
        b.colors(b.groups.length ? b.groups : ['']);
        for (const t of Object.keys(adapter.marks || {})) for (const it of b.items(t)) b.style(t, it.i, { color: e.colors.series[0], size: 6, width: 1 });
        for (const t of ['title', 'axis', 'tick', 'key', 'caption', 'name', 'rule']) b.style(t, null, { color: e.colors.ink, size: 14, width: 1 });
        for (const l of b.report()) if (!lines.includes(l)) lines.push(l);
        for (const l of b.noted()) if (!done.includes(l)) done.push(l);
      }
      lines.push(...untaken);
      for (const k of ['x', 'y']) {
        const ax = look[k], f = adapter.axes?.[k];
        if (!ax) continue;
        // A custom figure's axes are known only when its script draws them.
        if (!adapter.axes) { if (!adapter.deferred) lines.push(`${k} does not apply: this figure has no ${k} axis`); continue; }
        if (ax.log && (!f || f.linear)) { lines.push(`${k} log scale: ${W.idle[f?.linear ?? 'log']}`); continue; }
        if (ax.log && f && !b.deferred(f.mark)) { const vals = (adapter.marks[f.mark] ? b.items(f.mark) : []).map((it) => it.v[f.field]).filter((v) => typeof v === 'number'); const bad = vals.filter((v) => v <= 0).length; if (bad) lines.push(`${k} log scale was not used: ${bad} value${bad > 1 ? 's are' : ' is'} 0 or below`); }
      }
      if (look.legend === 'marks' && !adapter.directKey) lines.push(`legend "marks" is not available for ${kind}; the key stays ${adapter.directKey === false ? 'at the top' : 'as it was'}`);
    }
    const reader = look ? [...done.map((model) => ({ model })), ...readerNotes(look, kind, payload, envs[0])] : [];
    return { look: asked, canonical: canonical(asked), lines, reader, say: say(lines, reader) };
  };
  // The names under a chart's bars (`turns` names where the payload keeps them, "labels" or "points.label"), and how long the
  // longest is in letters. Past about 9 em (18 letters) a name cannot stand turned under its bar, so the bars may lie down.
  const LONG_BAR_NAME = 18, SIDEWAYS = 'the bars may run sideways so their names fit, unless the look says {"bars": "upright"}';
  const longestBarName = (adapter, payload) => {
    const [list, key] = String(adapter.turns || '').split('.'), v = payload?.[list];
    return Array.isArray(v) ? Math.max(0, ...v.map((x) => (key ? x?.[key] : x)).filter((n) => typeof n === 'string').map((n) => [...n].length)) : 0;
  };
  // Changes that are done as asked but may mislead or be hard to read: said in the figure, and in one line to the model.
  const readerNotes = (look, kind, payload, env) => {
    const out = [], b = bind(look, kind, payload, env), adapter = A[kind] || { marks: {} };
    let hidden = 0;
    for (const t of Object.keys(adapter.marks || {})) if (t !== 'name' && !adapter.marks[t].aside) for (const it of b.items(t)) if (b.style(t, it.i, {}).hidden) hidden++;
    if (hidden) out.push({ figure: `${hidden} ${hidden === 1 ? 'mark is' : 'marks are'} hidden at the reader's request.`, model: `${hidden} hidden ${hidden === 1 ? 'mark is' : 'marks are'} said in the figure's note` });
    const zero = adapter.zero;
    if (zero && look[zero]?.log && b.range(zero)?.[0] > 0) out.push({ figure: `The ${zero} axis is logarithmic, so bar lengths are not proportional to the values.`, model: `bars on a log axis are said in the figure's note` });
    if (zero && look[zero]?.min > 0) out.push({ figure: `The ${zero} axis starts at ${look[zero].min}, not 0, so bar lengths are not proportional.`, model: `the cut ${zero} axis is said in the figure's note` });
    const groups = b.groups, cs = groups.length > 1 ? b.colors(groups) : [];
    const shaped = ['point', 'node'].includes(adapter.main || 'point') || adapter.main === 'line';
    const would = shaped ? '; a shape per group (shapes: true) would' : '', apart = new Set(cs).size;
    if (b.oneColor && !b.shapes) out.push({ model: `${quote(b.oneColor[0])} and ${quote(b.oneColor[1])} are one color here, so color no longer tells every group apart${would}` });
    else if (cs.length > 1 && apart === 1 && !b.shapes) out.push({ model: `every group now has one color, so color no longer tells them apart${would}` });
    // A palette with fewer colors than groups starts again from its first: say which share.
    else if (look.palette && adapter.colorBy !== 'value' && apart < cs.length && !b.shapes) out.push({ model: `${cs.length} groups now share ${apart} colors, so color no longer tells every group apart${would}` });
    // Red with green: only when the look brought colours in, and only true red with true green. The style's own colours
    // never count: its blue and terracotta were chosen to be told apart, and its terracotta sits near red's hue.
    // Only colours the look really drew count: a rule that matched nothing brings no colour in.
    const ruled = b.applied().filter((r) => !r.only && r.set.color && !r.set.color.reset);
    const recoloured = look.palette || ruled.length || (look.preset || []).some((p) => W.presets[p]?.palette);
    const inPlay = [...(adapter.colorBy === 'value' ? [env.colors.negative, env.colors.positive] : cs), ...ruled.map((r) => b.paint(r.set.color, env.colors.ink, 'point'))];
    const house = new Set([...(env.colors.series || []), env.colors.negative, env.colors.positive, env.colors.up, env.colors.down].filter(Boolean).map((c) => c.toUpperCase()));
    const is = (c, h, w) => { if (!/^#[0-9A-F]{6}$/i.test(c || '') || house.has(c.toUpperCase())) return false; const [, C, H] = lch(c); return C > 0.08 && hueGap(H, h) < w; };
    const red = inPlay.some((c) => is(c, 27, 14)), green = inPlay.some((c) => is(c, 145, 25));
    if (recoloured && red && green && !b.shapes) out.push({ model: `red with green is hard to tell apart for about 1 in 12 men; ${shaped ? 'shapes: true would help' : 'blue with orange would not be'}` });
    const narrower = look.width && (look.width.frac < 1 || look.width.mul < 1), bigger = look.text && (look.text.mul > 1 || look.text.add > 0 || look.text.abs > CHAT_TEXT);
    if (narrower && bigger) out.push({ model: 'a narrower figure with larger text holds fewer names, so some labels may drop' });
    if (adapter.engine && (look.height?.mul > 1 || look.height?.add > 0)) out.push({ model: 'a diagram uses more height only where it was shrunk to fit; larger text makes it bigger' });
    if (look.legend === 'none' && groups.length > 1) out.push({ model: 'the key is hidden; the text alternative still names the colors, so say them in your answer if the reader needs them' });
    // A change that leaves the figure as it was is said, so the reader is not promised a difference they will not see.
    const already = [];
    if (look.legend === 'marks' && adapter.directKey) already.push('legend "marks" is how this figure already names its series');
    if (look.legend === 'top' && adapter.directKey === false) already.push('the key is already at the top');
    if (look.legend === 'auto') already.push('legend "auto" is the default');
    if (look.grid === false) already.push('the default draws no grid');
    if (look.labels === 'auto') already.push('labels "auto" is the default');
    if (look.shapes === false && !(look.preset || []).some((p) => W.presets[p]?.redundant)) already.push('shapes are off by default');
    if (look.palette?.name === 'default') already.push('palette "default" is the default');
    if (look.width?.frac === 1) already.push('the figure already takes the full width');
    if (already.length) out.push({ model: `${already.join('; ')}, so nothing changed there` });
    // A taller figure than the ceiling allows, at the chat's usual width (the drawing holds it there too).
    if (look.height && !look.height.reset && look.height.aspect == null) { const nat = Math.round(Math.min(S.size.maxHeight, Math.max(S.size.minHeight, 720 * S.size.aspect))), raw = look.height.abs ?? (look.height.add != null ? nat + look.height.add : nat * look.height.mul); if (raw > LIM.height[1]) out.push({ model: `the height is held at ${LIM.height[1]} px` }); }
    // A bar chart lays its bars on their side when the names do not fit under them, at a narrow width or with long names:
    // said, as it was not asked, with how to keep them standing.
    const narrow = look.width && (['mm', 'cm', 'in'].includes(look.width.unit) || (look.width.abs != null && look.width.abs < 560) || look.width.frac < 1 || look.width.mul < 1);
    if (adapter.turns && !look.bars && !barsOf(payload?.bars) && (narrow || longestBarName(adapter, payload) > LONG_BAR_NAME)) out.push({ model: SIDEWAYS });
    if (look.x?.title === false || look.y?.title === false || (look.rules || []).some((r) => r.marks.any?.some((s) => markTypeOf(s) === 'axis') && r.set.hidden)) out.push({ model: 'an axis has no title now, which is hard to read' });
    return out;
  };
  const say = (lines, reader) => {
    const parts = [];
    if (lines.length) parts.push('Not applied as asked: ' + lines.join('; ') + '.');
    const m = reader.map((r) => r.model).filter(Boolean);
    if (m.length) parts.push('Done as asked, but ' + m.join('; ') + '.');
    return parts.length ? 'Look: ' + parts.join(' ') : '';
  };

  // A color in words for the text alternative: "dark blue", "gray".
  const colorName = (hex) => { if (!/^#[0-9A-F]{6}$/i.test(hex || '')) return 'colored'; const [L, C, H] = lch(hex); if (C < 0.035) return L < 0.3 ? 'black' : L > 0.9 ? 'white' : 'gray'; const words = { red: 29, orange: 58, yellow: 100, green: 150, teal: 190, blue: 250, purple: 315, pink: 352 }; let best = 'red', gap = 999; for (const [w, h] of Object.entries(words)) { const d = hueGap(H, h); if (d < gap) { gap = d; best = w; } } return (L < 0.45 ? 'dark ' : L > 0.8 ? 'light ' : '') + best; };
  // The fields a quick look covers: when the person picks Other colors, the model's palette steps aside, and so on.
  const uncover = (look, names) => {
    if (!look || !names?.length) return look;
    const out = { ...look };
    for (const n of names) for (const k of W.quickCovers?.[n] ?? []) delete out[k];
    return Object.keys(out).length ? out : null;
  };
  // The quick looks that change something in this figure, so a choice under it is never one that does nothing.
  const offers = (kind, payload) => Object.entries({ larger: { text: 'x1.15' }, fewer: { labels: 'fewer' }, other: { palette: 'other' } })
    .filter(([, set]) => !unfit(normalize(set).look, kind, payload).left.length).map(([name]) => name);
  return { normalize, canonical, merge, uncover, offers, bind, check, colorName, notesFor: readerNotes, color, amount, contrast, reach, lch, fromLch, mix, markTypeOf, CAN };
};
