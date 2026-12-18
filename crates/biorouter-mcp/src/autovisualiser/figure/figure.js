// The page side of an HTML figure. Rust writes the style, this css and figureCore ahead of it.
(() => {
  const query = new URLSearchParams(location.search);
  // Quick changes a person chose (Larger text, Fewer labels, Other colors), by name from the style's own `quick` list.
  // The host only names them; the values are the style file's, so a frame never takes a look from outside.
  const merge = (a, b) => (b && typeof b === 'object' && !Array.isArray(b) && a && typeof a === 'object' && !Array.isArray(a)
    ? Object.fromEntries([...new Set([...Object.keys(a), ...Object.keys(b)])].map((k) => [k, k in b ? merge(a[k], b[k]) : a[k]])) : b ?? a);
  // 'chat' and 'panel' are said by Biorouter, 'page' by Open in browser. Framed with nothing said ('embed') is an application's figure.
  const place = window.__BR_VIZ_HOST_PLACE__ || (parent === window ? 'page' : 'embed');
  // What the style says of one place: in the answer a word in a plot is the size of the words around it.
  const base = merge(window.__BR_VIZ_STYLE__, window.__BR_VIZ_STYLE__.places?.[place]), chosen = [window.__BR_VIZ_HOST_LOOK__].flat().filter((n) => typeof n === 'string' && Object.hasOwn(base.quick ?? {}, n));
  const S = (window.__BR_VIZ_STYLE__ = chosen.reduce((s, n) => merge(s, base.quick[n]), base)); // later readers (custom, timeline) see the look in force
  const mode = window.__BR_VIZ_THEME__ || query.get('theme') || window.__BR_VIZ_HOST_THEME__ || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
  const family = window.__BR_VIZ_HOST_FAMILY__ || query.get('family') || 'parchment';
  const scale = Math.min(1.5, Math.max(0.8, Number(window.__BR_VIZ_HOST_SCALE__) || 1));
  const given = window.__BR_VIZ_TEXT__ || {}, inReport = !!window.__BR_VIZ_IN_REPORT__;
  // Biorouter's own row offers the data and the pictures. Where there is none (a browser, an application, a report) the word "Data" stays under the figure.
  const hosted = (place === 'chat' || place === 'panel') && !inReport, asks = hosted && !!window.__BR_VIZ_HOST_ASK__;
  const D = S.dim, pen = document.createElement('canvas').getContext('2d');
  let font;
  const C = figureCore(S, (text, size) => { pen.font = `400 ${size}px ${font}`; return pen.measureText(text).width; });
  const L = C.look(family, mode, place), root = document.documentElement;
  font = L.font;
  // Every colour the kit hands out is the house's, and every element it makes is its own: a custom view's page reads
  // both (`house`, `made`) and leaves them as they are. A colour a script hands a helper is first read through `adopt`,
  // which a custom view sets to its own mapping, so the kit draws with the colour the rest of the view takes.
  const handed = new Set(), made = new WeakSet();
  const hexOf = (c) => { const m = typeof c === 'string' && /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(c.trim()); return m ? '#' + (m[1].length === 3 ? [...m[1]].map((d) => d + d).join('') : m[1]).toUpperCase() : null; };
  // Pure white and black are anyone's: a script's own white ground is not the house's because a helper also returns white.
  const hand = (v) => { if (typeof v === 'string') { const h = hexOf(v); if (h && h !== '#FFFFFF' && h !== '#000000') handed.add(h); } else if (v && typeof v === 'object') Object.values(v).forEach(hand); return v; };
  const adopt = (c, role) => (typeof window.BioRouterViz?.adopt === 'function' ? window.BioRouterViz.adopt(c, role) : c);
  for (const k of ['series', 'lines', 'ink', 'muted', 'hairline', 'fill', 'focus', 'other', 'otherPoint', 'otherArea', 'link', 'up', 'down', 'upLine', 'downLine', 'high', 'negative', 'positive', 'low', 'zero', 'ground', 'panel']) hand(L[k]);
  for (const [k, role] of [['body', 'area'], ['dot', 'area'], ['edgeOf', 'line'], ['lineOf', 'line'], ['wordOf', 'text'], ['inkOn', 'area']]) { const f = L[k]; L[k] = (c, ...rest) => hand(f(adopt(c, role), ...rest)); }
  for (const k of ['colors', 'ramp', 'diverge']) { const f = L[k]; L[k] = (...a) => hand(f(...a)); }
  const handLook = (lk) => { for (const k of ['colors', 'style']) if (typeof lk[k] === 'function') { const f = lk[k]; lk[k] = (...a) => hand(f(...a)); } return lk; };
  root.style.colorScheme = mode;
  // The page is never painted in the app: the conversation, the panel or the report shows through. Only a page of its own has a ground.
  if (place === 'page' && !inReport) root.classList.add('fig-page');
  if (hosted) root.classList.add('fig-hosted');
  if (inReport) root.classList.add('fig-panel');
  for (const k of ['ground', 'ink', 'muted', 'hairline', 'fill', 'focus', 'other', 'up', 'down', 'font']) if (L[k]) root.style.setProperty('--fig-' + k, L[k]);
  root.style.setProperty('--fig-ease', 'cubic-bezier(.24, 1, .4, 1)'); root.style.setProperty('--fig-ring', S.marks.ring + 'px');
  L.series.forEach((c, i) => root.style.setProperty('--fig-series-' + (i + 1), c));
  // The look: the model's (written with the figure), then the person's own (said by the host, applied last). With neither,
  // `LK` is the plain look below and every helper takes its default path, so the figure is the default to the pixel.
  const LL = typeof lookLayer === 'function' && window.__BR_VIZ_LOOK_WORDS__ ? lookLayer(window.__BR_VIZ_LOOK_WORDS__, S, window.__BR_VIZ_LOOK_ADAPTERS__ || {}) : null;
  const theirs = [window.__BR_VIZ_HOST_LOOK__].flat().filter((x) => x && typeof x === 'object');
  // A quick look the person chose wins over the field of the model's look it covers (Other colors over its palette).
  const model = LL ? LL.uncover(LL.normalize(window.__BR_VIZ_LOOK__).look, chosen) : null;
  const asked = LL ? theirs.reduce((a, o) => LL.merge(a, LL.normalize(o).look), model) : null;
  // The color a look gives a word that stands on a filled region: moved in its own hue, toward the ink of the words there, until it
  // reads 3:1. One the look names exactly is kept, except where it would vanish.
  const exact = new Set(asked && JSON.stringify(asked).toUpperCase().match(/#[0-9A-F]{6}/g));
  const onFill = (color, fill) => {
    if (!asked || C.contrast(color, fill) >= (exact.has(color.toUpperCase()) ? 1.6 : 3)) return color;
    const own = L.inkOn(L.ground), ink = C.contrast(own, fill) >= 4.5 ? own : L.inkOn(fill);
    return LL.reach(color, fill, 3, ink === L.inkOn('#000000'));
  };
  const FONTS = { Arial: 'Arial, "Helvetica Neue", Helvetica, sans-serif', Helvetica: 'Helvetica, Arial, sans-serif', 'Helvetica Neue': '"Helvetica Neue", Helvetica, Arial, sans-serif', 'Times New Roman': '"Times New Roman", Times, serif', Times: 'Times, "Times New Roman", serif', Georgia: 'Georgia, "Times New Roman", serif', Verdana: 'Verdana, Arial, sans-serif', 'Courier New': '"Courier New", Courier, monospace', 'sans-serif': 'sans-serif', serif: 'serif', monospace: 'monospace' };
  if (asked?.font && FONTS[asked.font]) { font = FONTS[asked.font]; root.style.setProperty('--fig-font', font); }
  const plainLook = handLook({ on: false, colors: (names, roles) => (roles ? roles.map((r) => L[r]) : L.colors(names)), ramp: (f) => f, diverge: (f) => f, style: (t, i, b) => b, key: (k) => k, called: (n) => n, text: (px) => px, width: (a) => a, height: (w, n) => n, gap: (s) => s, axis: () => null, range: () => null, legend: 'auto', labels: 'auto', grid: undefined, shapes: false, notes: [] });
  let LK = plainLook;
  // A drawing names its kind and payload once; the answer tells it each mark's style by the mark's payload index.
  let offered;
  const useLook = (kind, payload) => {
    offered = LL?.offers(kind, payload);
    if (!asked) return LK;
    const env = { mode, family, colors: { ...L, defaultColors: L.colors } };
    LK = handLook(LL.bind(asked, kind, payload, env));
    LK.notes = LL.notesFor(asked, kind, payload, env).map((n) => n.figure).filter(Boolean);
    return LK;
  };
  // Shapes keep the area of the circle they replace, so a triangle is not a smaller mark than a dot.
  const shapePath = (shape, x, y, r) => {
    const f = (n) => Math.round(n * 100) / 100;
    if (shape === 'square') { const h = r * 0.886; return `M${f(x - h)} ${f(y - h)}h${f(2 * h)}v${f(2 * h)}h${f(-2 * h)}Z`; }
    if (shape === 'diamond') { const h = r * 1.253; return `M${f(x)} ${f(y - h)}L${f(x + h)} ${f(y)}L${f(x)} ${f(y + h)}L${f(x - h)} ${f(y)}Z`; }
    if (shape === 'triangle' || shape === 'triangle-down') { const a = r * 2.694, t = a * 0.866, d = shape === 'triangle' ? 1 : -1; return `M${f(x)} ${f(y - (d * 2 * t) / 3)}L${f(x + a / 2)} ${f(y + (d * t) / 3)}L${f(x - a / 2)} ${f(y + (d * t) / 3)}Z`; }
    if (shape === 'triangle-right') { const a = r * 2.694, t = a * 0.866; return `M${f(x + (2 * t) / 3)} ${f(y)}L${f(x - t / 3)} ${f(y - a / 2)}L${f(x - t / 3)} ${f(y + a / 2)}Z`; }
    if (shape === 'cross') { const k = r * 1.2; return `M${f(x - k)} ${f(y - k)}L${f(x + k)} ${f(y + k)}M${f(x - k)} ${f(y + k)}L${f(x + k)} ${f(y - k)}`; }
    if (shape === 'plus') { const k = r * 1.4; return `M${f(x - k)} ${f(y)}H${f(x + k)}M${f(x)} ${f(y - k)}V${f(y + k)}`; }
    if (shape === 'star') { let d = ''; for (let i = 0; i < 10; i++) { const R = i % 2 ? r * 0.62 : r * 1.4, t = (Math.PI * i) / 5 - Math.PI / 2; d += (i ? 'L' : 'M') + f(x + R * Math.cos(t)) + ' ' + f(y + R * Math.sin(t)); } return d + 'Z'; }
    return null;
  };
  // How one styled mark is painted: the default dot, a shape, hollow, a stroke-only cross, an edge, a ring.
  const dotAttrs = (m, edge) => {
    const st = { ...(m.shape && { shape: m.shape }), ...(m.opacity != null && { opacity: m.opacity }), ...m.look }, stroke = ['cross', 'plus'].includes(st.shape);
    if (m.dot && !st.hollow && !stroke) return { 'stroke-width': edge, ...m.dot, ...(st.edge && { stroke: st.edge }), ...(st.opacity != null && { opacity: st.opacity }) };
    const a = st.hollow || stroke ? { fill: 'none', stroke: L.lineOf(m.color), 'stroke-width': stroke ? Math.max(2.25, m.r / 2) : Math.max(1.5, m.r / 3.6), ...(stroke && { 'stroke-linecap': 'round' }) } : { ...L.dot(m.color), 'stroke-width': edge };
    if (st.edge) a.stroke = st.edge;
    if (st.opacity != null) a.opacity = st.opacity;
    return a;
  };

  const el = (parent, name, attrs = {}) => {
    const node = document.createElementNS('http://www.w3.org/2000/svg', name);
    made.add(node);
    for (const [k, v] of Object.entries(attrs)) if (v != null) node.setAttribute(k, v);
    parent?.append(node);
    return node;
  };
  const html = (parent, name, className, text) => { const n = document.createElement(name); made.add(n); if (className) n.className = className; if (text != null) n.textContent = text; parent?.append(n); return n; };
  // `el` and `write` as a script calls them: its own colours are read like any other it hands the kit.
  const adoptAttrs = (name, attrs = {}) => Object.fromEntries(Object.entries(attrs).map(([k, v]) => [k, ['fill', 'stroke', 'stop-color'].includes(k) ? adopt(v, k === 'stroke' ? 'line' : name === 'text' || name === 'tspan' ? 'text' : 'area') : v]));
  // Text with its sub and superscripts. Given several lines, each stands under the last at the same x, in one element.
  const write = (parent, text, attrs) => {
    const size = Number(attrs['font-size']), node = el(parent, 'text', { fill: L.ink, ...attrs });
    let drop = 0;
    [text].flat().forEach((line, k) => C.parts(line).forEach((p, j) => {
      const want = p.sub ? p.sub * size * (p.sub > 0 ? 0.22 : 0.36) : 0, next = k > 0 && j === 0;
      el(node, 'tspan', { x: next ? attrs.x : null, dy: want - drop + (next ? size * S.type.lineHeight : 0) || null, 'font-size': p.sub ? size * 0.72 : null }).textContent = p.text;
      drop = want;
    }));
    return node;
  };
  const inView = (axis, range) => (!range || axis.names ? axis : { ...axis, domain: range, values: axis.values?.filter((v) => v >= range[0] && v <= range[1]) });
  let needs = 0;
  // Two axis lines with ticks, every number and name in the plot's one size, both titles centred on their axis.
  // No grid. `zero: true` draws one hairline where a value axis crosses zero, for kinds whose sign is the point.
  const lookAxes = (spec) => {
    const out = { ...spec }, post = {};
    for (const k of ['x', 'y']) {
      const ax = LK.axis(k);
      if (!ax || !spec[k]) continue;
      const s2 = (out[k] = { ...spec[k] });
      if (ax.title !== undefined) s2.title = ax.title || undefined;
      if (s2.domain) {
        const d = [...s2.domain], r = LK.range(k);
        if (ax.min != null) d[0] = ax.min;
        if (ax.max != null) d[1] = ax.max;
        if (ax.log && r && r[0] > 0) {
          const lo = Math.log10(ax.min ?? r[0]), hi = Math.log10(ax.max ?? r[1]), pad = (hi - lo || 1) * S.axis.pad, nice = [];
          s2.domain = [lo - pad, hi + pad]; s2.log = true; post[k] = 'log';
          // Ticks at 1, 2 and 5 of each power of ten in range, printed as the values themselves; only the powers when crowded.
          for (let e = Math.floor(s2.domain[0]); e <= Math.ceil(s2.domain[1]); e++) for (const m of [1, 2, 5]) { const l = Math.log10(m * 10 ** e); if (l >= s2.domain[0] - 1e-9 && l <= s2.domain[1] + 1e-9) nice.push(l); }
          s2.values = nice.length > 7 ? nice.filter((l) => Math.abs(l - Math.round(l)) < 1e-9) : nice;
        }
        else { s2.domain = d; if (ax.min != null || ax.max != null) s2.values = s2.keep ? s2.values?.filter((q) => q >= d[0] && q <= d[1]) : undefined; }
        if (ax.ticks && !s2.log) s2.values = ax.ticks;
      }
      if (ax.reverse) post[k + 'Reverse'] = true;
    }
    return { spec: out, post };
  };
  // A sentence on what a drawing could not show at this width, said under the caption and in the plot's description.
  const note = (svg, text) => { if (text && !svg.note?.includes(text)) svg.note = [svg.note, text].filter(Boolean).join(' '); };
  const axes = (svg, spec) => {
    let post = {}, tick = null, head = null;
    // An axis a look cuts short cuts the marks with it.
    const cut = LK.on && ['x', 'y'].some((k) => !spec[k]?.names && (LK.axis(k)?.min != null || LK.axis(k)?.max != null));
    if (LK.on) {
      ({ spec, post } = lookAxes(spec));
      tick = LK.style('tick', null, { size: spec.size, color: L.ink });
      head = LK.style('axis', null, { size: spec.size, color: L.ink });
      if (head.hidden) spec = { ...spec, x: { ...spec.x, title: undefined }, y: { ...spec.y, title: undefined } };
    }
    const v = svg.view, warped = Object.keys(post).length > 0;
    if (v && !warped) spec = { ...spec, x: inView(spec.x, v.x), y: inView(spec.y, v.y) };
    if (svg.room > (spec.right ?? 0)) spec = { ...spec, right: svg.room }; // room the figure found its words beside the plot need (`paint`)
    const a = C.layout(LK.on ? { ...spec, size: Math.max(tick.size, head.size) } : spec), { plot, line, xTicks, yTicks } = a, { size, height } = spec, A = S.axis, g = el(svg, 'g', { 'aria-hidden': 'true' });
    // Ticks come back in the axis's own space (log10 for a log axis); `at` places them, `a.x` and `a.y` place raw data.
    const flip = (k, p) => (post[k + 'Reverse'] ? (k === 'x' ? plot.left + plot.right : plot.top + plot.bottom) - p : p), raw = { x: a.x, y: a.y };
    if (warped) for (const k of ['x', 'y']) a[k] = (q) => flip(k, raw[k](post[k] === 'log' ? Math.log10(Math.max(q, 1e-300)) : q));
    const at = warped ? { x: (q) => flip('x', raw.x(q)), y: (q) => flip('y', raw.y(q)) } : a;
    for (const k of ['x', 'y']) if (post[k] === 'log') { const T = k === 'x' ? xTicks : yTicks; T.text = T.values.map((q) => { const v = 10 ** q; return C.format(v, 10 ** Math.floor(Math.log10(v) + 1e-9)); }); }
    const tickText = (o) => (tick ? { ...o, 'font-size': tick.size, ...(tick.color !== L.ink && { fill: tick.color }) } : o), headText = (o) => (head ? { ...o, 'font-size': head.size, ...(head.color !== L.ink && { fill: head.color }) } : o);
    if (LK.grid === true) {
      const pale = { stroke: L.hairline, 'stroke-width': A.zero || 1 };
      if (!spec.y.names) for (const q of yTicks.values) el(g, 'line', { x1: plot.left, x2: plot.right, y1: at.y(q), y2: at.y(q), ...pale });
      if (!spec.x.names) for (const q of xTicks.values) el(g, 'line', { x1: at.x(q), x2: at.x(q), y1: plot.top, y2: plot.bottom, ...pale });
    }
    const ink = { stroke: L.ink, 'stroke-width': A.line }, pale = { stroke: L.ink, 'stroke-opacity': 0.28, 'stroke-width': A.zero };
    // Turned names take more room than a row of names; the page grows by it, so the plot keeps its height.
    needs = Math.max(needs, a.needs, a.grow ? Math.ceil(svg.height.baseVal.value + a.grow) : 0);
    if (xTicks.note) note(svg, xTicks.note);
    if (spec.zero && A.zero) {
      if (!spec.y.names && spec.y.domain[0] < 0 && spec.y.domain[1] > 0) el(g, 'line', { x1: plot.left, x2: plot.right, y1: a.y(0), y2: a.y(0), ...pale });
      if (!spec.x.names && spec.x.domain[0] < 0 && spec.x.domain[1] > 0) el(g, 'line', { x1: a.x(0), x2: a.x(0), y1: plot.top, y2: plot.bottom, ...pale });
    }
    el(g, 'path', { d: `M${plot.left} ${plot.top}V${plot.bottom}H${plot.right}`, fill: 'none', 'stroke-linecap': 'square', ...ink });
    yTicks.values.forEach((v, i) => {
      const y = at.y(v), lines = [yTicks.text[i]].flat();
      el(g, 'line', { x1: plot.left - A.tick, x2: plot.left, y1: y, y2: y, ...ink });
      if (!tick?.hidden) lines.forEach((t, k) => write(g, t, tickText({ x: plot.left - A.tick - A.tickGap, y: y + size * 0.35 + (k - (lines.length - 1) / 2) * line, 'text-anchor': 'end', 'font-size': size })));
    });
    // A turned name ends under its tick: its middle line, not its baseline, meets the tick's line.
    const r = ((xTicks.turn ?? 0) * Math.PI) / 180, turned = (x) => { const tx = x + size * 0.35 * Math.sin(r), ty = plot.bottom + A.tick + A.tickGap + size * (0.2 + 0.35 * Math.cos(r)); return { x: tx, y: ty, 'text-anchor': 'end', transform: `rotate(${-xTicks.turn} ${tx} ${ty})` }; };
    xTicks.values.forEach((v, i) => {
      el(g, 'line', { x1: at.x(v), x2: at.x(v), y1: plot.bottom, y2: plot.bottom + A.tick, ...ink });
      if (tick?.hidden) return;
      if (xTicks.turn) write(g, [xTicks.text[i]].flat().join(' '), tickText({ 'data-tick': 'x', ...turned(at.x(v)), 'font-size': size }));
      else [xTicks.text[i]].flat().forEach((t, k) => write(g, t, tickText({ 'data-tick': 'x', x: (warped ? null : xTicks.at?.[i]) ?? at.x(v), y: plot.bottom + A.tick + A.tickGap + size * 0.78 + (k + (xTicks.dodge?.[i] ?? 0)) * line, 'text-anchor': 'middle', 'font-size': size })));
    });
    // A title sits in the middle of its axis, or as near to it as its length allows.
    const middle = (text, from, to, room) => { const half = C.widthOf(text, size) / 2; return Math.max(half, Math.min(room - half, (from + to) / 2)); };
    a.xTitle.forEach((t, k) => write(g, t, headText({ x: middle(t, plot.left, plot.right, spec.width), y: height - size * 0.28 - (a.xTitle.length - 1 - k) * line, 'text-anchor': 'middle', 'font-size': size })));
    a.yTitle.forEach((t, k) => write(g, t, headText({ transform: `translate(${a.inset + size * 0.82 + k * line} ${middle(t, plot.top, plot.bottom, height)}) rotate(-90)`, 'text-anchor': 'middle', 'font-size': size })));
    // A log or reversed axis is not zoomed by a drag: the closer look reads back a linear range.
    svg.axes = { ...a, drawn: g, names: !!(spec.x.names || spec.y.names), warped, cut, xd: spec.x.domain, yd: spec.y.domain };
    if (v || cut) { const c = el(el(svg, 'defs'), 'clipPath', { id: 'fig-in' }); el(c, 'rect', { x: plot.left, y: plot.top - 4, width: plot.right - plot.left + 4, height: plot.bottom - plot.top + 4 }); a.clip = 'url(#fig-in)'; }
    return a;
  };
  // Every mark at once: circles up to `observationsUpTo`, then one canvas, so 20,000 genes stay quick.
  const lookPoints = (marks, d) => {
    const out = [];
    for (const m of marks) {
      const st = LK.style(m.type || 'point', m.i, { color: m.color, size: m.r ? m.r * 2 : d, ...(m.opacity != null && { opacity: m.opacity }) });
      if (st.hidden) continue;
      // `dot` is how a kind paints its own; a color asked for wins, and an open point takes it as its outline.
      if (st.color !== m.color || (m.open && st.hollow === false)) m.dot = m.open && st.hollow !== false ? { ...m.dot, stroke: L.lineOf(st.color) } : null;
      m.color = st.color; m.r = st.size / 2; m.look = st; out.push(m);
    }
    const rank = (m) => (m.look.order === 'back' ? 0 : m.look.order === 'front' ? 3 : m.look.lift || m.look.ring || m.look.label ? 2 : 1);
    return out.map((m, k) => [m, k]).sort((p, q) => rank(p[0]) - rank(q[0]) || p[1] - q[1]).map((p) => p[0]);
  };
  const points = (svg, marks, d = C.diameter(marks.length, svg.width.baseVal.value)) => {
    if (svg.view || svg.axes?.cut) { const p = svg.axes.plot; marks = marks.filter((m) => m.x >= p.left && m.x <= p.right && m.y >= p.top && m.y <= p.bottom); }
    if (LK.on) marks = lookPoints(marks, d);
    for (const m of marks) m.r ??= d / 2;
    const edge = S.marks.pointEdge;
    if (LK.on && marks.length <= S.marks.observationsUpTo) {
      const g = el(svg, 'g');
      for (const m of marks) {
        const p = shapePath(m.look.shape ?? m.shape, m.x, m.y, m.r), a = { 'data-s': m.s, ...dotAttrs(m, edge) };
        if (m.look.lift && !m.look.hollow) el(g, 'circle', { 'data-s': m.s, cx: m.x, cy: m.y, r: m.r + 1.5, fill: L.ground }); // a mark singled out stands clear of its crowd
        m.el = p ? el(g, 'path', { d: p, ...a }) : el(g, 'circle', { cx: m.x, cy: m.y, r: m.r, ...a });
        if (m.look.ring) el(g, 'circle', { 'data-s': m.s, cx: m.x, cy: m.y, r: m.r + 3.5, fill: 'none', stroke: m.look.ring, 'stroke-width': S.marks.ring });
      }
      return marks;
    }
    if (marks.length <= S.marks.observationsUpTo) { const g = el(svg, 'g'); for (const m of marks) { const p = shapePath(m.shape, m.x, m.y, m.r); m.el = p ? el(g, 'path', { d: p, 'data-s': m.s, ...dotAttrs(m, edge) }) : el(g, 'circle', { cx: m.x, cy: m.y, r: m.r, 'data-s': m.s, 'stroke-width': edge, ...(m.dot ?? L.dot(m.color)), ...(m.opacity != null && { opacity: m.opacity }) }); } return marks; }
    const w = svg.width.baseVal.value, h = svg.height.baseVal.value, dpr = Math.min(3, devicePixelRatio || 1), c = html(null, 'canvas', 'fig-points'), k = c.getContext('2d');
    c.width = w * dpr; c.height = h * dpr; c.style.cssText = `width:${w}px;height:${h}px`; svg.after(c);
    // Faded marks are drawn in full and then thinned as one layer, so a crowd fades as much as a single point.
    svg.repaint = (keep, level = D.fade) => {
      k.setTransform(dpr, 0, 0, dpr, 0, 0); k.clearRect(0, 0, w, h); k.lineWidth = edge;
      const draw = (m) => {
        if (m.look) { const a = dotAttrs(m, edge), p = shapePath(m.look.shape, m.x, m.y, m.r), q = p ? new Path2D(p) : new Path2D(); if (!p) q.arc(m.x, m.y, m.r, 0, 7); const g0 = k.globalAlpha; k.globalAlpha = g0 * (a.opacity ?? 1); k.lineWidth = a['stroke-width']; if (a.fill !== 'none') { k.fillStyle = a.fill; k.fill(q); } k.strokeStyle = a.stroke; k.stroke(q); if (m.look.ring) { k.beginPath(); k.arc(m.x, m.y, m.r + 3.5, 0, 7); k.lineWidth = S.marks.ring; k.strokeStyle = m.look.ring; k.stroke(); } k.globalAlpha = g0; k.lineWidth = edge; return; }
        const o = L.dot(m.color), g1 = k.globalAlpha; k.globalAlpha = g1 * (m.opacity ?? 1); k.beginPath(); k.arc(m.x, m.y, m.r, 0, 7); k.fillStyle = o.fill; k.fill(); k.strokeStyle = o.stroke; k.stroke(); k.globalAlpha = g1;
      };
      if (keep) { for (const m of marks) if (!keep(m)) draw(m); k.globalCompositeOperation = 'destination-in'; k.globalAlpha = level; k.fillRect(0, 0, w, h); k.globalCompositeOperation = 'source-over'; k.globalAlpha = 1; }
      for (const m of marks) if (!keep || keep(m)) draw(m);
    };
    svg.repaint();
    return marks;
  };
  // A slice or a stacked area: the body, its own thin edge, and a sliver of ground to its neighbour, all inside the shape.
  let regions = 0;
  const region = (svg, d, color, { look: st, ...attrs } = {}) => {
    if (st?.hidden) return null;
    if (st) { color = st.color ?? color; if (st.opacity != null) attrs.opacity = st.opacity; }
    const b = L.body(color, true), gap = S.marks.regionGap, id = 'fig-region' + ++regions, g = el(svg, 'g', { 'clip-path': `url(#${id})`, ...attrs });
    el(el(svg, 'clipPath', { id }), 'path', { d });
    el(g, 'path', { d, fill: b.fill, stroke: b.stroke, 'stroke-width': gap + 2 * b['stroke-width'], 'stroke-linejoin': 'round' });
    if (gap) el(g, 'path', { d, fill: 'none', stroke: L.ground, 'stroke-width': gap });
    return g;
  };
  // A bar from (x0, y0) to (x1, y1). The edge is drawn inside it, so the bar's outer side is the value.
  const bar = (svg, x0, y0, x1, y1, color, { look: st, ...attrs } = {}) => {
    if (st?.hidden) return null;
    if (st) { color = st.color ?? color; if (st.opacity != null) attrs.opacity = st.opacity; if (st.edge) attrs.stroke = st.edge; }
    const e = S.marks.areaEdge / 2, [l, r] = [Math.min(x0, x1), Math.max(x0, x1)], [t, b] = [Math.min(y0, y1), Math.max(y0, y1)];
    return el(svg, 'rect', { x: l + e, y: t + e, width: Math.max(0, r - l - 2 * e), height: Math.max(0, b - t - 2 * e), ...L.body(color), ...attrs });
  };
  let endsOff = false;
  // What a series is called now: the name a look gave it at the end of its line, or in the key.
  const calledNow = (names, s) => {
    const own = LK.style('name', s, {}).label;
    return typeof own === 'string' ? own : LK.called(names[s]);
  };
  // The names for the ends of lines, each cut to its share of the width at its own size, and the room they take beside the plot.
  const endNames = (names, on, width, size) => {
    if (!on) return { printed: names.map(() => ''), right: 0 };
    const told = names.map((name, s) => {
      const st = LK.style('name', s, { size, color: L.ink }), text = st.hidden || st.label === false || LK.labels === 'none' ? '' : calledNow(names, s);
      let t = text; while (t && C.widthOf(t + (t === text ? '' : '…'), st.size) > width * 0.4) t = t.slice(0, -1);
      t = t === text ? t : t.trimEnd() + '…';
      return { t, wide: C.widthOf(t, st.size) };
    });
    return { printed: told.map((n) => n.t), right: 16 + Math.max(...told.map((n) => n.wide)) };
  };
  const endLabels = (svg, items, { plot, size }) => {
    if (endsOff) return;
    if (LK.on) items = items.map((it) => ({ ...it, st: LK.style('name', it.i ?? it.s, { size, color: L.ink }) })).filter((it) => it.name && !it.st.hidden);
    for (const it of C.spread(items, Math.max(size, ...items.map((it) => it.st?.size ?? size)) * 1.3, plot.bottom)) {
      // A name moved off its line's end is led to from that end, wherever the line stops short of the plot's edge.
      const moved = Math.abs(it.at - it.y) > 3, x = plot.right, from = Math.min(it.x ?? x, x);
      if (moved) el(svg, 'path', { 'data-s': it.s, 'data-leader': '', d: `M${from + 3} ${it.y}L${x + 13} ${it.at}`, stroke: L.lineOf(it.color), 'stroke-width': 1.25, fill: 'none' });
      const tx = x + (moved ? 16 : 8), t = write(svg, it.name, { x: tx, y: it.at + size * 0.35, 'font-size': it.st?.size ?? size, 'data-s': it.s, ...(it.st && it.st.color !== L.ink && { fill: it.st.color }) });
      if (it.s != null) (svg.names ??= []).push({ s: it.s, name: it.name, el: t, x: tx, y: it.at, w: C.widthOf(it.name, it.st?.size ?? size), h: size * 1.3 });
    }
  };
  // A word the frame cuts reads as another word ("T" for "Treatment"). `pastEdges` finds each word that runs past the
  // drawing's edge by its letters: across a word its box is its letters, up and down it is its line, a fifth of the size
  // taller at each edge than the letters (the other way round for a turned word). A word wholly outside is a mark out of
  // place, which the page that checks marks says.
  const pastEdges = (svg) => {
    const f = svg.getBoundingClientRect(), k = (svg.viewBox?.baseVal?.width || f.width) / f.width;
    if (!f.width || !f.height) return [];
    return [...svg.querySelectorAll('text')]
      .filter((t) => t.textContent.trim() && !t.closest('defs, clipPath, mask, marker, pattern, symbol, [clip-path]'))
      .map((t) => {
        const r = t.getBoundingClientRect(), m = t.getCTM(), pad = (0.2 * parseFloat(getComputedStyle(t).fontSize)) / k, turned = !!m && Math.abs(m.b) > 1e-3;
        const ax = turned ? pad : 0, ay = turned ? 0 : pad;
        return { t, r, f, k, ax, ay, right: r.right - f.right - ax, left: f.left - ax - r.left, bottom: r.bottom - f.bottom - ay, top: f.top - ay - r.top };
      })
      .filter(({ r, f }) => r.width && r.right > f.left && r.left < f.right && r.bottom > f.top && r.top < f.bottom)
      .filter((w) => Math.max(w.right, w.left, w.bottom, w.top) > 1.5);
  };
  // Each word past an edge is moved just inside it, with a halo of the ground where it now lies over the plot, and listed
  // with the edge it ran past and by how much (in the drawing's units), for the page to say. A word longer than the drawing
  // stays where it is and is listed as cut.
  const keepIn = (svg) => {
    const out = [];
    if (svg.view) return out;
    for (const w of pastEdges(svg)) {
      const { t, r, f, k } = w, edge = ['right', 'left', 'bottom', 'top'].find((e) => w[e] > 1.5), by = w[edge] * k;
      if (r.width - 2 * w.ax > f.width - 2 || r.height - 2 * w.ay > f.height - 2) { out.push({ text: t.textContent, edge, by, cut: true }); continue; }
      const dx = w.right > 1.5 ? -w.right - 1 : w.left > 1.5 ? w.left + 1 : 0, dy = w.bottom > 1.5 ? -w.bottom - 1 : w.top > 1.5 ? w.top + 1 : 0;
      const m = (t.parentNode.getScreenCTM?.() ?? svg.getScreenCTM())?.inverse();
      if (!m) continue;
      const ux = Math.round((m.a * dx + m.c * dy) * 10) / 10, uy = Math.round((m.b * dx + m.d * dy) * 10) / 10;
      t.setAttribute('transform', `translate(${ux} ${uy}) ${t.getAttribute('transform') ?? ''}`.trim());
      if (!t.hasAttribute('stroke')) for (const [name, value] of Object.entries({ stroke: L.ground, 'stroke-width': 3, 'stroke-linejoin': 'round', 'paint-order': 'stroke' })) t.setAttribute(name, value);
      for (const n of svg.names ?? []) if (n.el === t) { n.x += ux; n.y += uy; }
      out.push({ text: t.textContent, edge, by });
    }
    return out;
  };
  // Names beside a few marks, never on another mark, a threshold, a link or each other. `rules` and `links` are
  // segments [{x, y}, {x, y}]; what finds no free place is left to the reading. `of` is where a mark keeps the place of
  // its name in the payload: its own ('i'), its line's ('s') or its group's ('g').
  const nameMarks = (svg, picks, marks, { plot, size, italic, rules = [], links = [], width, of = 'i', boxes = [], most: asked }) => {
    const lines = [...rules, ...links], put = (n, st, halo) => {
      const m = n.mark.mark0 ?? n.mark;
      m.word = write(svg, n.lines, { 'data-s': m.s, x: n.x, y: n.y, 'text-anchor': n.anchor, 'font-size': st?.size ?? size, 'font-style': italic ? 'italic' : null, ...(st && st.color !== L.ink && { fill: st.color }), ...(halo && { stroke: L.ground, 'stroke-width': 3, 'stroke-linejoin': 'round', 'paint-order': 'stroke' }) });
    };
    if (!LK.on) { const placed = C.placeNames(picks, marks, size, plot, { lines, width, boxes, ...(asked && { most: asked }) }); for (const n of placed) put(n); return placed; }
    // With a look each name has its own size and color, so each is placed at its own size.
    const n = LK.labels, base = S.marks.namesUpTo ?? 8, styled = new Map();
    const most = n === 'none' ? 0 : n === 'fewer' ? Math.ceil(base / 2) : n === 'more' ? base * 2 : n === 'all' ? 200 : typeof n === 'number' ? n : asked ?? base;
    const styleOf = (m) => { if (!styled.has(m)) styled.set(m, LK.style('name', m[of], { size, color: L.ink })); return styled.get(m); };
    const says = (m) => m.look?.label === true || typeof m.look?.label === 'string', free = (m) => m.name && m.look?.label !== false && !says(m) && !styleOf(m).hidden;
    const own = marks.filter(says).map((m) => (typeof m.look.label === 'string' ? Object.assign(Object.create(m), { name: m.look.label, mark0: m }) : m));
    // The few names a rule singled out come first, so that the change is seen.
    const few = LK.singled('name'), rank = (m) => (few.has(m[of]) ? 0 : 1);
    const taken = [...boxes], placed = [], place = (m, st, halo) => {
      const at = C.placeNames([m], halo ? [] : marks, st.size, plot, { ...(!halo && { lines }), width, boxes: taken, most: 1 })[0];
      if (at) { taken.push(at.box); placed.push(at); put(at, st, halo); }
      return !!at;
    };
    for (const m of own) { const st = styleOf(m.mark0 ?? m); place(m, st, false) || place(m, st, true); }
    let left = most;
    for (const m of picks.filter(free).sort((p, q) => rank(p) - rank(q))) { if (left <= 0) break; if (place(m, styleOf(m), false)) left--; }
    return placed;
  };
  const rule = (svg, x1, y1, x2, y2) => {
    const st = LK.on ? LK.style('rule', null, { color: L.ink, width: S.marks.rule, dash: S.marks.ruleDash }) : null;
    if (!st) el(svg, 'line', { x1, y1, x2, y2, stroke: L.ink, 'stroke-width': S.marks.rule, 'stroke-dasharray': S.marks.ruleDash });
    else if (!st.hidden) el(svg, 'line', { x1, y1, x2, y2, stroke: st.color, 'stroke-width': st.width, 'stroke-dasharray': st.dash, ...(st.opacity != null && { opacity: st.opacity }) });
    return [{ x: x1, y: y1 }, { x: x2, y: y2 }];
  };
  const table = ({ columns, rows, italic = [] }) => {
    const box = html(null, 'div'), t = html(box, 'table'), shown = rows.slice(0, 500);
    const digits = columns.map((_, i) => (rows.every((r) => r[i] == null || typeof r[i] === 'number') ? C.places(shown.map((r) => r[i])) : -1));
    const add = (row, cells, tag) => cells.forEach((v, i) => {
      const c = html(row, tag, digits[i] >= 0 ? 'num' : tag === 'td' && italic.includes(i) ? 'fig-it' : '');
      if (typeof v === 'number') { const [a, b] = C.format(v, 10 ** -Math.max(0, digits[i])).split('.'); c.append(a); if (b) { html(c, 'i', 'fig-point', '.'); c.append(b); } }
      else for (const p of C.parts(v ?? '')) p.sub ? html(c, p.sub > 0 ? 'sub' : 'sup', '', p.text) : c.append(p.text);
    });
    add(t.createTHead().insertRow(), columns, 'th');
    const body = t.createTBody(); for (const r of shown) add(body.insertRow(), r, 'td');
    if (rows.length > 500) html(box, 'p', '', `First 500 of ${C.format(rows.length, 1)} rows.${hosted ? ' Copy data has all of them.' : ''}`);
    return box;
  };
  const send = (message) => { if (parent !== window) parent.postMessage(message, '*'); };
  // One plain note where the figure would be. The host hears of it once; a missing library is said, never repaired.
  let failed = false;
  // A fault the chat should hear of. `flaw` says it and leaves the drawing; `fail` puts a note in its place.
  const flaw = (message, detail, reason) => send({ type: 'biorouter-viz-render-error', payload: { message, detail: String(detail?.stack || detail || ''), title: document.title || 'Figure', href: location.href, ...(reason && { reason }) } });
  const fail = (message, detail) => {
    if (failed) return; failed = true;
    const gone = (window.__biorouterUnavailableLibraries || []).filter((n) => typeof n === 'string' && n), host = document.querySelector('.fig') || document.body;
    const text = gone.length ? 'A local chart library is unavailable. Reopen the figure in an updated Biorouter app.' : message || 'This figure could not be drawn.';
    const note = html(null, 'div', 'fig-note'); note.setAttribute('role', 'alert'); html(note, 'strong', '', text); if (detail && !gone.length) html(note, 'span', '', String(detail?.message || detail).slice(0, 600));
    host.querySelector('.fig-plot')?.remove(); host.append(note);
    if (gone.length) flaw(text, 'Unavailable locally: ' + gone.join(', '), 'library-unavailable'); else flaw(text, detail);
  };
  const guard = (fn) => { try { const r = fn(); if (r?.catch) r.catch((e) => fail('This figure could not be drawn.', e)); } catch (e) { fail('This figure could not be drawn.', e); } };
  addEventListener('error', (e) => /^ResizeObserver loop/.test(e.message) || fail('This figure could not be drawn.', e.error || e.message)); // The browser's own note about a late measure is not a fault.
  addEventListener('unhandledrejection', (e) => fail('This figure could not be drawn.', e.reason));
  // A report and an application size the frame from this. The chat and the panel measure the page themselves.
  if (inReport || place === 'embed') addEventListener('DOMContentLoaded', () => new ResizeObserver(() => send({ type: 'ui-size-change', payload: { height: Math.ceil(document.body.getBoundingClientRect().height) } })).observe(document.body));
  const ask = (text) => send({ type: 'biorouter-artifact-draft', v: 1, text: String(text) });
  // A drawing without axes (a diagram, a network, a word cloud) is looked at closer as a picture: plus, minus and zero,
  // and outside the chat also a drag and Ctrl or Cmd with the wheel. In the chat a wheel scrolls the chat.
  const zoomable = (svg, changed = () => {}) => {
    const b = svg.viewBox.baseVal, [x, y, w, h] = [b.x, b.y, b.width, b.height]; let k = 1;
    const put = (cx, cy) => { const vw = w / k, vh = h / k; svg.setAttribute('viewBox', [Math.min(x + w - vw, Math.max(x, cx)), Math.min(y + h - vh, Math.max(y, cy)), vw, vh].join(' ')); changed(k); };
    const to = (next, fx = 0.5, fy = 0.5) => { next = Math.min(8, Math.max(1, next)); const v = svg.viewBox.baseVal, px = v.x + v.width * fx, py = v.y + v.height * fy; k = next; put(px - (w / k) * fx, py - (h / k) * fy); };
    svg.addEventListener('keydown', (e) => { if (e.metaKey || e.ctrlKey || e.altKey) return; const f = { '+': 1.25, '=': 1.25, '-': 0.8, '_': 0.8, 0: 0 }[e.key]; if (f == null || (f === 0 && k === 1)) return; e.preventDefault(); to(f ? k * f : 1); });
    svg.reset = () => to(1);
    if (place === 'chat') return;
    svg.addEventListener('wheel', (e) => { if (!e.ctrlKey && !e.metaKey) return; e.preventDefault(); const r = svg.getBoundingClientRect(); to(k * Math.exp(-e.deltaY / 200), (e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height); }, { passive: false });
    svg.addEventListener('pointerdown', (e) => {
      if (k === 1 || e.button) return;
      const v = svg.viewBox.baseVal, from = [v.x, v.y], per = v.width / svg.getBoundingClientRect().width; svg.setPointerCapture(e.pointerId);
      const move = (m) => put(from[0] - (m.clientX - e.clientX) * per, from[1] - (m.clientY - e.clientY) * per);
      svg.addEventListener('pointermove', move); svg.addEventListener('lostpointercapture', () => svg.removeEventListener('pointermove', move), { once: true });
    });
  };
  const rich = (node, text) => { for (const p of C.parts(text ?? '')) p.sub ? html(node, p.sub > 0 ? 'sub' : 'sup', '', p.text) : node.append(p.text.replace(/\b([A-Za-z]{1,2}\d?) ([=<>≤≥≈]) (?=[\d−.-])/g, '$1\u00a0$2\u00a0')); return node; }; // n = 258, P < 0.05 and HR = 0.82 never break after the letter

  // ── Title, key, plot, caption, and what a person can do to them ───────────────────────────────────────────────────
  // Hover shows, a click holds, Escape lets go. Nothing here takes room, so nothing moves when it appears.
  // A mark is {x, y, r} or {box}, with `s` (its series), `value` (first line, what the plot does not print), `name`,
  // `rank` (order on a volcano), `at` (time, on a cursor plot), or the older `text` (lines split by \n).
  const figure = (host, { title = given.title, key, direct, caption = given.caption, label, data, source, height, order, select, cursor, zoom, soften = true, draw }) => {
    host.classList.add('fig');
    // `direct`: the drawing names its series on the plot (line ends) and gives `key` only for a look that asks for one.
    // A function of (width, size) decides it at each width instead: a plot asks its own scene whether the names fit there.
    const head = LK.on ? LK.style('title', null, { color: L.ink }) : null, tail = LK.on ? LK.style('caption', null, {}) : null, spot = LK.on ? LK.legend : 'auto';
    const given0 = key;
    if (LK.on && key) key = LK.key(key);
    let spare, first; // the key of a figure that names its series on the plot, for a page that narrows after the first drawing
    // A reversed x axis starts the lines at the right, where their names would be, so the key names them.
    const backwards = LK.on && !!LK.axis('x')?.reverse;
    if (direct) { const show = ['top', 'bottom', 'right'].includes(spot) || (backwards && spot !== 'none'); endsOff = show || spot === 'none'; if (!show) { if (spot === 'auto' && key?.length) spare = key; key = undefined; } }
    if (spot === 'none') key = undefined;
    if (LK.on && !key?.length && given0?.length) label = `${label || title}. ${given0.map((k) => `${k.name}, ${LL.colorName(k.color)}`).join('; ')}.`;
    if (head?.hidden) title = undefined;
    if (title) { const h = html(host, 'h1', '', typeof head?.label === 'string' ? head.label : title); if (head && head.color !== L.ink) h.style.color = head.color; }
    if (tail?.hidden) caption = undefined;
    const kept = new Set(), body = html(host, 'div', 'fig-body'), sheet = html(host, 'div', 'fig-sheet'), names = [];
    sheet.hidden = true; sheet.tabIndex = 0; sheet.setAttribute('role', 'region'); sheet.setAttribute('aria-label', (source ? 'Source of ' : 'Data of ') + (label || title || 'the figure'));
    let over = null, svg, words = [], rest, marks = [], ranked = [], view = null, range = null, at = -1, held = false, last = 0, size, width;

    // The names of the series: the key above the plot, or the names at the ends of the lines. One Tab stop; arrows move along it.
    const name = (node, s) => {
      names.push(node); node.type = 'button'; node.dataset.s = s; node.tabIndex = names.length === 1 ? 0 : -1; node.setAttribute('aria-pressed', kept.has(s));
      node.addEventListener('pointerenter', (e) => { if (e.pointerType !== 'touch') { over = s; dim(); } });
      node.addEventListener('pointerleave', () => { over = null; dim(); });
      node.addEventListener('focus', () => { if (node.matches(':focus-visible')) { over = s; dim(); } });
      node.addEventListener('blur', () => { over = null; dim(); });
      node.addEventListener('click', () => { kept.delete(s) || kept.add(s); if (kept.size === names.length) kept.clear(); over = null; dim(); });
      node.addEventListener('keydown', (e) => {
        const i = names.indexOf(node), go = { ArrowRight: i + 1, ArrowDown: i + 1, ArrowLeft: i - 1, ArrowUp: i - 1, Home: 0, End: names.length - 1 }[e.key];
        if (e.key === 'Escape' && kept.size) { e.preventDefault(); kept.clear(); dim(); }
        else if (names[go]) { e.preventDefault(); names.forEach((n, k) => { n.tabIndex = k === go ? 0 : -1; }); names[go].focus(); }
      });
      return node;
    };
    const keyed = () => {
      const list = html(body, 'div', 'fig-key'), live = key.length > 1;
      if (live) { list.setAttribute('role', 'group'); list.setAttribute('aria-label', 'Series. Press one to bring it forward'); }
      key.forEach((k, i) => {
        const b = live ? name(html(list, 'button'), i) : html(list, 'span'), s = el(b, 'svg', { width: 14, height: 14, 'aria-hidden': 'true' });
        if (k.mark === 'bar') el(s, 'rect', { x: 0.5, y: 0.5, width: 13, height: 13, ...L.body(k.color), ...(k.edges?.[k.color] && { stroke: k.edges[k.color] }), ...(k.opacity != null && { opacity: k.opacity }) });
        else if (k.mark === 'line') el(s, 'line', { x1: 0, x2: 14, y1: 7, y2: 7, stroke: L.lineOf(k.color), 'stroke-width': 2.75, 'stroke-dasharray': k.dash });
        else if (k.shape || k.hollow) { const m = { color: k.color, r: 5, look: k }, p = shapePath(k.shape, 7, 7, 5), a = dotAttrs(m, S.marks.pointEdge); p ? el(s, 'path', { d: p, ...a }) : el(s, 'circle', { cx: 7, cy: 7, r: 5, ...a }); }
        else el(s, 'circle', { cx: 7, cy: 7, r: 5, 'stroke-width': S.marks.pointEdge, ...L.dot(k.color) });
        rich(html(b, 'span'), k.name);
      });
      return list;
    };
    if (key) keyed();
    const box = html(body, 'div', 'fig-plot'), over1 = (c) => html(null, 'div', c), list = body.querySelector('.fig-key');
    if (list && spot === 'bottom') { body.append(list); list.dataset.at = 'bottom'; }
    if (list && spot === 'right') { body.dataset.key = 'right'; body.append(list); }
    const ring = over1('fig-ring'), line = over1('fig-cursor'), foot = over1('fig-at fig-foot'), wash = over1('fig-range'), read = over1('fig-read'), live = html(null, 'span', 'fig-live'), ends = over1('fig-names');
    live.setAttribute('aria-live', 'polite'); ends.setAttribute('role', 'group'); ends.setAttribute('aria-label', 'Series. Press one to bring it forward');
    if (caption) rich(html(host, 'p', 'fig-caption'), caption);
    // What a drawing could not show at this width, in its own words (`svg.note`), under the caption and in the plot's description.
    // Made only when there is something to say, so a figure with nothing left out has no empty paragraph.
    const toldAt = host.appendChild(document.createComment('left out')); let told = null;
    if (LK.on && LK.notes.length) html(host, 'p', 'fig-caption fig-look-note', LK.notes.join(' '));
    if (!hosted && (data || source)) {
      const more = html(host, 'details', 'fig-data'); html(more, 'summary', '', source ? 'Source' : 'Data');
      more.addEventListener('toggle', () => { if (more.open && !more.children[1]) more.append(source ? html(null, 'pre', '', source) : table(data)); });
    }

    const tell = () => send({ type: 'biorouter-figure-state', v: 1, can: [...(data ? ['table', 'copy'] : source ? ['source', 'copy'] : []), 'svg', 'png'], shows: sheet.hidden ? 'plot' : 'table', zoomed: !!view, ...(offered && { looks: offered }) });
    // Which series stay in full ink. What is held stays; what is pointed at joins it for as long as it is pointed at.
    const dim = (near, soft) => {
      const on = range?.marks ? (m) => range.marks.has(m) : null, s = new Set(kept); if (over != null) s.add(over); if (near != null && !s.size) s.add(near);
      const some = !!(on || s.size);
      svg?.toggleAttribute('data-dim', some); svg?.toggleAttribute('data-soft', !!soft && some && !on && over == null && !kept.size); body.toggleAttribute('data-dim', !on && some);
      for (const n of names) { const i = +n.dataset.s; n.toggleAttribute('data-on', !some || !!on || s.has(i)); n.setAttribute('aria-pressed', kept.has(i)); }
      if (!svg) return;
      if (on) { const keep = new Set([...range.marks].flatMap((m) => [m.el, m.word])); for (const n of svg.querySelectorAll('[data-s]')) n.toggleAttribute('data-on', keep.has(n)); }
      else for (const n of svg.querySelectorAll('[data-s]')) n.toggleAttribute('data-on', s.has(+n.dataset.s));
      svg.repaint?.(some ? on || ((m) => s.has(m.s)) : null, svg.hasAttribute('data-soft') ? D.soft : D.fade);
    };
    const free = (m) => !kept.size || m.s == null || kept.has(m.s);
    // A drawing looked at closer as a picture moves under the reading, so a mark's place is asked of the view.
    const seen = (m) => {
      const v = svg.viewBox.baseVal, k = width / v.width, x = (m.x - v.x) * k, y = (m.y - v.y) * k;
      const at = (b) => b && [(b[0] - v.x) * k, (b[1] - v.y) * k, (b[2] - v.x) * k, (b[3] - v.y) * k];
      return { x, y, r: (m.r ?? 0) * k, box: at(m.box), reach: at(m.reach), inner: at(m.inner) };
    };
    // What a label standing there would hide: other marks, the lines between them, and names already printed on the plot.
    const hides = (own) => (x, y, w, h) => {
      const hit = (a, b, r = 0) => a > x - r && a < x + w + r && b > y - r && b < y + h + r; let n = 0;
      marks.forEach((m, i) => {
        if (m !== own && !m.box && hit(m.x, m.y, (m.r ?? 2) + 3)) n++; // a label that only touches a mark still crowds it
        const q = cursor && marks[i + 1]; if (q && q.s === m.s) for (let k = 1; k < 8; k++) if (hit(m.x + ((q.x - m.x) * k) / 8, m.y + ((q.y - m.y) * k) / 8, 2)) n += 0.5;
        const b = m.reach ?? m.box; if (b && m !== own) n += (Math.max(0, Math.min(x + w, b[2]) - Math.max(x, b[0])) * Math.max(0, Math.min(y + h, b[3]) - Math.max(y, b[1]))) / 120;
      });
      for (const t of words) if (t.x < x + w && t.x + t.width > x && t.y < y + h && t.y + t.height > y) n += 2;
      return n;
    };
    const axesOf = (m) => m?.axes ?? svg.axes;
    const plotBox = (m) => axesOf(m)?.plot ?? { left: 0, right: width, top: 0, bottom: svg.height.baseVal.value };
    const put = (node, b, opts) => { const spot = C.placeLabel(node.offsetWidth, node.offsetHeight, b, { plot: plotBox(marks[at]), width, size, ...opts }); node.style.left = spot[0] + 'px'; node.style.top = spot[1] + 'px'; return spot; };
    const act = (parent, text, go) => { const b = html(parent, 'button', 'fig-act', text); b.type = 'button'; b.addEventListener('click', go); return b; };
    const clearMarks = () => { box.querySelectorAll('.fig-at:not(.fig-foot),.fig-dot').forEach((n) => n.remove()); svg?.querySelectorAll('[data-under]').forEach((n) => n.removeAttribute('data-under')); ring.hidden = read.hidden = line.hidden = foot.hidden = true; delete read.dataset.held; svg?.removeAttribute('data-reading'); };
    // One mark, read out. `hold` is a click or Enter: the label stays and offers the question.
    const show = (i, { hold = false, speak = false, still = false } = {}) => {
      at = i; held = hold && i >= 0; clearMarks();
      const m = marks[i]; svg.querySelector('[data-read]')?.removeAttribute('data-read');
      if (!still) clearTimeout(rest); if (!m) { if (!range && !still) dim(); return; }
      svg.setAttribute('data-reading', '');
      if (speak) live.textContent = C.told(m).replace(/[_^]\{([^}]*)\}/g, '$1');
      if (axesOf(m)?.cursor ?? cursor) return along(m, hold);
      const p = seen(m);
      if (m.box || m.inside) m.el?.setAttribute('data-read', ''); else { ring.hidden = false; ring.style.cssText = `left:${p.x}px;top:${p.y}px;width:${p.r * 2 + 7}px;height:${p.r * 2 + 7}px`; }
      read.replaceChildren(); read.hidden = false; delete read.dataset.inbar; read.style.color = ''; const vk = width / svg.viewBox.baseVal.width; read.style.maxWidth = m.label?.[2] ? Math.round(1.6 * m.label[2] * vk) + 'px' : ''; read.toggleAttribute('data-hole', !!m.label);
      if (m.value || m.name) { if (m.value) rich(html(read, 'b', m.italic ? 'fig-it' : ''), m.value); if (m.name) rich(html(read, 'span'), m.name); }
      else String(m.text ?? '').split('\n').forEach((t, k) => rich(html(read, k ? 'span' : 'b'), t));
      if (held && asks) { read.dataset.held = ''; act(read, 'Ask about this', () => ask(`Tell me about this point: ${C.told(m)}.`)); }
      const e = p.r + 5; read.toggleAttribute('data-bar', !!m.box);
      // A slice is read in the ring's hole (`m.label`: centre and hole radius, wrapped to fit); a bar above or beside its
      // end; a cell just above or below it.
      if (m.label) { read.style.left = Math.round((m.label[0] - svg.viewBox.baseVal.x) * vk - read.offsetWidth / 2) + 'px'; read.style.top = Math.round((m.label[1] - svg.viewBox.baseVal.y) * vk - read.offsetHeight / 2) + 'px'; read.dataset.bar = ''; return; }
      const own = axesOf(m), kind = m.box && (!own || m.cell ? 'cell' : own.yNames || own.yTicks.text.some(Array.isArray) || own.y?.names ? 'along' : 'up'), spot = put(read, p.reach ?? p.box ?? [p.x - e, p.y - e, p.x + e, p.y + e], { hides: hides(m), kind });
      // A bar with no free place beside it shows its value inside its own end, in the ink that reads on its fill. Where an
      // error bar or raw points stand at that end (`reach` is the bar and them), it is the part they leave free (`inner`).
      if ((kind === 'up' || kind === 'along') && (spot.far || spot.hidden > 0.5) && !read.dataset.held) {
        const b = p.inner ?? p.box, name = read.querySelector('span'); name?.remove(); read.dataset.inbar = ''; const w = read.offsetWidth, h = read.offsetHeight;
        const fits = kind === 'along' ? b[2] - b[0] >= w + 10 && b[3] - b[1] >= h - 3 : b[3] - b[1] >= h + 10 && b[2] - b[0] >= w + 4;
        if (fits) { read.style.color = L.inkOn(m.el?.getAttribute('fill') ?? S.series[0]); read.style.left = Math.round(kind === 'along' ? b[2] - w - 5 : (b[0] + b[2] - w) / 2) + 'px'; read.style.top = Math.round(kind === 'along' ? (b[1] + b[3] - h) / 2 : b[1] + 5) + 'px'; }
        else { delete read.dataset.inbar; if (name) read.append(name); put(read, p.reach ?? p.box, { hides: hides(m), kind }); }
      }
      // A printed name the reading would cut is hidden whole while it shows, as the names at line ends are.
      const v = svg.viewBox.baseVal, k = width / v.width, l = read.offsetLeft - 4, t = read.offsetTop - 4, r = l + read.offsetWidth + 8, u = t + read.offsetHeight + 8;
      for (const n of svg.querySelectorAll('text[data-s]')) { const q = n.getBBox(), x = (q.x - v.x) * k, y = (q.y - v.y) * k; if (x < r && x + q.width * k > l && y < u && y + q.height * k > t) n.setAttribute('data-under', ''); }
    };
    // Lines and survival: a thin line at that time, and every series' value written beside its own line.
    const along = (m, hold) => {
      const p = axesOf(m).plot, here = marks.filter((o) => axesOf(o) === axesOf(m) && Math.abs(o.x - m.x) < 0.5 && free(o)), left = m.x > p.left + (p.right - p.left) * 0.8;
      line.hidden = foot.hidden = false; line.style.cssText = `left:${m.x}px;top:${p.top}px;height:${p.bottom - p.top}px`;
      foot.replaceChildren(); rich(foot, m.at); const fl = Math.min(width - foot.offsetWidth, Math.max(0, m.x - foot.offsetWidth / 2)); foot.style.left = fl + 'px'; foot.style.top = p.bottom + S.axis.tick + 1 + 'px';
      for (const t of svg.querySelectorAll('text[data-tick="x"]')) { const b = t.getBBox(); t.toggleAttribute('data-under', b.x < fl + foot.offsetWidth + 4 && b.x + b.width > fl - 4); } // a tick the foot would half hide is hidden whole
      for (const { o, at: to } of C.spread(here.map((o) => ({ o, y: o.y })), size * 1.28, p.bottom - size * 0.6)) {
        const d = html(box, 'i', 'fig-dot'); d.style.cssText = `left:${o.x}px;top:${o.y}px;background:${L.lineOf(o.color)}`;
        const t = rich(html(box, 'span', 'fig-at'), o.value); t.toggleAttribute('data-near', o === m); if (o.name) t.dataset.name = o.name; // the name a right click gives with the value
        t.style.top = to - t.offsetHeight / 2 + 'px'; t.style.left = (left ? o.x - 10 - t.offsetWidth : o.x + 10) + 'px';
      }
      // A name at a line's end that a value would half cover is hidden whole while the values show.
      const shown = [...box.querySelectorAll('.fig-at:not(.fig-foot)')].map((n) => n.getBoundingClientRect());
      for (const t of svg.querySelectorAll('text[data-s]')) { const b = t.getBoundingClientRect(); if (shown.some((r) => r.left < b.right + 3 && r.right > b.left - 3 && r.top < b.bottom && r.bottom > b.top)) t.setAttribute('data-under', ''); }
      if (hold && asks) { read.hidden = false; read.dataset.held = ''; read.replaceChildren(); act(read, 'Ask about this', () => ask(`Tell me about ${String(m.at).toLowerCase()}: ${here.map((o) => `${o.name} ${o.value}`).join(', ')}.`)); const l = left ? m.x - 12 - read.offsetWidth : m.x + 12; read.style.left = l + 'px'; read.style.top = p.bottom - read.offsetHeight - 6 + 'px'; }
    };
    // A stretch or a patch of the plot, dragged over. It offers the question and a closer look, in the same label.
    const drop = () => { range = null; wash.hidden = true; read.hidden = true; delete read.dataset.held; live.textContent = ''; dim(); };
    const span = (b, done, speak) => {
      const p = svg.axes.plot, [x0, x1] = [Math.max(p.left, Math.min(b[0], b[2])), Math.min(p.right, Math.max(b[0], b[2]))], [y0, y1] = select === 'x' ? [p.top, p.bottom] : [Math.max(p.top, Math.min(b[1], b[3])), Math.min(p.bottom, Math.max(b[1], b[3]))];
      at = -1; clearMarks();
      const inside = C.within(marks, [x0, y0, x1, y1], free);
      range = { b: [x0, y0, x1, y1], marks: cursor ? null : new Set(inside), all: inside };
      wash.hidden = false; wash.dataset.way = select; wash.style.cssText = `left:${x0}px;top:${y0}px;width:${x1 - x0}px;height:${y1 - y0}px`;
      dim(); if (!done) return;
      if (!inside.length) return drop();
      const a = svg.axes, back = (v, [lo, hi], from, to) => lo + ((v - from) / (to - from)) * (hi - lo);
      const next = { x: [back(x0, a.xd, p.left, p.right), back(x1, a.xd, p.left, p.right)], y: select === 'x' ? undefined : [back(y1, a.yd, p.bottom, p.top), back(y0, a.yd, p.bottom, p.top)] };
      const what = C.rangeWords(inside, cursor);
      read.replaceChildren(); read.hidden = false; read.dataset.held = '';
      if (asks) act(read, `Ask about ${what}`, () => ask(C.question(what, inside)));
      else html(read, 'b', '', what.replace(/^these /, ''));
      if (!a.warped) act(read, 'Zoom in', () => { view = next; drop(); last = 0; paint(); tell(); });
      read.removeAttribute('data-bar'); delete read.dataset.inbar; read.style.color = ''; put(read, range.b, { hides: hides(null), inside: select === 'x' });
      if (speak) live.textContent = what;
    };
    const reset = () => { if (svg?.reset && !svg.axes) return svg.reset(); view = null; last = 0; paint(); tell(); };

    const listen = () => {
      const spot = (e) => { const r = svg.getBoundingClientRect(), v = svg.viewBox.baseVal, k = v.width / width; return [v.x + (e.clientX - r.left) * k, v.y + (e.clientY - r.top) * k]; };
      const near = ([x, y]) => {
        const within = (a, x, y) => a && x >= a.plot.left - 6 && x <= a.plot.right + 6 && y >= a.plot.top - 6 && y <= a.plot.bottom + 6, many = !svg.axes && marks.find((m) => m.axes?.cursor && within(m.axes, x, y)), p = svg.axes?.plot;
        if (many) { const own = marks.filter((m) => m.axes === many.axes && free(m)); let best = null, d = Infinity; for (const m of own) { const q = Math.abs(m.x - x) * 1000 + Math.abs(m.y - y); if (q < d) { d = q; best = m; } } return marks.indexOf(best); }
        if (cursor) { if (x < p.left - 6 || x > p.right + 6 || y < p.top - 6 || y > p.bottom + 6) return -1; let best = -1, d = Infinity; marks.forEach((m, i) => { if (!free(m)) return; const q = Math.abs(m.x - x) * 1000 + Math.abs(m.y - y); if (q < d) { d = q; best = i; } }); return best; }
        const k = svg.viewBox.baseVal.width / width; return C.nearest(marks, x, y, (S.marks.hit / 2 + 2) * k, free);
      };
      let from = null;
      svg.addEventListener('pointermove', (e) => {
        const q = spot(e);
        if (from) { if (select && (from.moved ||= Math.hypot(q[0] - from.at[0], q[1] - from.at[1]) > 4)) span([...from.at, ...q]); return; }
        const p = svg.axes?.plot; svg.style.cursor = select && p && q[0] >= p.left && q[0] <= p.right && q[1] >= p.top && q[1] <= p.bottom ? 'crosshair' : '';
        if (held || range || e.pointerType === 'touch') return;
        const i = near(q); if (i !== at) { const s = marks[i]?.s, was = marks[at]?.s; show(i, { still: true }); if (!cursor && soften && names.length > 1 && s !== was) { clearTimeout(rest); rest = setTimeout(() => dim(s, true), D.after); } }
        if (cursor) dim(i >= 0 && Math.abs(marks[i].y - q[1]) < 14 && Math.abs(marks[i].x - q[0]) < 40 ? marks[i].s : null, true);
      });
      svg.addEventListener('pointerleave', () => { if (!held && !range && !from) show(-1); });
      svg.addEventListener('pointerdown', (e) => {
        const q = spot(e), p = svg.axes?.plot; if (e.button || (p && (q[0] < p.left || q[1] > p.bottom))) return; // the words on the axes stay selectable
        if (!select && svg.viewBox.baseVal.width < width - 0.5) return;                                        // a picture looked at closer is dragged instead
        e.preventDefault(); if (range) drop(); from = { at: q }; if (e.pointerType !== 'touch') svg.setPointerCapture(e.pointerId);
      });
      svg.addEventListener('pointerup', (e) => {
        if (!from) return; const q = spot(e), was = from; from = null;
        if (was.moved) { span([...was.at, ...q], true); svg.focus({ preventScroll: true }); return; }
        const i = near(q); if (i < 0 || (held && i === at)) { show(held ? -1 : i); if (i < 0) svg.blur(); } else { show(i, { hold: true }); svg.focus({ preventScroll: true }); }
      });
      svg.addEventListener('pointercancel', () => { from = null; if (range) drop(); });
      svg.addEventListener('dblclick', () => view && reset());
      svg.addEventListener('blur', () => { if (!held && !range) show(-1); });
      svg.addEventListener('keydown', (e) => {
        if (e.metaKey || e.ctrlKey || e.altKey) return;
        const step = (by) => { const i = ranked.indexOf(at); return ranked[Math.min(ranked.length - 1, Math.max(0, i < 0 ? (by > 0 ? 0 : ranked.length - 1) : i + by))]; };
        const up = (by) => { const here = ranked.filter((i) => Math.abs(marks[i].x - marks[at].x) < 0.5).sort((a, b) => marks[a].y - marks[b].y); return here[Math.min(here.length - 1, Math.max(0, here.indexOf(at) + by))]; };
        const side = (by) => { const own = ranked.filter((i) => marks[i].s === marks[at].s); return own[Math.min(own.length - 1, Math.max(0, own.indexOf(at) + by))]; };
        const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1, PageDown: 10, PageUp: -10 }[e.key];
        if (e.shiftKey && (e.key === 'ArrowRight' || e.key === 'ArrowLeft') && select && (at >= 0 || range)) {      // grow a stretch from the mark being read
          e.preventDefault(); const p = svg.axes.plot, xs = [...new Set(marks.filter(free).map((m) => Math.round(m.x * 10) / 10))].sort((a, b) => a - b);
          const a = range?.anchor ?? marks[at].x, b = range?.edge ?? a, k = xs.findIndex((x) => x >= b - 0.1), to = xs[Math.min(xs.length - 1, Math.max(0, k + d))];
          span([Math.min(a, to) - 5, p.top, Math.max(a, to) + 5, p.bottom], true, true); if (range) Object.assign(range, { anchor: a, edge: to }); return;
        }
        if (e.key === 'Escape') { if (range) drop(); else if (at >= 0) show(-1); else if (kept.size) { kept.clear(); dim(); } else if (view) reset(); else return; e.preventDefault(); return; }
        if (e.key === 'Enter' || e.key === ' ') { if (at >= 0) { e.preventDefault(); show(at, { hold: !held }); } return; }
        if (e.key === '0' && view) return reset();
        if (e.key === '+' || e.key === '=' || e.key === '-') { const a = svg.axes; if (!a || a.names || a.warped || !select) return; e.preventDefault(); const f = e.key === '-' ? 1.25 : 0.8, g = ([lo, hi]) => { const c = (lo + hi) / 2, h = ((hi - lo) / 2) * f; return [c - h, c + h]; }; view = { x: g(a.xd), y: select === 'x' ? undefined : g(a.yd) }; last = 0; paint(); tell(); svg.focus(); return; }
        const go = e.key === 'Home' ? ranked[0] : e.key === 'End' ? ranked.at(-1) : d && (cursor && at >= 0 ? (/Up|Down$/.test(e.key) && !/^Page/.test(e.key) ? up(d) : side(d)) : step(d));
        if (go != null && ranked.length) { e.preventDefault(); if (range) drop(); show(go, { speak: true }); if (cursor) dim(marks[go].s); }
      });
    };
    const paint = () => {
      // A width the look asks for (px, "85mm", "half") is held within the room the figure has.
      if (LK.on && LK.look.width) { const out = host.parentElement, cs = getComputedStyle(out), room = out.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight), want = Math.floor(LK.width(room)); if (host.style.maxWidth !== want + 'px') host.style.maxWidth = want + 'px'; }
      const w = Math.floor(box.clientWidth); if (!w || w === last) return; last = width = w;
      size = Math.round(C.textSize(width) * scale * 100) / 100; const focused = document.activeElement === svg;
      let titleSize = C.titleSize(width) * scale, captionSize = S.type.caption * scale;
      if (LK.on) { const more = LK.text(size) / size; size = Math.round(size * more * 100) / 100; titleSize = LK.style('title', null, { size: titleSize * more }).size; captionSize = LK.style('caption', null, { size: captionSize * more }).size; list?.style.setProperty('font-size', LK.style('key', null, { size }).size + 'px'); }
      root.style.setProperty('--fig-text', size + 'px'); root.style.setProperty('--fig-title', titleSize + 'px'); root.style.setProperty('--fig-caption', captionSize + 'px'); root.style.setProperty('--fig-scale', scale);
      // Where the names at the line ends would now be shortened, the key says them instead.
      if (spare) { body.querySelector('.fig-key')?.remove(); endsOff = typeof direct === 'function' ? !direct(width, size) : width < (first ??= width) && Math.max(...spare.map((k) => C.widthOf(k.name, size))) > width * 0.4; key = endsOff ? spare : undefined; }
      if (!key || spare) { names.length = 0; ends.replaceChildren(); }
      if (spare && key) { const own = keyed(); box.before(own); if (LK.on) own.style.fontSize = LK.style('key', null, { size }).size + 'px'; }
      // The height a drawing asks for is for the words as they will be drawn, so it is asked once their size is settled.
      let natural = height ? Math.round(height.call ? height(width, size) : height) : C.height(width); if (LK.on) natural = Math.round(LK.height(width, natural));
      const fill = (tall) => {
        box.replaceChildren(); needs = 0;
        svg = el(box, 'svg', { width, height: tall, viewBox: `0 0 ${width} ${tall}`, role: 'img', tabindex: 0, 'aria-label': label || title, 'aria-description': 'Arrow keys read the marks. Enter keeps one.' + (select ? ' Shift and an arrow selects a range.' : '') + (select || zoom ? ' Plus and minus zoom, zero goes back.' : '') });
        svg.view = view; svg.room = room; marks = draw(svg, { width, height: tall, size }) || [];
      };
      let room = 0;
      fill(natural);
      if (needs > natural) fill(LK.on ? Math.min(needs, 2400) : needs);
      // Words beside the plot that run past the right edge (names at the line ends) get the room they need: axes drawn by
      // `axes` are drawn again that much narrower, while the plot keeps three fifths of the width.
      const a = svg.axes, beside = a?.drawn && !view ? pastEdges(svg).filter((w) => w.right > 1.5 && (w.r.left - w.f.left) * w.k >= a.plot.left) : [];
      if (beside.length) { const want = Math.ceil(width - a.plot.right + Math.max(...beside.map((w) => w.right * w.k)) + 2); if (want <= width * 0.4) { room = want; fill(svg.height.baseVal.value); } }
      // A word below the drawing makes it taller, unless a look set the height; one still past an edge is moved inside.
      const drawn = svg.height.baseVal.value, lowest = Math.max(0, ...pastEdges(svg).filter((w) => w.bottom > 1.5).map((w) => w.r.bottom - w.ay - w.f.top));
      if (lowest && drawn < 2400 && !(LK.on && LK.look.height)) fill(Math.min(Math.ceil(lowest + 2), 2400));
      svg.moved = keepIn(svg);
      if (svg.axes && !svg.axes.names && select) svg.dataset.select = select;
      ranked = marks.map((_, i) => i); const by = order ?? ((a, b) => a.x - b.x); if (!svg.axes?.names && (order || svg.axes)) ranked.sort((i, j) => by(marks[i], marks[j]));
      box.append(wash, line, ring, foot, read, live);
      if (svg.names?.length > 1) { box.append(ends); svg.names.sort((a, b) => a.y - b.y).forEach((n) => { const b = name(html(ends, 'button'), n.s); b.setAttribute('aria-label', n.name); b.style.cssText = `left:${n.x - 6}px;top:${n.y - n.h / 2}px;width:${n.w + 12}px;height:${n.h}px`; }); }
      words = [...svg.querySelectorAll('text[data-s]')].map((t) => t.getBBox()); at = -1; held = false; range = null; wash.hidden = true; clearMarks(); dim(); listen();
      svg.toggleAttribute('data-bare', !marks.length);
      if (!marks.length) { if (zoom) svg.setAttribute('aria-description', 'Plus and minus zoom, zero goes back.'); else { svg.removeAttribute('tabindex'); svg.removeAttribute('aria-description'); } }
      if (svg.note) { told ??= html(null, 'p', 'fig-caption fig-left-out'); if (!told.isConnected) toldAt.after(told); told.textContent = svg.note; } else { told?.remove(); }
      if (svg.note) svg.setAttribute('aria-description', [svg.note, svg.getAttribute('aria-description')].filter(Boolean).join(' '));
      if (zoom) zoomable(svg, (k) => { svg.style.overflow = k > 1 ? 'hidden' : ''; const was = !!view; view = k > 1 ? {} : null; if (at >= 0) show(at, { hold: held }); if (was !== !!view) tell(); });
      if (focused) svg.focus({ preventScroll: true });
    };

    // What the row above the figure asks for. Only the page that holds this frame is heard.
    const more = () => sheet.toggleAttribute('data-more', sheet.scrollTop + sheet.clientHeight < sheet.scrollHeight - 2); sheet.addEventListener('scroll', more, { passive: true });
    const flip = (on) => {
      if (on === !sheet.hidden) return;
      if (on) { const h = body.offsetHeight; if (!sheet.firstChild) sheet.append(source ? html(null, 'pre', '', source) : table(data)); sheet.style.height = h + 'px'; }
      sheet.hidden = !on; body.hidden = on; more(); tell();
    };
    sheet.addEventListener('keydown', (e) => { if (e.key === 'Escape') { e.preventDefault(); flip(false); svg.focus({ preventScroll: true }); } });
    // The figure for a paper: plot and key, no title and no caption, which belong to the paper's legend.
    const picture = async (kind) => {
      const ns = 'http://www.w3.org/2000/svg', out = document.createElementNS(ns, 'svg'), pad = 8, kh = key ? size * 1.3 + 14 : 0, W = width + pad * 2, H = svg.height.baseVal.value + kh + pad * 2;
      out.setAttribute('xmlns', ns); out.setAttribute('viewBox', `0 0 ${W} ${H}`); out.setAttribute('width', '183mm'); out.setAttribute('height', (183 * H) / W + 'mm'); out.setAttribute('font-family', L.font);
      el(out, 'title').textContent = title || label || 'Figure'; el(out, 'rect', { width: W, height: H, fill: L.ground });
      let x = pad; for (const [i, k] of (key ?? []).entries()) { const b = body.querySelectorAll('.fig-key > *')[i], g = el(out, 'g', { transform: `translate(${x} ${pad})` }); const m = b.querySelector('svg').cloneNode(true); m.setAttribute('y', (size * 1.3 - 14) / 2); m.setAttribute('overflow', 'visible'); g.append(m); write(g, k.name, { x: 21, y: size, 'font-size': size }); x += 41 + C.widthOf(k.name, size); }
      const g = el(out, 'g', { transform: `translate(${pad} ${pad + kh})` }); for (const n of svg.childNodes) g.append(n.cloneNode(true));
      const c = box.querySelector('canvas'); if (c) el(g, 'image', { href: c.toDataURL(), width, height: svg.height.baseVal.value });
      out.querySelectorAll('[data-s],[data-on],[data-read]').forEach((n) => { n.removeAttribute('data-s'); n.removeAttribute('data-on'); n.removeAttribute('data-read'); });
      if (kind === 'svg') return new XMLSerializer().serializeToString(out);
      const face = [...document.styleSheets].flatMap((s) => { try { return [...s.cssRules]; } catch { return []; } }).filter((r) => r instanceof CSSFontFaceRule).map((r) => r.cssText).join(''), st = el(null, 'style'); st.textContent = face; out.prepend(st);
      const px = Math.round((183 / 25.4) * 300), py = Math.round((px * H) / W); out.setAttribute('width', px); out.setAttribute('height', py);
      const img = new Image(); img.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(new XMLSerializer().serializeToString(out)); await img.decode();
      const k = document.createElement('canvas'); k.width = px; k.height = py; k.getContext('2d').drawImage(img, 0, 0, px, py);
      return k.toDataURL('image/png');
    };
    addEventListener('message', async (e) => {
      const d = e.data; if (e.source !== parent || d?.type !== 'biorouter-figure-do' || d.v !== 1) return;
      if (d.do === 'table' && (data || source)) flip(true); else if (d.do === 'plot') flip(false); else if (d.do === 'reset') reset();
      else if (d.do === 'copy' && (data || source)) send({ type: 'biorouter-figure-file', v: 1, id: d.id, kind: 'text', data: source ?? [data.columns, ...data.rows].map((r) => r.map((v) => String(v ?? '').replace(/[\t\n]/g, ' ')).join('\t')).join('\n') });
      else if (d.do === 'svg' || d.do === 'png') { await document.fonts.ready; send({ type: 'biorouter-figure-file', v: 1, id: d.id, kind: d.do, data: await picture(d.do) }); }
    });
    // Leaving the frame lets go of what was pointed at or held by the pointer. A held series and a closer look stay.
    addEventListener('blur', () => { if (svg) { if (range) drop(); show(-1); } });
    host.redraw = () => { last = 0; guard(paint); }; // a control moved: the same figure, drawn again at the same width
    // Both faces, so italic words (names on an axis) are measured in their own face, not a stand-in that is wider.
    Promise.all([`600 16px ${font}`, `italic 400 16px ${font}`].map((f) => document.fonts.load(f).catch(() => {}))).then(() => guard(() => { paint(); tell(); new ResizeObserver(() => guard(paint)).observe(box); }));
  };
  window.BioRouterViz = {
    ends: () => !endsOff, style: { ...L, mode, family, scale, place, look: chosen }, marks: S.marks, text: given, guard, fail, flaw, ask, zoomable, el: (parent, name, attrs) => el(parent, name, adoptAttrs(name, attrs)), write: (parent, text, attrs) => write(parent, text, adoptAttrs('text', attrs)), note,
    house: (hex) => handed.has(String(hex).toUpperCase()), made: (node) => made.has(node), adopt: null, axes, points, region, bar, endNames, endLabels, keepIn, calledNow, nameMarks, rule, table, figure, useLook, shapePath,
    colors: (names, roles) => hand(LK.colors(names, roles)), ramp: (t) => hand(LK.ramp(L.ramp)(t)), diverge: (t) => hand(LK.diverge(L.diverge)(t)), inkOn: L.inkOn, onFill, body: L.body, edgeOf: L.edgeOf, lineOf: L.lineOf, wordOf: L.wordOf,
    format: C.format, domain: C.domain, wrap: C.wrap, namesFit: C.namesFit, namesStand: C.namesStand, turnOf: C.turnOf, printedEvery: C.printedEvery, runOf: C.runOf, measure: C.widthOf, box: C.box, swarm: C.swarm, spread: C.spread, crosses: C.crosses, placeNames: C.placeNames, dashes: C.dashes,
  };
})();
