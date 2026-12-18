// The library a figure's script writes with. A script makes plots out of layers; this file reads them, works out every axis,
// place, name and mark at a given width, and says what is wrong in words a model can act on. It has no DOM: the page paints
// what `scene` answers, and the tool runs the same file before the answer to know what was drawn.
export const plotKit = (C, S, LW) => {
  const A = S.axis,
    M = S.marks;
  class Mistake extends Error {}
  const stop = (text) => {
    throw new Mistake(text);
  };
  const listed = (names, most = 12) =>
    names.slice(0, most).join(', ') + (names.length > most ? ` and ${names.length - most} more` : '');
  const count = (n, one, many = one + 's') => `${n} ${n === 1 ? one : many}`;
  // The columns a mistake names, or why there are none.
  const columnsOf = (t) =>
    !t.rows.length
      ? 'The table has no rows.'
      : !t.names.length
        ? 'The table has no columns.'
        : `The table has ${listed(t.names)}.`;
  const lower = (s) => String(s).toLowerCase();
  // OKLab, the same arithmetic the look layer uses, enough to make a hue word into a color.
  const dec = (v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4),
    enc = (v) => (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055);
  const toLch = (h) => {
    const [r, g, b] = [1, 3, 5].map((i) => dec(parseInt(h.slice(i, i + 2), 16) / 255)),
      l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b),
      m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b),
      q = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b),
      A = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * q,
      B = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * q;
    return [
      0.2104542553 * l + 0.793617785 * m - 0.0040720468 * q,
      Math.hypot(A, B),
      ((Math.atan2(B, A) * 180) / Math.PI + 360) % 360,
    ];
  };
  const fromLch = (Lv, Cv, H) => {
    const t = (H * Math.PI) / 180;
    for (let c = Cv; ; c *= 0.94) {
      const M2 = c * Math.cos(t),
        N = c * Math.sin(t),
        l = (Lv + 0.3963377774 * M2 + 0.2158037573 * N) ** 3,
        m = (Lv - 0.1055613458 * M2 - 0.0638541728 * N) ** 3,
        q = (Lv - 0.0894841775 * M2 - 1.291485548 * N) ** 3,
        rgb = [
          4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * q,
          -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * q,
          -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * q,
        ];
      if (c < 0.002 || rgb.every((v) => v > -1e-4 && v < 1 + 1e-4))
        return (
          '#' +
          rgb
            .map((v) =>
              Math.round(255 * enc(Math.min(1, Math.max(0, v))))
                .toString(16)
                .padStart(2, '0')
            )
            .join('')
            .toUpperCase()
        );
    }
  };
  const near = (word, options) => {
    const far = (a, b) => {
      const d = Array.from({ length: b.length + 1 }, (_, j) => j);
      for (let i = 1; i <= a.length; i++) {
        let p = d[0];
        d[0] = i;
        for (let j = 1; j <= b.length; j++) {
          const q = d[j];
          d[j] = Math.min(d[j] + 1, d[j - 1] + 1, p + (a[i - 1] !== b[j - 1]));
          p = q;
        }
      }
      return d[b.length];
    };
    const w = lower(word),
      found = options
        .map((o) => [lower(o) === w ? 0 : lower(o).startsWith(w) || w.startsWith(lower(o)) ? 1 : far(w, lower(o)), o])
        .sort((a, b) => a[0] - b[0])[0];
    return found && found[0] <= Math.max(1, Math.min(2, w.length / 3)) ? found[1] : null;
  };

  // ── Values ────────────────────────────────────────────────────────────────────────────────────────────────────────
  const NONE = /^(|na|n\/a|nan|null|none|-)$/i,
    DATE = /^\d{4}-\d\d(-\d\d)?(T[\d:.Z+-]*)?$/;
  const tidy = (v) => {
    if (v == null || (typeof v === 'number' && !Number.isFinite(v))) return null;
    if (v instanceof Date) return v.toISOString().slice(0, 10);
    if (typeof v === 'boolean') return v ? 'Yes' : 'No';
    if (typeof v !== 'string') return v;
    const t = v.trim();
    return NONE.test(t) ? null : t !== '' && !Number.isNaN(Number(t)) ? Number(t) : t;
  };
  const csv = (text) => {
    const cut = (line) =>
      [...line.matchAll(/("([^"]*)"|[^,]*)(,|$)/g)]
        .slice(0, -1 || undefined)
        .filter((m, i, all) => i < all.length && (m[0] !== '' || i === 0))
        .map((m) => (m[2] ?? m[1]).trim());
    const [head, ...lines] = text
        .trim()
        .split(/\r?\n|;/)
        .map((l) => l.trim())
        .filter(Boolean),
      names = cut(head);
    return lines.map((l) => {
      const cells = cut(l);
      return Object.fromEntries(names.map((n, i) => [n, tidy(cells[i])]));
    });
  };
  const unitOf = (title) => {
    const u = /\(([^()]{1,18})\)\s*$/.exec(title ?? '')?.[1];
    return !u || /^(n|count|vs .*)$/i.test(u) ? '' : u === '%' ? '%' : ' ' + u;
  };
  const bare = (title) => String(title ?? '').replace(/\s*\([^()]*\)\s*$/, '');
  // A function is drawn over the x range of the plot's own data, or over the x axis when its limits were set (as ggplot2's
  // geom_function), or over its own domain when given; a rule with a slope crosses the whole plot.
  const fnSpan = (q, l, dx = q.ax.x.domain) => {
    const own = l.opt.domain?.map((d) => q.ax.x.to(tidy(d))),
      set = q.ax.x.spec?.domain,
      seen = set?.length === 2 && set.every((d) => d != null) ? null : q.ax.x.seen;
    const [a, b] = own ?? (l.across || !seen ? dx : seen);
    return [Math.max(a, dx[0]), Math.min(b, dx[1])];
  };
  const sayAll = (v) =>
    typeof v === 'number' && v !== 0 && Math.abs(v) < 1e-3 ? v.toExponential(1).replace('.0e', 'e') : say(v);
  const say = (v) =>
    typeof v !== 'number' ? String(v) : C.format(v, Number.isInteger(v) ? 1 : Math.abs(v) >= 100 ? 0.1 : 0);
  // A number that names something (a year on a names axis, a group) is written whole: 2001, never 2,000, which two
  // years would share. Past 9,999 it keeps its commas.
  const named = (v) => {
    if (typeof v !== 'number') return String(v);
    const n = Number(v.toPrecision(12)),
      a = Math.abs(n);
    return (n < 0 ? '−' : '') + (Number.isInteger(n) && a >= 1e4 ? thousands(a) : String(a));
  };
  const mean = (v) => v.reduce((a, b) => a + b, 0) / v.length;
  const sd = (v) => {
    const m = mean(v);
    return v.length < 2 ? 0 : Math.sqrt(v.reduce((a, b) => a + (b - m) ** 2, 0) / (v.length - 1));
  };
  const quantile = (v, p) => {
    const s = [...v].sort((a, b) => a - b),
      i = (s.length - 1) * p,
      k = Math.floor(i);
    return s[k] + ((s[k + 1] ?? s[k]) - s[k]) * (i - k);
  };
  const median = (v) => quantile(v, 0.5);
  const T95 = [
    12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.16, 2.145, 2.131, 2.12, 2.11,
    2.101, 2.093, 2.086, 2.08, 2.074, 2.069, 2.064, 2.06, 2.056, 2.052, 2.048, 2.045, 2.042,
  ];
  const t95 = (df) => T95[df - 1] ?? 1.96 + 2.4 / df;
  const CENTER = {
    mean,
    median,
    sum: (v) => v.reduce((a, b) => a + b, 0),
    count: (v) => v.length,
    min: (v) => Math.min(...v),
    max: (v) => Math.max(...v),
  };
  const SPREAD = {
    sem: (v) => {
      const m = mean(v),
        e = sd(v) / Math.sqrt(v.length);
      return [m, m - e, m + e, e];
    },
    sd: (v) => {
      const m = mean(v),
        e = sd(v);
      return [m, m - e, m + e, e];
    },
    ci: (v) => {
      const m = mean(v),
        e = v.length < 2 ? 0 : (t95(v.length - 1) * sd(v)) / Math.sqrt(v.length);
      return [m, m - e, m + e, e];
    },
    iqr: (v) => [median(v), quantile(v, 0.25), quantile(v, 0.75)],
    range: (v) => [median(v), Math.min(...v), Math.max(...v)],
  };
  const stars = (p) => (p <= 0.0001 ? '****' : p <= 0.001 ? '***' : p <= 0.01 ? '**' : p <= 0.05 ? '*' : 'NS');

  // ── The script's own words ────────────────────────────────────────────────────────────────────────────────────────
  const ANY = ['x', 'y', 'color', 'hover', 'as'],
    SPAN = ['x2', 'y2'];
  // Every layer that draws marks takes `opacity` (0 to 1) and `legend` (false keeps its groups out of the key).
  const TAKES = {
    points: [...ANY, 'shape', 'size', 'name', 'label', 'width', 'shift', 'of', 'open', 'dodge', 'legend', 'opacity'],
    line: [
      ...ANY,
      ...SPAN,
      'dash',
      'step',
      'of',
      'order',
      'name',
      'weight',
      'series',
      'domain',
      'dodge',
      'legend',
      'opacity',
    ],
    area: [...ANY, ...SPAN, 'stack', 'step', 'name', 'series', 'legend', 'opacity'],
    bars: [...ANY, ...SPAN, 'of', 'stack', 'width', 'shift', 'label', 'name', 'dodge', 'legend', 'opacity'],
    errors: [...ANY, ...SPAN, 'by', 'of', 'width', 'shift', 'dodge', 'legend', 'weight', 'opacity'],
    box: [...ANY, 'width', 'shift', 'dodge', 'legend', 'opacity'],
    density: [...ANY, 'width', 'shift', 'side', 'trim', 'dodge', 'legend', 'opacity'],
    hist: [...ANY, 'bins', 'legend', 'opacity'],
    tiles: [...ANY, ...SPAN, 'width', 'height', 'label', 'fill', 'name', 'legend', 'opacity'],
    text: [...ANY, 'text', 'italic', 'anchor', 'shift', 'dx', 'dy', 'dodge', 'legend'],
    links: [...ANY, ...SPAN, 'arrow', 'dash', 'weight', 'name', 'legend', 'opacity'],
    ellipse: [...ANY, 'level', 'dash', 'legend', 'opacity'],
    fit: [...ANY, 'legend', 'opacity'],
    rule: ['x', 'y', 'slope', 'intercept', 'name', 'color', 'dash', 'as'],
    band: ['x', 'y', 'name', 'color', 'as'],
    plot: ['x', 'y', 'color', 'shape', 'name', 'height', 'aspect', 'legend'],
    axis: ['title', 'log', 'names', 'domain', 'ticks', 'reverse', 'hide', 'italic', 'format', 'zero'],
  };
  // Where opacity cannot be honored, one sentence says what does the job instead.
  const NO_OPACITY = {
    text: 'text takes no opacity, since its ink is chosen to read on what lies under it; for a quieter word, use color: "muted".',
    rule: 'rule takes no opacity; for a quieter rule, use color: "muted" or dash: "dotted".',
    band: 'band takes no opacity, since it is a light wash already; leave out its color for the lightest one.',
    plot: 'plot takes no opacity; give it to a layer, as .points({opacity: 0.5}).',
  };
  // Other libraries' words for an option that has another name here, offered as "Did you mean".
  const MEANT = { transparency: 'opacity' };
  const ALIAS = {
    alpha: 'opacity',
    colour: 'color',
    fill: 'color',
    stroke: 'color',
    error: 'by',
    offset: 'shift',
    xend: 'x2',
    yend: 'y2',
    nudge_x: 'dx',
    nudge_y: 'dy',
    show_legend: 'legend',
    showlegend: 'legend',
    range: 'domain',
    detail: 'series',
    each: 'series',
    // Observable Plot's and Vega-Lite's dash, and R's line type, where a layer takes a dash.
    strokeDasharray: 'dash',
    strokeDash: 'dash',
    linetype: 'dash',
    lty: 'dash',
    min: null,
    max: null,
    type: null,
  };
  // Words that mean ours on one layer only: a rule's label is its name, as ggplot2's geom_hline(yintercept) is its y.
  const ALIAS_ON = {
    rule: { label: 'name', text: 'name', xintercept: 'x', yintercept: 'y' },
    band: { label: 'name', text: 'name' },
    text: { label: 'text' },
    axis: { tickFormat: 'format', tickformat: 'format', label: 'title' },
  };
  // A line's width in pixels (strokeWidth, linewidth, lwd) is a weight here: times the layer's usual width.
  const PX_WIDTH = ['strokeWidth', 'stroke_width', 'strokewidth', 'lineWidth', 'linewidth', 'line_width', 'lwd', 'width'];
  const BASE_WIDTH = { line: M.line, links: M.boxLine, errors: M.boxLine, ellipse: M.line * 0.75 };
  // The words another library gives where a layer has none, each said back with what does the job here.
  const NOT_HERE = {
    curve: [
      ['line', 'area'],
      (who, v) =>
        `${who}: curve ${quoted(v)} bends the line between its points; a line here joins them straight, or in steps with step: true. Leave curve out.`,
    ],
    arrow: [
      ['line', 'area'],
      (who) =>
        `${who} has no arrow; an arrow is a link from one place to another, as .links({x: "x0", y: "y0", x2: "x1", y2: "y1", arrow: true}).`,
    ],
    sort: [
      ['bars', 'points', 'box'],
      (who) => `${who}: names follow the rows' order, so sort the rows first, as .${who}(TABLE.slice().sort((a, b) => b.value - a.value)).`,
    ],
    outliers: [['box'], () => 'box draws no single points past its whiskers; to show every value add points, as .box().points().'],
    labels: [
      ['axis'],
      () => 'axis: its labels are the values themselves; give names: ["A", "B"] for the order of names, or format for numbers, as format: "%".',
    ],
    frame: [
      ['plot'],
      (who, v) =>
        `plot has no option "frame". For one picture for each ${quoted(v)}, give data a control, as controls: [{name: "frame", type: "frames", values: [...]}], and draw the rows of VALUE.frame, as plot(TABLE.filter((r) => r[${quoted(v)}] === VALUE.frame), {...}).`,
    ],
    panel: [
      ['plot'],
      (who, v) =>
        `plot has no option "panel". For one panel for each ${quoted(v)}, use facet, as facet(TABLE, ${quoted(v)}, (rows, name) => plot(rows, {x: "x", y: "y"}).points()).`,
    ],
  };
  NOT_HERE.frames = NOT_HERE.animate = NOT_HERE.frame;
  NOT_HERE.facet = NOT_HERE.facets = NOT_HERE.panels = NOT_HERE.panel;
  // Another library's two ends of a range, read as one range on that axis: {xmin: 1, xmax: 2} is {x: [1, 2]}.
  const SPANS = [
    ['x1', 'x2', 'x'],
    ['xmin', 'xmax', 'x'],
    ['x0', 'x1', 'x'],
    ['xstart', 'xend', 'x'],
    ['start', 'end', 'x'],
    ['from', 'to', 'x'],
    ['x', 'x2', 'x'],
    ['y1', 'y2', 'y'],
    ['ymin', 'ymax', 'y'],
    ['y0', 'y1', 'y'],
    ['y', 'y2', 'y'],
  ];
  const spans = (o) => {
    if (!o || typeof o !== 'object' || Array.isArray(o)) return o;
    const out = { ...o };
    for (const [a, b, k] of SPANS)
      if (out[a] != null && out[b] != null && !Array.isArray(out[a]) && !Array.isArray(out[k])) {
        const v = [out[a], out[b]];
        delete out[a];
        delete out[b];
        out[k] = v;
      }
    return out;
  };
  const FILTER = Symbol('filter'),
    ORIENT = Symbol('orientation');
  const LAYERS = ['points', 'line', 'area', 'bars', 'errors', 'box', 'density', 'hist', 'tiles', 'text', 'links', 'fit', 'ellipse'];
  // A value a refusal says back, cut at 40 characters so a long one cannot fill the message.
  const quoted = (v) => {
    const s = typeof v === 'function' ? 'a function' : (JSON.stringify(v) ?? String(v)),
      c = [...s];
    return c.length > 40 ? `${c.slice(0, 40).join('')}…` : s;
  };
  // R's line types by number or name, as dash words; 0 (blank), 6 and twodash have none here.
  const LINE_TYPES = {
    1: 'solid',
    2: 'dashed',
    3: 'dotted',
    4: 'dashdot',
    5: 'long',
    dotdash: 'dashdot',
    longdash: 'long',
  };
  const lineType = (who, k, v) => {
    const w = typeof v === 'string' ? lower(v).trim() : v;
    if (Object.hasOwn(LINE_TYPES, w)) return LINE_TYPES[w];
    if (typeof w === 'number' || /^\d+$/.test(w) || ['twodash', 'blank'].includes(w))
      stop(
        `${who}: ${k} ${quoted(v)} has no dash here. Give dash a word (${Object.keys(DASHES).join(', ')}) or numbers as "6 4".`
      );
    return v;
  };
  // The word a script gave a layer's dash in (linetype, strokeDash...), so a refusal says it back.
  const DASH_WORD = Symbol('dash word');
  // Every word an option object may hold, so options such as {strokeDash: [2, 2]} are never read as a table.
  const OPTION_WORDS = new Set([
    ...Object.values(TAKES).flat(),
    ...Object.keys(ALIAS).filter((k) => ALIAS[k]),
    ...Object.values(ALIAS_ON).flatMap(Object.keys),
  ]);
  const words = (who, given) => {
    const out = {},
      takes = TAKES[who];
    for (let [k, v] of Object.entries(given ?? {})) {
      // A plot's group and hover are its layers' own, as each layer that takes them inherits them.
      if (who === 'plot' && ['group', 'series', 'hover'].includes(k)) {
        out[k === 'hover' ? 'hover' : 'series'] = v;
        continue;
      }
      // An ellipse is a line too, and takes a line's weight.
      if (k === 'weight' && who === 'ellipse') {
        if (!(typeof v === 'number' && v > 0))
          stop(`ellipse: weight is a number above 0, times the usual width; it is ${JSON.stringify(v)}.`);
        out.weight = v;
        continue;
      }
      if (PX_WIDTH.includes(k) && !takes.includes(k) && BASE_WIDTH[who]) {
        if (!(typeof v === 'number' && v > 0)) stop(`${who}: ${k} is a width in pixels, as 2; it is ${quoted(v)}.`);
        out.weight = Math.round((v / BASE_WIDTH[who]) * 100) / 100;
        continue;
      }
      // A layer's filter keeps the rows it is true of, as giving the layer TABLE.filter(...) does.
      if (k === 'filter' && LAYERS.includes(who)) {
        if (typeof v !== 'function' && !(v && typeof v === 'object' && !Array.isArray(v)))
          stop(`${who}: filter is a function of a row, as filter: (r) => r.group === "A"; it is ${quoted(v)}.`);
        out[FILTER] = v;
        continue;
      }
      // Which way bars or clouds stand comes from the axis of names; a script that says so is read against it.
      if (k === 'orientation' && ['bars', 'box', 'density', 'hist'].includes(who)) {
        const w = lower(String(v));
        out[ORIENT] = ['v', 'vertical', 'x', 'columns'].includes(w)
          ? 'vertical'
          : ['h', 'horizontal', 'y', 'rows'].includes(w)
            ? 'horizontal'
            : stop(`${who}: orientation is "vertical" or "horizontal", not ${quoted(v)}.`);
        continue;
      }
      // Points on an axis of names spread by themselves, never at random; jitter asks for that.
      if (k === 'jitter' && who === 'points') continue;
      if (k === 'outliers' && who === 'box' && [false, 'false', 'none', 'hide'].includes(v)) continue;
      if (k === 'sort' && who === 'bars' && [false, 'none', 'given'].includes(v)) continue;
      if (k === 'curve' && ['line', 'area'].includes(who)) {
        const w = lower(String(v)).replace(/[-_ ]/g, '');
        if (['linear', 'straight', 'curvelinear'].includes(w)) continue;
        if (['step', 'stepafter', 'hv', 'curvestepafter'].includes(w)) {
          out.step = true;
          continue;
        }
      }
      // A text layer's number format is the axis's: a d3 format (".1f"), a unit to follow each number, or a function.
      if (k === 'format' && who === 'text') {
        out.format =
          typeof v === 'function'
            ? v
            : typeof v === 'string' && /[$,.~]/.test(v) && NUMBER_FORMAT.test(v)
              ? numberFormat('text', v)
              : typeof v === 'string'
                ? (n) => `${n}${v}`
                : stop(`text: format is a unit, as "%", a number format, as ".1f", or a function; it is ${quoted(v)}.`);
        continue;
      }
      if (k === 'anchor' && who === 'text') {
        const w = lower(String(v)).trim();
        const a = { start: 'start', left: 'start', end: 'end', right: 'end', middle: 'middle', center: 'middle', centre: 'middle' }[w];
        if (!a) stop(`text: anchor is "start", "middle" or "end", not ${quoted(v)}.`);
        out.anchor = a;
        continue;
      }
      if (NOT_HERE[k]?.[0].includes(who) && !takes.includes(k)) stop(NOT_HERE[k][1](who, v));
      // A bar starts at zero; another library's baseline of zero says so, and any other baseline is a bar with two ends.
      if (who === 'bars' && ['baseline', 'base', 'y0'].includes(k)) {
        if (v === 0 || v === '0') continue;
        stop('bars start at zero; to start a bar elsewhere give it two ends, as .bars({y: ["start", "end"]}).');
      }
      if (who === 'area' && ['baseline', 'y0'].includes(k))
        stop('area: for an area between two lines give it y and y2, as .area({y: "low", y2: "high"}).');
      // position: "dodge" | "identity" | "stack" | "fill", in ggplot2's words, is dodge or stack here.
      if (k === 'position' && takes.includes('dodge')) {
        const w = lower(String(v)).replace(/^position_/, '');
        if (['dodge', 'dodge2'].includes(w)) {
          out.dodge = true;
          continue;
        }
        if (['identity', 'jitter'].includes(w)) {
          out.dodge = false;
          continue;
        }
        if (typeof v === 'number')
          stop(`${who}: position is "dodge" or "identity"; to move the marks off their place give shift, as shift: ${v}.`);
        if (['stack', 'fill'].includes(w) && takes.includes('stack')) {
          out.stack = w === 'fill' ? 'share' : true;
          continue;
        }
        stop(
          `${who}: position is "dodge", "identity"${takes.includes('stack') ? ', "stack" or "fill"' : ''}, not "${v}".`
        );
      }
      // ggplot2's group draws one line per value and never colors; anywhere but a line or an area it is a mistake.
      if (k === 'group') {
        if (takes.includes('series')) {
          out.series = v;
          continue;
        }
        stop(
          `${who} has no option "group". Did you mean color?${who === 'plot' ? ' For one line per value, give group to .line() or .area().' : ''} It takes ${takes.join(', ')}.`
        );
      }
      // A radius is half the size, which is a diameter. A column of radii sizes the points as a column of sizes does.
      if (k === 'radius' && takes.includes('size')) {
        out.size = typeof v === 'number' ? v * 2 : v;
        continue;
      }
      const to = takes.includes(k)
        ? k
        : takes.includes(ALIAS_ON[who]?.[k])
          ? ALIAS_ON[who][k]
          : takes.includes(ALIAS[k])
            ? ALIAS[k]
            : null;
      if (!to && (k === 'opacity' || ALIAS[k] === 'opacity') && NO_OPACITY[who]) stop(NO_OPACITY[who]);
      // A layer's word in plot() goes to the layer, as the refusal writes it.
      const theirs = !to && who === 'plot' && ['line', 'points', 'bars', 'links', 'area'].find((n) => TAKES[n].includes(k));
      if (theirs) stop(`plot has no option "${k}"; give it to a layer, as .${theirs}({${k}: ${quoted(v)}}).`);
      if (to === 'dash' && (k === 'linetype' || k === 'lty')) v = lineType(who, k, v);
      if (!to) {
        const meant = takes.includes(MEANT[k]) ? MEANT[k] : near(k, takes);
        stop(`${who} has no option "${k}".${meant ? ` Did you mean "${meant}"?` : ''} It takes ${takes.join(', ')}.`);
      }
      if (to === 'opacity' && !(typeof v === 'number' && v >= 0 && v <= 1))
        stop(`${who}: opacity is a number from 0 to 1, as 0.5; it is ${JSON.stringify(v)}.`);
      if (to === 'weight' && !(typeof v === 'number' && v > 0))
        stop(`${who}: weight is a number above 0, times the usual width; it is ${JSON.stringify(v)}.`);
      // legend: false (or "none") keeps the groups out of the key; true is the default.
      if (to === 'legend') {
        const w = typeof v === 'string' ? lower(v) : v;
        if ([false, 'false', 'none', 'off', 'hide', 'hidden', 'no'].includes(w)) v = false;
        else if ([true, 'true', 'auto', 'on', 'show', 'yes'].includes(w)) v = true;
        else stop(`${who}: legend is true or false; it is ${JSON.stringify(v)}.`);
      }
      out[to] = v;
      if (to === 'dash') out[DASH_WORD] = k;
    }
    return out;
  };
  const SAME = {
    point: 'points',
    scatter: 'points',
    dot: 'points',
    dots: 'points',
    jitter: 'points',
    beeswarm: 'points',
    swarm: 'points',
    strip: 'points',
    lines: 'line',
    liney: 'line',
    path: 'line',
    curve: 'line',
    step: 'line',
    areay: 'area',
    bar: 'bars',
    bary: 'bars',
    col: 'bars',
    column: 'bars',
    columns: 'bars',
    rect: 'bars',
    segment: 'links',
    segments: 'links',
    arrow: 'links',
    arrows: 'links',
    link: 'links',
    errorbar: 'errors',
    errorbars: 'errors',
    error: 'errors',
    whiskers: 'errors',
    pointrange: 'errors',
    linerange: 'errors',
    boxplot: 'box',
    boxes: 'box',
    violin: 'density',
    kde: 'density',
    ridge: 'density',
    histogram: 'hist',
    heatmap: 'tiles',
    tile: 'tiles',
    raster: 'tiles',
    cell: 'tiles',
    cells: 'tiles',
    label: 'text',
    labels: 'text',
    texty: 'text',
    annotate: 'text',
    words: 'text',
    smooth: 'fit',
    regression: 'fit',
    lm: 'fit',
    abline: 'rule',
    ref: 'rule',
    refline: 'rule',
    span: 'band',
    shade: 'band',
    ribbon: 'band',
    significance: 'bracket',
    signif: 'bracket',
    pvalue: 'bracket',
    compare: 'bracket',
    xlab: 'x',
    ylab: 'y',
    xaxis: 'x',
    yaxis: 'y',
    ggtitle: 'title',
    palette: 'colors',
    colours: 'colors',
    scale_color: 'colors',
    top: 'above',
    bottom: 'below',
    marginal: 'above',
  };
  // The methods that are not layers, as an unknown method's refusal lists them after the layers.
  const EVERY =
    'Across the plot: .rule .band .bracket .draw. Axes and look: .x .y .title .colors .shapes. Arrange: .above .below .left .right .inset .zoom.';
  // Other libraries' axis titles, limits, log scales and titles, written as ours from the arguments they were given.
  const q = (v) => JSON.stringify(v ?? '');
  // A domain written high to low is refused, and the refusal writes it low to high, turned: .y({domain: [0, 0.34], reverse: true}).
  const domainCall = (k, [a, b]) =>
    typeof a === 'number' && typeof b === 'number' && a > b
      ? `.${k}({domain: [${b}, ${a}], reverse: true})`
      : `.${k}({domain: [${[a, b].filter((v) => v != null).map(q).join(', ')}]})`;
  const titled = (k) => (t) => `.${k}({title: ${q(t)}})`,
    limited = (k) => (a, b) => domainCall(k, [a, b].flat().filter((v) => v != null).map(Number)),
    logged = (k) => () => `.${k}({log: true})`,
    headed = (t) => `.title(${q(t)})`;
  const FORMS = {};
  for (const k of ['x', 'y']) {
    for (const n of ['label', 'lab', 'title', '_title', '_label', 'axis_title', 'axis_label'])
      FORMS[`${k}${n}`] = titled(k);
    FORMS[`set_${k}label`] = FORMS[`set_${k}title`] = titled(k);
    for (const n of ['lims', 'range', '_range', '_domain', 'domain']) FORMS[`${k}${n}`] = limited(k);
    FORMS[`set_${k}lim`] = limited(k);
    FORMS[`log${k}`] = FORMS[`semilog${k}`] = logged(k);
    FORMS[`${k}scale`] = FORMS[`set_${k}scale`] = (w) => (lower(String(w)) === 'log' ? `.${k}({log: true})` : `.${k}({...})`);
  }
  for (const n of ['ggtitle', 'set_title', 'suptitle', 'main', 'heading']) FORMS[n] = headed;
  // A domain of two numbers given high first: the call that draws it, after the refusal.
  const highFirst = (k, d) =>
    Array.isArray(d) && d.length === 2 && d.every((v) => typeof v === 'number' && Number.isFinite(v)) && d[0] > d[1]
      ? ` Did you mean ${domainCall(k, d)}?`
      : '';
  const NO_KEY_TITLE = 'The key takes no title; its names say what each color is.';
  // Other libraries' methods that mean what one of ours does, called as ours with the call's own arguments: Observable
  // Plot's ruleX(0.24) is .rule({x: 0.24}), ggplot2's xlim(0, 5) is .x({domain: [0, 5]}). Each takes the plot's own
  // methods `o` and the name the script wrote.
  const ruled = (k) => (o, name, v, opts) => {
    const other = k === 'x' ? 'y' : 'x',
      values = Array.isArray(v) && v.every((w) => w == null || typeof w !== 'object');
    if (v && typeof v === 'object' && !values) {
      // Its own table and options, as Plot.ruleX(rows, {x: "pooled"}), or options alone.
      const w = opts ?? v;
      if (w && w[k] == null && w[`${k}intercept`] == null && w.slope == null && w.intercept == null && w[other] != null)
        stop(
          `.${name}() stands at ${k}; give it ${k}, as .${name}({${k}: 0}). For a rule at ${other}, give .rule({${other}: ${quoted(w[other])}}).`
        );
      return opts === undefined ? o.rule(v) : o.rule(v, opts);
    }
    if (values && !v.length) stop(`.${name}() was given no values; give it one, as .${name}([0]).`);
    for (const w of values ? v : [v]) o.rule({ ...opts, [k]: w });
    return o.plot.api;
  };
  const scaled = (k) => (o, name, spec) => {
    if (!spec || typeof spec !== 'object' || Array.isArray(spec)) return o[k](spec);
    const { label, type, ...rest } = spec;
    if (label !== undefined && rest.title === undefined) rest.title = label;
    if (type !== undefined) {
      const t = lower(type);
      if (t === 'log') rest.log = true;
      else if (t !== 'linear')
        stop(`${name}: type is "log" or "linear", not ${quoted(type)}. A column of text gives an axis of names by itself.`);
    }
    return o[k](rest);
  };
  const limit = (k) => (o, name, a, b) => {
    const end = (v) => (v == null || Number.isNaN(v) ? null : v),
      [lo, hi] = (Array.isArray(a) ? a : [a, b]).map(end);
    if (lo == null && hi == null) stop(`${name}: give it the low end and the high end, as .${name}(0, 10).`);
    if (typeof lo === 'number' && typeof hi === 'number' && lo > hi)
      stop(`${name}(${lo}, ${hi}) runs high to low. Did you mean ${domainCall(k, [lo, hi])}?`);
    return o[k]({ domain: [lo, hi] });
  };
  // ggplot2's scale_x_log10() and scale_x_reverse(), whose first argument is the axis title.
  const scale = (k, w) => (o, name, t) => o[k]({ ...(typeof t === 'string' ? { title: t } : t), ...w });
  const KEYED = ['color', 'colour', 'fill', 'shape', 'linetype', 'size', 'group'];
  const ADAPT = {
    rulex: ruled('x'),
    ruley: ruled('y'),
    vline: ruled('x'),
    hline: ruled('y'),
    axisx: scaled('x'),
    axisy: scaled('y'),
    scalex: scaled('x'),
    scaley: scaled('y'),
    xlim: limit('x'),
    ylim: limit('y'),
    scale_x_reverse: scale('x', { reverse: true }),
    scale_y_reverse: scale('y', { reverse: true }),
    scale_x_log10: scale('x', { log: true }),
    scale_y_log10: scale('y', { log: true }),
    labs: (o, name, w) => {
      if (!w || typeof w !== 'object' || Array.isArray(w))
        stop(`${name}: give it the titles, as .${name}({x: "Dose (nM)", y: "Viability (%)", title: "A"}).`);
      for (const k of Object.keys(w))
        if (!['x', 'y', 'title'].includes(k))
          stop(
            `${name} takes x, y and title, not ${quoted(k)}.${['subtitle', 'caption'].includes(k) ? ` Give the ${k} in data, beside the script.` : KEYED.includes(k) ? ` ${NO_KEY_TITLE}` : ''}`
          );
      if (w.x != null) o.x({ title: w.x });
      if (w.y != null) o.y({ title: w.y });
      if (w.title != null) o.title(w.title);
      return o.plot.api;
    },
    // .scale({x: {type: "log"}}) and .axis({y: {label}}) name the axis inside; each axis is read as .x() and .y() read it.
    scale: (o, name, spec) => {
      if (!spec || typeof spec !== 'object' || (spec.x == null && spec.y == null))
        stop(`.${name}() takes each axis by name, as .${name}({x: {type: "log"}}); here that is .x({log: true}).`);
      for (const k of ['x', 'y']) if (spec[k] != null) scaled(k)(o, name, spec[k]);
      return o.plot.api;
    },
    xlog10: scale('x', { log: true }),
    ylog10: scale('y', { log: true }),
    // Another library's color scale for the groups is .colors(): {A: "red"}, or a domain and a range side by side.
    scalecolor: (o, name, v) => {
      const m =
        v && Array.isArray(v.domain) && Array.isArray(v.range)
          ? Object.fromEntries(v.domain.map((d, i) => [d, v.range[i % v.range.length]]))
          : v && typeof v.values === 'object' && !Array.isArray(v.values)
            ? v.values
            : v && typeof v === 'object' && !Array.isArray(v)
              ? v
              : stop(`.${name}() is .colors() here, with each group's color, as .colors({A: "steelblue", B: "orange"}).`);
      return o.colors(m);
    },
    // .layer("line", {...}) is the layer by its name.
    layer: (o, name, type, ...a) => {
      const t = typeof type === 'string' ? (SAME[lower(type)] ?? lower(type)) : null;
      if (!LAYERS.includes(t))
        stop(`.${name}() takes a layer's name, as .${name}("line"), which is .line(); ${quoted(type)} is not one.`);
      return o[t](...a);
    },
    // .legend(false) is plot({legend: false}): every layer that does not say otherwise stays out of the key.
    legend: (o, name, v) => {
      const w = typeof v === 'string' ? lower(v) : v,
        p = o.plot;
      if ([false, 'false', 'none', 'off', 'hide', 'hidden', 'no'].includes(w)) {
        p.base.legend = false;
        for (const l of p.layers) if (l.opt && l.opt.legend === undefined) l.opt.legend = false;
      } else if (!(w === undefined || [true, 'true', 'show', 'on', 'yes'].includes(w)))
        stop(`.${name}(false) hides the key, and .${name}() takes nothing else. ${NO_KEY_TITLE}`);
      return p.api;
    },
  };
  ADAPT.axis = ADAPT.axes = ADAPT.scales = ADAPT.scale;
  ADAPT.xlog = ADAPT.xlog10;
  ADAPT.ylog = ADAPT.ylog10;
  for (const n of ['colorscale', 'scalecolour', 'scale_color_manual', 'scale_colour_manual', 'scale_fill_manual'])
    ADAPT[n] = ADAPT.scalecolor;
  // .color("group") colors by a column, which plot() says; .color("red") is one color for a layer.
  FORMS.color = FORMS.colour = (v) =>
    typeof v === 'string' && !literal(v) ? `plot({color: ${q(v)}})` : `.points({color: ${q(v ?? 'steelblue')}})`;
  // Look-alikes that mean something else: Observable Plot's X forms run along the other axis. The refusal writes ours.
  const NOT_SAME = {
    filter: 'Give the layer its rows, as .points(TABLE.filter((r) => r.group === "A")), or filter in its options, as .points({filter: (r) => r.group === "A"}).',
    facet: 'For one panel for each value, use facet in place of plot, as facet(TABLE, "group", (rows, name) => plot(rows, {x: "x", y: "y"}).points()).',
    rects:
      'For a shaded range across the plot use .band({x: [1, 2], name: "Dose"}); for boxes from data give bars both ends, as .bars({x: ["start", "end"], y: "name"}).',
    marginalx: 'A plot beside the main one goes on a side, as .above(plot({x: "x"}).hist(), {size: 0.25}).',
    marginaly: 'A plot beside the main one goes on a side, as .right(plot({y: "y"}).hist(), {size: 0.25}).',
    barx: 'For bars along x, give x the numbers and y the names: .bars({x: "value", y: "name"}).',
    linex:
      'A line here joins its points in x order; to join them in y order, sort the rows by y and give order: "given", as .line({x: "value", y: "depth", order: "given"}).',
    areax:
      'An area here runs along x and fills from zero up to y, as .area({x: "day", y: "count"}); for an area between two lines give it y and y2.',
    textx: 'Give text both places, as .text({x: "value", y: "name", text: "label"}).',
  };
  NOT_SAME.facet_wrap = NOT_SAME.facet_grid = NOT_SAME.panel = NOT_SAME.panels = NOT_SAME.facet;
  NOT_SAME.xhistogram = NOT_SAME.marginal = NOT_SAME.marginalx;
  NOT_SAME.yhistogram = NOT_SAME.marginaly;
  const HUES = { blue: 0, orange: 1, terracotta: 1, green: 2, purple: 3, rose: 4, pink: 4, brown: 5, gold: 5 };
  // A color word is one the look layer knows (its hues: navy, teal, terracotta...), or one of the short list when it is absent.
  const WORD = (c) => {
    const w = lower(c).replace(/-/g, ' ').trim();
    return LW && (LW.hues[w] != null || LW.css[w.replace(/ /g, '')]) ? w : null;
  };
  // #444 is #444444, as CSS reads it.
  const full = (c) =>
    typeof c === 'string' && /^#[0-9a-f]{3}$/i.test(c) ? '#' + [...c.slice(1)].map((h) => h + h).join('') : c;
  // A figure variable (var(--fig-series-2)) is a color too; its value comes with the look, at drawing time.
  const FIG_VAR = /^\s*var\(\s*--fig-[\w-]+\s*(,.*)?\)\s*$/i;
  const literal = (c) =>
    typeof c === 'string' &&
    (/^#[0-9a-f]{6}$/i.test(full(c)) ||
      Object.hasOwn(HUES, lower(c)) ||
      !!WORD(c) ||
      ['ink', 'black', 'muted', 'gray', 'grey', 'light'].includes(lower(c)) ||
      FIG_VAR.test(c) ||
      (C.colorOf(c) != null && !/^\s*(currentcolor|inherit)\s*$/i.test(c)));
  const SHAPE_WORDS = [
    'circle',
    'square',
    'triangle',
    'diamond',
    'triangle-down',
    'triangle-right',
    'star',
    'plus',
    'cross',
  ];
  // Another library's number format on an axis (",d", ".1f", ".0%"), written as the numbers it asks for; one with no
  // such reading is refused, since read as a unit it would follow every number.
  const NUMBER_FORMAT = /^\$?(,)?(?:\.(\d+))?~?([a-z%])$/i;
  const numberFormat = (k, f) => {
    const [, comma, digits, type] = NUMBER_FORMAT.exec(f),
      n = digits == null ? null : Number(digits),
      sign = (t) => t.replace(/^-/, '−'),
      group = (t) => (comma ? t.replace(/^-?\d+/, (w) => thousands(w)) : t);
    if (type === 'd') return (v) => sign(group(String(Math.round(v))));
    if (type === 'f') return (v) => sign(group(v.toFixed(Math.min(n ?? 6, 12))));
    if (type === '%') return (v) => sign(`${(v * 100).toFixed(Math.min(n ?? 0, 12))}%`);
    stop(
      `${k}: format "${f}" is another library's number format. Give a unit to follow each number, as "%" or " nM", or a function, as (v) => v.toFixed(1).`
    );
  };
  // Dashes: true, a word (dashed, dotted, dashdot, long, solid) or numbers as "6 4".
  const DASHES = {
    dashed: '6 4',
    dotted: '1.5 3.5',
    dashdot: '8 4 2 4',
    long: '12 6',
    solid: '',
    ...(LW?.dashes ?? {}),
  };
  const dashOf = (v, who) => {
    if (v == null || v === false) return undefined;
    if (v === true) return M.ruleDash;
    const w = lower(v).trim(),
      named = DASHES[w] ?? DASHES[LW?.dashWords?.[w]];
    if (named != null) return named || undefined;
    if (/^\d+(\.\d+)?([ ,]+\d+(\.\d+)?)+$/.test(w)) return w.replace(/,/g, ' ');
    stop(`${who}: dash is true, a word (${Object.keys(DASHES).join(', ')}) or numbers as "6 4", not ${quoted(v)}.`);
  };

  // The table the script reads as TABLE: always rows, parsed once. CSV text and columns become rows [{...}]; several tables
  // ({"a": ..., "b": ...}, each CSV text, rows or columns) become TABLE.a, TABLE.b, each rows. So TABLE.map(...) works on any spelling.
  const rowsOf = (v) => {
    if (typeof v === 'string') return csv(v);
    if (Array.isArray(v)) return v;
    if (v && typeof v === 'object') {
      const vals = Object.values(v),
        cols = vals.filter(Array.isArray);
      const several =
        vals.length &&
        vals.every(
          (t) =>
            (typeof t === 'string' && /[\n;]/.test(t)) ||
            (Array.isArray(t) && t.every((r) => r && typeof r === 'object')) ||
            (t && typeof t === 'object' && !Array.isArray(t) && Object.values(t).some(Array.isArray))
        );
      if (
        several &&
        (cols.some((t) => t.some((r) => r && typeof r === 'object')) ||
          vals.some((t) => typeof t === 'string') ||
          vals.some((t) => t && typeof t === 'object' && !Array.isArray(t)))
      )
        return Object.fromEntries(Object.entries(v).map(([k, t]) => [k, rowsOf(t)]));
      if (
        cols.length &&
        new Set(cols.map((c) => c.length)).size === 1 &&
        !cols.some((c) => c.some((r) => r && typeof r === 'object'))
      ) {
        const n = cols[0].length;
        return Array.from({ length: n }, (_, i) =>
          Object.fromEntries(Object.keys(v).map((k) => [k, Array.isArray(v[k]) ? v[k][i] : v[k]]))
        );
      }
    }
    return v;
  };

  // A figure draws 50,000 marks at most: past that the page slows to a stop, and no one reads the marks one by one.
  const MOST_MARKS = 50000;
  const thousands = (n) => String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ',');
  // The whole figure has too many marks, so the refusal names no line of the script, wherever the count passed the cap.
  const tooMany = (n) => {
    const e = new Mistake(
      `The plot would draw ${thousands(n)} marks; it draws ${thousands(MOST_MARKS)} at most. Join rows with of, or bin them with .hist().`
    );
    e.whole = true;
    throw e;
  };
  // The layers that draw one mark for each row with a place.
  const ROW_MARKS = ['points', 'bars', 'text', 'tiles', 'links', 'errors'];
  // How many of rows from..to have a place on x and y, as tidy() reads it, read until more than `room` have one: the
  // count and the row it stopped at. A channel that is a number places every row. A row of numbers is read with no
  // call at all, since Boa takes longer over one call than over the rest of the loop.
  const placedRows = (rows, cols, x, y, from, to, room) => {
    const has = (v) => (typeof v === 'number' ? v - v === 0 : v != null && (typeof v !== 'string' || tidy(v) != null)),
      column = (s) => (cols && typeof s === 'string' && Array.isArray(cols[s]) ? cols[s] : null),
      [cx, cy] = [column(x), column(y)],
      [kx, ky] = [x, y].map((s) => (typeof s === 'string' ? s : null)),
      at = (r, i, c, k) => (c ? c[i] : k === null ? 0 : cols ? cols[k] : k === 'value' ? r : undefined);
    let n = 0,
      i = from;
    if (!cols && kx !== null && ky !== null)
      for (; i < to && n <= room; i++) {
        const r = rows[i];
        if (typeof r === 'object' && r !== null) {
          const u = r[kx],
            v = r[ky];
          if (typeof u === 'number' && typeof v === 'number' ? u - u === 0 && v - v === 0 : has(u) && has(v)) n++;
        } else if (has(at(r, i, null, kx)) && has(at(r, i, null, ky))) n++;
      }
    else
      for (; i < to && n <= room; i++) {
        const r = rows[i],
          own = !cols && typeof r === 'object' && r !== null,
          u = own && kx !== null ? r[kx] : at(r, i, cx, kx);
        if (has(u) && has(own && ky !== null ? r[ky] : at(r, i, cy, ky))) n++;
      }
    return [n, i];
  };

  // One script's plots. `input` is the figure's data, the table every plot starts from.
  const read = (given0) => {
    const input = rowsOf(given0);
    const made = [],
      placed = new Set(),
      known = new Map(),
      notes = new Map();
    const note = (text) => notes.set(text, true);
    const isTable = (v) =>
      Array.isArray(v) ||
      (typeof v === 'string' && /[\n;]/.test(v)) ||
      (!!v &&
        typeof v === 'object' &&
        Object.values(v).some(Array.isArray) &&
        !Object.keys(v).every((k) => OPTION_WORDS.has(k)));
    const table = (given, who) => {
      if (known.has(given)) return known.get(given);
      let rows;
      if (typeof given === 'string') rows = csv(given);
      else if (Array.isArray(given))
        rows = given.map((r) => (r && typeof r === 'object' && !Array.isArray(r) ? r : { value: r }));
      else if (given && typeof given === 'object') {
        const keys = Object.keys(given),
          cols = keys.filter((k) => Array.isArray(given[k])),
          n = new Map(cols.map((k) => [k, given[k].length]));
        if (!cols.length) stop(`${who}: this is not a table. Give rows [{...}], columns {name: [...]} or CSV text.`);
        // One table under one name ({rows: [...]}) is that table: there is no other to choose.
        const one = keys.length === 1 && given[keys[0]];
        if (one?.length && one.every((r) => r && typeof r === 'object' && !Array.isArray(r))) {
          const t = table(one, who);
          known.set(given, t);
          return t;
        }
        if (cols.some((k) => given[k].some((v) => v && typeof v === 'object')))
          stop(`${who}: TABLE holds several tables (${listed(keys)}). Name one: plot(TABLE.${cols[0]}, {...}).`);
        if (new Set(n.values()).size > 1)
          stop(`${who}: the columns differ in length: ${listed([...n].map(([k, v]) => `${k} ${v}`))}.`);
        rows = Array.from({ length: n.get(cols[0]) }, (_, i) =>
          Object.fromEntries(keys.map((k) => [k, Array.isArray(given[k]) ? given[k][i] : given[k]]))
        );
      } else stop(`${who}: there is no table. Pass one first, or send it as "table".`);
      const names = [...new Set(rows.flatMap((r) => Object.keys(r)))],
        t = { rows, names };
      if (!rows.length) note(`${who}: the table is empty.`);
      known.set(given, t);
      return t;
    };
    const channel = (spec, t, who, key, strict) => {
      if (spec == null || spec === false) return null;
      if (key === 'color') spec = full(spec);
      if (typeof spec === 'function') return { get: (r, i) => spec(r, i, t.rows) };
      if (typeof spec === 'string' && t?.names.includes(spec)) return { get: (r) => r[spec], col: spec };
      if (typeof spec === 'string' && t) {
        const meant = near(spec, t.names);
        if (strict || (meant && !literal(spec) && key !== 'text' && key !== 'name'))
          stop(`${who}: no column "${spec}" for ${key}.${meant ? ` Did you mean "${meant}"?` : ''} ${columnsOf(t)}`);
      }
      return { get: () => spec, fixed: spec };
    };

    // A layer with a mark for each row is counted from its rows before they are read, so a table far past the cap
    // is refused in the time it takes to count it. Counted after its marks were made, 400,000 points ran out of time
    // first. A row with no x or no y has no place and is not counted, as the count after the drawing leaves it out.
    let rowMarks = 0;
    const countRows = (p, type, opt, given) => {
      if (!ROW_MARKS.includes(type) || opt.of != null || (type === 'errors' && typeof opt.by === 'string')) return;
      const [x, y] = ['x', 'y'].map((k) => (opt[k] !== undefined ? opt[k] : p.base[k]));
      // A function or a span may leave a row with no place, which only the drawing finds out.
      const unsure = (s) => s == null || typeof s === 'function' || Array.isArray(s);
      if (unsure(x) || unsure(y) || opt.x2 !== undefined || opt.y2 !== undefined) return;
      const cols = Array.isArray(given) || !given || typeof given !== 'object' ? null : given,
        rows = cols ? Object.values(cols).find(Array.isArray) : given;
      if (!Array.isArray(rows)) return;
      // At most a million rows a call: Boa counts every turn of a loop against one limit for each call.
      let from = 0;
      while (from < rows.length && rowMarks <= MOST_MARKS) {
        const [n, end] = placedRows(rows, cols, x, y, from, Math.min(rows.length, from + 1e6), MOST_MARKS - rowMarks);
        rowMarks += n;
        from = end;
      }
      // Once the figure is past the cap, the rows not yet read count as they stand: reading each one took longer than
      // the time a figure has, and it changes the number said, never whether the plot is refused.
      if (rowMarks > MOST_MARKS) tooMany(rowMarks + rows.length - from);
    };

    const layer = (p, type, args) => {
      const who = type,
        fn = typeof args[0] === 'function' ? args.shift() : null,
        own = args.length && isTable(args[0]) ? args.shift() : undefined;
      const opt = words(type, args[0]);
      let given = fn ? null : (own ?? p.given);
      // plot({legend: false}) keeps every layer's groups out of the key, unless a layer says otherwise.
      if (opt.legend === undefined && p.base.legend === false) opt.legend = false;
      // A group or hover given to plot() is its layers' own.
      for (const k of ['series', 'hover'])
        if (opt[k] === undefined && p.base[k] !== undefined && TAKES[type].includes(k)) opt[k] = p.base[k];
      if (opt[FILTER] && !fn) {
        const f = opt[FILTER],
          t0 = table(given, who);
        if (typeof f !== 'function')
          for (const c of Object.keys(f)) if (!t0.names.includes(c)) stop(`${who}: filter: no column "${c}". ${columnsOf(t0)}`);
        const keep =
          typeof f === 'function'
            ? f
            : (r) => Object.entries(f).every(([c, want]) => (Array.isArray(want) ? want.includes(r[c]) : r[c] === want));
        given = t0.rows.filter((r, i) => keep(r, i));
        if (!given.length) note(`${who}: filter kept no rows, so it draws nothing.`);
      }
      if (!fn) countRows(p, type, opt, given);
      const t = fn ? null : table(given, who),
        l = { type, p, t, fn, opt, as: opt.as, from: own === undefined ? 'plot' : 'own', orient: opt[ORIENT] };
      for (const k of ['x', 'y']) {
        const inherited = opt[k] === undefined,
          spec0 = inherited ? p.base[k] : opt[k],
          spec = opt[k + '2'] !== undefined && !Array.isArray(spec0) ? [spec0, opt[k + '2']] : spec0;
        if (fn) {
          l[k] = null;
          continue;
        }
        if (Array.isArray(spec))
          l[k] = {
            ends: spec.map((s) => channel(s, t, who, k, true)),
            col: spec.every((s) => typeof s === 'string') ? null : undefined,
          };
        else
          l[k] =
            inherited &&
            typeof spec === 'string' &&
            !t.names.includes(spec) &&
            ['hist', 'density', 'points', 'bars'].includes(type) &&
            own !== undefined
              ? null
              : channel(spec, t, who, k, true);
      }
      for (const k of ['color', 'shape', 'name']) {
        const inherited = opt[k] === undefined,
          spec = inherited ? p.base[k] : opt[k];
        if (k === 'shape' && type !== 'points') continue;
        // A color, shape or name the layer takes from its plot is a column of the plot's table. A rule or a function has no
        // rows to read it from, so it takes only a color word ("gray") that way, never a column's name as a group.
        l[k] =
          spec == null
            ? null
            : inherited && typeof spec === 'string' && !literal(spec) && (fn || (t && !t.names.includes(spec)))
              ? null
              : fn
                ? { get: () => spec, fixed: spec }
                : channel(spec, t, who, k);
      }
      // A point's size is its width in pixels; a number past 40 is another library's area (matplotlib's s) and would
      // cover the points around it.
      if (type === 'points' && typeof opt.size === 'number' && !(opt.size > 0 && opt.size <= 40))
        stop(`points: size is a point's width in pixels, above 0 and at most 40, as 8; it is ${opt.size}.`);
      for (const k of ['size', 'text', 'label', 'height', 'dash', 'arrow', 'by', 'hover', 'series'])
        if (opt[k] !== undefined)
          l[k] =
            k === 'arrow' && typeof opt[k] === 'string' && !t?.names.includes(opt[k])
              ? { get: () => opt[k], fixed: opt[k] }
              : k === 'label' && typeof opt[k] !== 'string'
                ? { rule: opt[k] }
                : typeof opt[k] === 'boolean' || typeof opt[k] === 'number'
                  ? { get: () => opt[k], fixed: opt[k] }
                  : channel(opt[k], t, who, k);
      // A dash is one for the whole layer. A column or a function would give each row its own, which is never drawn.
      if (l.dash && l.dash.fixed === undefined) {
        const k = opt[DASH_WORD] ?? 'dash',
          col = l.dash.col,
          one = col != null && quoted(t?.rows.find((r) => r[col] != null)?.[col] ?? 'A'),
          is = (op) => `TABLE.filter((r) => r[${quoted(col)}] ${op} ${one})`;
        stop(
          col != null
            ? `${who}: ${k} ${quoted(col)} names a column, but a dash here is one for the whole layer. Draw each group as its own layer instead, as .${who}(${is('===')}, {${k}: "dashed"}).${who}(${is('!==')}).`
            : `${who}: ${k} is one dash for the whole layer, not a function. Give it a word, as ${k}: "dashed".`
        );
      }
      if (!fn && !['hist', 'density'].includes(type) && !(type === 'bars' && opt.of === 'count'))
        for (const k of ['x', 'y'])
          if (!l[k] && !(type === 'box'))
            stop(`${who}: ${k} is missing. Say which column, as ${k}: "${t.names[0] ?? 'column'}". ${columnsOf(t)}`);
      if (type === 'line' && (l.x?.ends || l.y?.ends)) {
        l.type = 'links';
        l.seg = true;
      }
      p.layers.push(l);
      return p.api;
    };

    const plot = (...args) => {
      // A layer's name first, as plot("points", {x, y}), is the plot and then that layer.
      if (typeof args[0] === 'string' && !isTable(args[0])) {
        const n = lower(args[0]).replace(/^(geom_|mark_)/, ''),
          t = SAME[n] ?? n,
          o = args[1] && typeof args[1] === 'object' ? args[1] : {},
          written = `{${Object.entries(o)
            .map(([k, v]) => `${k}: ${quoted(v)}`)
            .join(', ')}}`;
        stop(
          LAYERS.includes(t)
            ? `plot takes the options first and the layers after, as plot(${written}).${t}().`
            : `plot takes a table, then options, as plot(TABLE, {x: "x", y: "y"}); ${quoted(args[0])} is neither.`
        );
      }
      const given = args.length && isTable(args[0]) ? args.shift() : input,
        base = words('plot', args[0]);
      const p = {
        base,
        given,
        layers: [],
        sides: [],
        insets: [],
        axis: { x: {}, y: {} },
        tones: {},
        shapes: {},
        notes,
      };
      const add = Object.fromEntries(
        [
          'points',
          'line',
          'area',
          'bars',
          'errors',
          'box',
          'density',
          'hist',
          'tiles',
          'text',
          'links',
          'fit',
          'ellipse',
        ].map((type) => [type, (...a) => layer(p, type, a)])
      );
      const side =
        (where) =>
        (q, { size } = {}) => {
          const s = q?.plot ?? stop(`${where}: give it a plot, as .${where}(plot({...}).bars()).`);
          placed.add(s);
          p.sides.push({ p: s, where, size });
          s.sideOf = p;
          return p.api;
        };
      const axis = (k) => (spec) => {
        const w = words('axis', typeof spec === 'string' ? { title: spec } : Array.isArray(spec) ? { names: spec } : spec);
        if (typeof w.format === 'string' && /[$,.~]/.test(w.format) && NUMBER_FORMAT.test(w.format))
          w.format = numberFormat(k, w.format);
        Object.assign(p.axis[k], w);
        return p.api;
      };
      // A rule or band at a column's name is at that column's values: one rule for each value, one band for each row of
      // two columns, read from its own table or the plot's. `name` may be a column too. Anything else is one mark, and
      // where it stands decides later whether its words fit its axis.
      const at = (row, e, t) => (typeof e === 'string' && t.names.includes(e) ? tidy(row[e]) : e);
      const across = (who, own, w, ends, read) => {
        const worded = ends.some((e) => typeof e === 'string'),
          given = own ?? p.given;
        let t = null;
        // The plot's own table is read only when it has rows; one that is not a table leaves the words as they are.
        if (worded && (own !== undefined || (Array.isArray(given) ? given.length > 0 : isTable(given))))
          try {
            t = table(given, who);
          } catch (e) {
            if (own !== undefined || !(e instanceof Mistake)) throw e;
          }
        const cols = t ? ends.filter((e) => typeof e === 'string' && t.names.includes(e)) : [];
        if (own !== undefined && !cols.length)
          stop(
            `${who}: its table has no column ${listed(ends.filter((e) => typeof e === 'string').map((e) => `"${e}"`))}. ${columnsOf(t)}`
          );
        if (!cols.length) return [{ at: ends, name: w.name }];
        const nameOf = (row) => (typeof w.name === 'string' && t.names.includes(w.name) ? row[w.name] : w.name),
          seen = new Set(),
          out = [];
        for (const row of t.rows) {
          const v = read(row, t);
          if (v.some((u) => u == null || u === '')) continue;
          const id = JSON.stringify(v);
          if (seen.has(id)) continue;
          seen.add(id);
          out.push({ at: v, name: nameOf(row) ?? undefined });
        }
        if (!out.length) stop(`${who}: ${listed(cols.map((c) => `"${c}"`))} ${cols.length === 1 ? 'has' : 'have'} no values.`);
        return out;
      };
      p.api = {
        plot: p,
        ...add,
        x: axis('x'),
        y: axis('y'),
        rule: (...args) => {
          const own = args.length > 1 && isTable(args[0]) ? args.shift() : undefined,
            w = words('rule', args[0]);
          if (w.slope != null || w.intercept != null) {
            const b = Number(w.slope ?? 0),
              a = Number(w.intercept ?? 0);
            if (w.x != null || w.y != null || !Number.isFinite(a) || !Number.isFinite(b))
              stop('rule: give it x, or y, or slope and intercept as numbers, as .rule({slope: 1, intercept: 0}).');
            layer(p, 'line', [
              (u) => a + b * u,
              {
                ...(w.color != null && { color: w.color }),
                dash: w.dash ?? true,
                ...(w.name != null && { name: w.name }),
                ...(w.as != null && { as: w.as }),
              },
            ]);
            Object.assign(p.layers.at(-1), { across: true, ruled: true });
            return p.api;
          }
          if ((w.x == null) === (w.y == null))
            stop('rule: give it x, or y, or slope and intercept, as .rule({y: 0.05, name: "P = 0.05"}).');
          const k = w.x != null ? 'x' : 'y';
          for (const one of across('rule', own, w, [w[k]], (r, t) => [at(r, w[k], t)])) {
            const [v] = one.at;
            p.layers.push({ type: 'rule', p, ...w, [k]: v, name: one.name, as: w.as });
          }
          return p.api;
        },
        band: (...args) => {
          // Rows of ranges alone, as .band([{start: 1, end: 2, label: "Dose"}]), are its own table with their columns.
          const first = Array.isArray(args[0]) && args[0][0] && typeof args[0][0] === 'object' ? args[0][0] : null;
          if (args.length === 1 && first) {
            const k = Object.keys(first),
              pair = SPANS.find(([a, b]) => k.includes(a) && k.includes(b)),
              name = ['name', 'label', 'text'].find((n) => k.includes(n));
            if (!pair)
              stop(
                `band: give its rows a start and an end, as .band(rows, {x: ["start", "end"], name: "label"}); these rows have ${listed(k.map((c) => `"${c}"`))}.`
              );
            args = [args[0], { [pair[2]]: [pair[0], pair[1]], ...(name && { name }) }];
          }
          const own = args.length > 1 && isTable(args[0]) ? args.shift() : undefined,
            w = words('band', spans(args[0])),
            k = w.x != null ? 'x' : 'y',
            r = w[k];
          if (!Array.isArray(r) || r.length !== 2) stop('band: give it a range, as .band({x: [2, 5], name: "IC50"}).');
          for (const one of across('band', own, w, r, (row, t) => r.map((e) => at(row, e, t))))
            p.layers.push({ type: 'band', p, ...w, [k]: one.at, name: one.name });
          return p.api;
        },
        bracket: (a, b, text) => {
          if (text == null)
            stop('bracket: say the two names and the text or P value, as .bracket("Control", "Treated", 0.003).');
          p.layers.push({
            type: 'bracket',
            p,
            a: [a].flat(),
            b: [b].flat(),
            text: typeof text === 'number' ? stars(text) : String(text),
            pv: typeof text === 'number' ? text : null,
          });
          return p.api;
        },
        draw: (fn) => {
          p.layers.push({ type: 'draw', p, fn });
          return p.api;
        },
        above: side('above'),
        below: side('below'),
        left: side('left'),
        right: side('right'),
        inset: (q, o = {}) => {
          const s = q?.plot ?? stop('inset: give it a plot.');
          placed.add(s);
          s.insetOf = p;
          p.insets.push({ p: s, ...o });
          return p.api;
        },
        zoom: ({ x, y }, o = {}) => {
          p.insets.push({ zoom: { x, y }, ...o });
          return p.api;
        },
        title: (t) => {
          p.title = t;
          return p.api;
        },
        colors: (o) => {
          if (o && !Array.isArray(o) && 'log' in o) {
            const { log, ...rest } = o;
            p.colorLog = !!log;
            o = rest;
          }
          Object.assign(p.tones, Array.isArray(o) ? Object.fromEntries(o.map((n) => [n, null])) : o);
          return p.api;
        },
        shapes: (o) => {
          Object.assign(p.shapes, o);
          return p.api;
        },
      };
      // A method by another library's name is taken as ours, or answered with the one meant: geom_point is .points().
      const raw = p.api;
      p.api = new Proxy(raw, {
        get: (o, k) => {
          if (typeof k !== 'string' || k in o || k === 'then' || k === 'toJSON') return o[k];
          const bare0 = k.replace(/^(geom_|stat_|mark_|add_)/, '').toLowerCase();
          if (ADAPT[bare0]) return (...a) => ADAPT[bare0](o, k, ...a);
          if (NOT_SAME[bare0]) stop(`plot has no .${k}(). ${NOT_SAME[bare0]}`);
          const to =
            SAME[bare0] ??
            SAME[bare0.replace(/(plot|chart|graph)s?$/, '')] ??
            (bare0.replace(/(plot|chart|graph)s?$/, '') in o ? bare0.replace(/(plot|chart|graph)s?$/, '') : null);
          if (to && to in o) return o[to];
          const all = `Its layers are ${Object.keys(add)
              .map((n) => '.' + n)
              .join(', ')}. ${EVERY}`,
            form = FORMS[lower(k)];
          // Another library's way to title, limit or log an axis: the refusal comes when it is called, and says ours
          // with the call's own words.
          if (form) return (...a) => stop(`plot has no .${k}(). Did you mean ${form(...a)}? ${all}`);
          const meant = near(
            k,
            Object.keys(o).filter((n) => n !== 'plot')
          );
          stop(`plot has no .${k}().${meant ? ` Did you mean .${meant}()?` : ''} ${all}`);
        },
      });
      made.push(p);
      return p.api;
    };
    const group =
      (dir) =>
      (...kids) => {
        const o = kids.length && !kids.at(-1)?.plot && !kids.at(-1)?.dir ? kids.pop() : {},
          node = { dir, kids: kids.flat().map((k) => k?.plot ?? (k?.dir ? k : stop(`${dir}: give it plots.`))), ...o };
        // The figure's title is data's; a panel's is its plot's.
        node.title ??= (t) =>
          stop(
            `${dir === 'row' ? 'row' : 'column'}() takes no .title(). The figure's title goes in data beside the script, as "title": ${quoted(t)}; a panel's goes on its plot, as plot({...}).points().title("A").`
          );
        node.kids.forEach((k) => placed.add(k));
        made.push(node);
        return node;
      };
    const facet = (...args) => {
      const draw = args.pop(),
        by = args.pop(),
        given = args[0] ?? input,
        t = table(given, 'facet');
      if (!t.names.includes(by)) stop(`facet: no column "${by}". ${columnsOf(t)}`);
      const node = group('row')(
        ...[...new Set(t.rows.map((r) => r[by]))].map((n) =>
          draw(
            t.rows.filter((r) => r[by] === n),
            n
          ).title(String(n))
        )
      );
      node.letters = false;
      return node;
    };
    const api = {
      plot,
      row: group('row'),
      column: group('column'),
      facet,
      stats: {
        mean,
        sd,
        median,
        quantile,
        sem: (v) => sd(v) / Math.sqrt(v.length),
        ci: (v) => SPREAD.ci(v).slice(1, 3),
        stars,
      },
    };
    // What the script made and did not put inside another: one figure. `order` is the groups as every run of a control
    // met them, so a run at a moved control keeps each group's color and place.
    const done = (order) => {
      const top = made.filter((n) => !placed.has(n));
      if (!top.length) stop('The script made no plot. Start with plot({x: "column", y: "column"}).points().');
      const root = top.length === 1 ? top[0] : { dir: 'row', kids: top };
      return settle(root, notes, known, order);
    };
    return { api, done, notes, known, TABLE: input };
  };

  // ── One time for a figure, whatever its width: kinds of axes, statistics, groups, domains ─────────────────────────
  const leaves = (n) => (n.dir ? n.kids.flatMap(leaves) : [n]);
  const settle = (root, notes, known, order) => {
    const note = (text) => notes.set(text, true),
      mains = leaves(root),
      all = mains.flatMap((p) => [p, ...p.sides.map((s) => s.p), ...p.insets.filter((i) => i.p).map((i) => i.p)]);
    const fig = { root, mains, all, notes, known, groups: [], shapes: [], heat: new Map(), types: {} };
    for (const p of all) if (!p.layers.length) note('A plot has no layer, so it is empty. Add one, as .points().');
    const family = (p, k) => {
      const main = p.sideOf ?? p,
        shared = (s) => (k === 'x') === (s.where === 'above' || s.where === 'below');
      return p.sideOf
        ? shared(main.sides.find((s) => s.p === p))
          ? [main, ...main.sides.filter(shared).map((s) => s.p)]
          : [p]
        : [main, ...main.sides.filter(shared).map((s) => s.p)];
    };

    // 1. Each layer's values, tidied; what cannot be placed is left out and said.
    for (const p of all)
      for (const l of p.layers) {
        if (!l.t) continue;
        // shape: "triangle" on its own is every point's shape, not a group of one in the key.
        if (typeof l.shape?.fixed === 'string' && SHAPE_WORDS.includes(l.shape.fixed)) {
          l.form = l.shape.fixed;
          l.shape = null;
        }
        const at = (ch, r, i) => (ch ? tidy(ch.get(r, i)) : undefined);
        l.items = l.t.rows.map((row, i) => ({
          row,
          i,
          x: l.x?.ends ? l.x.ends.map((e) => at(e, row, i)) : at(l.x, row, i),
          y: l.y?.ends ? l.y.ends.map((e) => at(e, row, i)) : at(l.y, row, i),
          g:
            l.color && !(typeof l.color.fixed === 'string' && literal(l.color.fixed)) ? at(l.color, row, i) : undefined,
          sh: at(l.shape, row, i),
          name: at(l.name, row, i),
          ser: at(l.series, row, i),
          size: at(l.size, row, i),
          by: typeof l.by?.fixed === 'string' ? undefined : at(l.by, row, i),
          high: at(l.height, row, i),
        }));
        l.lit = typeof l.color?.fixed === 'string' && literal(l.color.fixed) ? l.color.fixed : null;
        // A color written with its transparency (#3b6fb680, rgba(...)) gives the layer that opacity, unless it says its own.
        const clear = l.lit ? C.alphaOf(l.lit) : 1;
        if (clear < 1 && TAKES[l.type]?.includes('opacity') && l.opt.opacity == null) l.opt.opacity = Math.round(clear * 100) / 100;
      }
    for (const p of all)
      for (const l of p.layers)
        if (l.fn && l.color) {
          l.lit = literal(l.color.fixed) ? l.color.fixed : null;
          l.g = l.lit ? undefined : String(l.color.fixed);
        }
    // An ellipse is one closed curve per color group: the normal ellipse that holds `level` of its points (ggplot2's stat_ellipse, type "norm").
    for (const p of all)
      for (const l of p.layers)
        if (l.type === 'ellipse' && l.items) {
          const level = l.opt.level ?? 0.95;
          if (!(level > 0 && level < 1))
            stop(`ellipse: level is a share between 0 and 1, as 0.95, not ${JSON.stringify(l.opt.level)}.`);
          const r = Math.sqrt(-2 * Math.log(1 - level)),
            by = new Map();
          for (const it of l.items)
            if (typeof it.x === 'number' && typeof it.y === 'number')
              (by.get(it.g) ?? by.set(it.g, []).get(it.g)).push(it);
          l.items = [...by].flatMap(([g, v]) => {
            if (v.length < 3) {
              note(
                `ellipse: ${g != null ? `"${g}" has` : 'it has'} ${count(v.length, 'point')}, and an ellipse needs three.`
              );
              return [];
            }
            const mx = mean(v.map((q) => q.x)),
              my = mean(v.map((q) => q.y)),
              n1 = v.length - 1,
              a = v.reduce((t, q) => t + (q.x - mx) ** 2, 0) / n1,
              c = v.reduce((t, q) => t + (q.y - my) ** 2, 0) / n1,
              b = v.reduce((t, q) => t + (q.x - mx) * (q.y - my), 0) / n1;
            const h = Math.sqrt(((a - c) / 2) ** 2 + b * b),
              l1 = (a + c) / 2 + h,
              l2 = Math.max(0, (a + c) / 2 - h),
              t = 0.5 * Math.atan2(2 * b, a - c);
            const ring = Array.from({ length: 73 }, (_, i) => {
              const u = (i / 72) * 2 * Math.PI,
                p1 = r * Math.sqrt(l1) * Math.cos(u),
                p2 = r * Math.sqrt(l2) * Math.sin(u);
              return [mx + p1 * Math.cos(t) - p2 * Math.sin(t), my + p1 * Math.sin(t) + p2 * Math.cos(t)];
            });
            return [{ ...v[0], x: ring.map((q) => q[0]), y: ring.map((q) => q[1]), ring, n: v.length }];
          });
        }

    // 2. What each axis is: names, numbers, dates. The plots beside a plot share its axis.
    const CROSS = ['bars', 'box', 'density', 'tiles'];
    for (const p of all) p.ax ??= {};
    for (const p of all)
      for (const k of ['x', 'y']) {
        if (p.ax[k]) continue;
        // The main plot's own words win. A plot beside it adds what the main leaves unsaid, but never hides the
        // shared axis: a side plot's own ticks are left out anyway, and its hide must not take the main's names.
        const own = family(p, k),
          spec = Object.assign(
            {},
            ...own.slice(1).map(({ axis: { [k]: { hide, ...rest } = {} } }) => rest),
            own[0].axis[k]
          ),
          vals = [];
        let title = spec.title,
          col;
        const placesAt = []; // the values of a layer given only numbers; on an axis of words they are places
        const ruled = []; // the words a rule or band is at: a place on an axis of names, nothing on numbers
        let why; // the first layer whose words make this an axis of names
        const worded = (v) => typeof v === 'string' && !DATE.test(v);
        for (const q of own)
          for (const l of q.layers) {
            const lv = (l.items ?? []).flatMap((it) => [it[k]].flat()).filter((v) => v != null);
            if (lv.length && lv.every((v) => typeof v === 'number')) placesAt.push(...lv);
            else {
              vals.push(...lv);
              if (!why && lv.some(worded)) why = `${l.type}'s ${k}`;
            }
            if (l.type === 'rule' || l.type === 'band')
              for (const v of [l[k]].flat())
                if (v != null) {
                  const u = tidy(v);
                  if (typeof u === 'number') placesAt.push(u);
                  else if (worded(u)) ruled.push({ l, u });
                  else if (u != null) vals.push(u);
                }
            if (q === own[0] || col === undefined) col ??= l[k]?.col ?? (l[k]?.ends ? undefined : col);
          }
        if (col === undefined && typeof own[0].base[k] === 'string') col = own[0].base[k];
        // A rule at words on an axis the other layers give numbers or dates is a mistake: it would make the axis one of
        // names and move every number off its place. A column's name was read as its values when the rule was made, and
        // the refusal quotes the rule's own words, since it comes after the script has run.
        if (ruled.length && !spec.names && !vals.some(worded) && (vals.length || placesAt.length)) {
          const { l, u } = ruled[0],
            dates = vals.some((v) => typeof v === 'string'),
            called = JSON.stringify(u.charAt(0).toUpperCase() + u.slice(1, 40)),
            on = `text on a ${dates ? 'date' : 'number'} axis`;
          stop(
            l.type === 'band'
              ? `band: ${k} holds ${JSON.stringify(u)}, ${on}. Give two ${dates ? 'dates' : 'numbers'}, as .band({${k}: ${dates ? '["2024-03-01", "2024-04-01"]' : '[2, 5]'}, name: ${called}}), or two columns of ${dates ? 'dates' : 'numbers'}.`
              : `rule: ${k} is ${JSON.stringify(u)}, ${on}. Give ${dates ? 'a date' : 'a number'}, as .rule({${k}: ${dates ? '"2024-03-01"' : '0.24'}, name: ${called}}), or a column of ${dates ? 'dates' : 'numbers'}.`
          );
        }
        // A rule or band at a word the other layers' names do not hold stays off the axis, where it would make an empty
        // place of its own, and the drawing says so.
        const theirs = new Set([...(spec.names ?? []), ...vals.filter(worded)].map(named));
        for (const { l, u } of ruled) {
          if (theirs.size && !theirs.has(named(u))) continue;
          vals.push(u);
          why ??= `${l.type}'s ${k}`;
        }
        const text = vals.filter((v) => typeof v === 'string'),
          dated = text.length && text.every((v) => DATE.test(v)),
          other = k === 'x' ? 'y' : 'x';
        const wordy = (text.length > 0 && !dated) || !!spec.names?.some((n) => !Number.isFinite(Number(n)));
        if (!wordy) vals.push(...placesAt);
        let kind = spec.names || (text.length && !dated) ? 'names' : dated ? 'date' : 'number';
        // Bars, boxes and clouds over a few numbers stand on them as on names ("0", "10", "100 nM"). Bars whose y is
        // names lie across them, so their x is the numbers they measure.
        const seats = [...new Set(vals.filter((v) => typeof v === 'number'))];
        const across = (q, l) =>
          !!own[0].axis[other].names ||
          (l.items ?? []).some((it) => [it[other]].flat().some((v) => typeof v === 'string' && !DATE.test(v)));
        const stands = own.some((q) =>
          q.layers.some(
            (l) =>
              ['bars', 'box', 'density'].includes(l.type) &&
              !l[k]?.ends &&
              l[k] &&
              l[other] &&
              k === 'x' &&
              !l[other].ends &&
              !across(q, l)
          )
        );
        if (kind === 'number' && !spec.log && stands && seats.length <= 30) kind = 'names';
        const ax = { k, kind, spec, col, log: !!spec.log && kind === 'number', places: wordy };
        if (kind === 'names' && !spec.names) ax.why = why;
        if (kind === 'names') {
          const given = spec.names?.map(String),
            seen =
              text.length || given
                ? [...new Set(vals.map(named))]
                : seats.sort((a, b) => a - b).map(named);
          ax.names = given ?? seen;
          if (given) {
            const lost = seen.filter((n) => !given.includes(n));
            if (lost.length)
              note(`${k} names leave out ${listed(lost)}, so ${lost.length === 1 ? 'it is' : 'they are'} not drawn.`);
          }
          ax.nth = new Map(ax.names.map((n, i) => [n, i]));
          ax.to = (v) =>
            v == null
              ? NaN
              : typeof v === 'number' && !ax.nth.has(named(v))
                ? ax.places
                  ? v
                  : NaN
                : (ax.nth.get(named(v)) ?? NaN);
          ax.title = title || undefined;
        } else {
          const day = (v) => (typeof v === 'string' ? Date.parse(v.length === 7 ? v + '-01' : v) / 864e5 : v);
          ax.to =
            kind === 'date'
              ? day
              : ax.log
                ? (v) => (v > 0 ? Math.log10(v) : NaN)
                : (v) => (typeof v === 'number' ? v : NaN);
          ax.back =
            kind === 'date'
              ? (d) => new Date(d * 864e5).toISOString().slice(0, 10)
              : ax.log
                ? (d) => 10 ** d
                : (d) => d;
          ax.title = title === undefined ? (col ?? undefined) : title || undefined;
        }
        ax.unit = kind === 'names' ? '' : unitOf(ax.title ?? col);
        for (const q of own) {
          q.ax ??= {};
          q.ax[k] = ax;
        }
      }

    // Panels that plot different columns on one axis each say which: a names axis, untitled on its own, takes its
    // column as its title, so panel B's x is not read as panel A's.
    for (const k of ['x', 'y']) {
      const cols = new Set(mains.map((p) => p.ax[k].col).filter((c) => typeof c === 'string'));
      if (cols.size > 1)
        for (const p of mains) {
          const ax = p.ax[k];
          if (ax.kind === 'names' && ax.title === undefined && ax.spec.title === undefined && typeof ax.col === 'string')
            ax.title = ax.col;
        }
    }
    // A function and an area need numbers to be drawn over: on an axis of names they have no place, and the refusal says
    // what made the axis one of names.
    for (const p of all)
      for (const l of p.layers) {
        const k = l.fn && l.type !== 'draw' && !l.across ? 'x' : l.type === 'area' && !l.series ? 'y' : null,
          ax = k && p.ax[k];
        if (!ax || ax.kind !== 'names') continue;
        const of = `${k} is an axis of names (${listed(ax.names, 3)})${ax.why ? ` because ${ax.why} is text` : ''}`;
        stop(
          l.fn
            ? `${l.type}: a function is drawn over numbers, and ${of}. Give ${ax.why ? 'that layer' : 'x'} numbers, or draw the line from rows.`
            : `area: an area fills up from numbers, and ${of}. Give y numbers, or draw each shape over names with .density().`
        );
      }

    // 3. Groups and shapes, in the order they are met; a plot's own colors() order comes first.
    const groupOf = (v) => (v == null ? undefined : named(v));
    for (const p of mains.concat(all))
      for (const n of Object.keys(p.tones))
        if (!['low', 'high', 'negative', 'positive', 'zero'].includes(n) && !fig.groups.includes(n)) fig.groups.push(n);
    for (const p of all)
      for (const l of p.layers) {
        if (l.fn && l.g !== undefined && !fig.groups.includes(l.g)) fig.groups.push(l.g);
        if (!l.items) continue;
        const nums = l.items.filter((it) => it.g != null),
          warm = l.color && l.color.fixed === undefined && nums.length && nums.every((it) => typeof it.g === 'number');
        if (warm) {
          const key = l.color.col ?? 'value',
            h = fig.heat.get(key) ?? { title: key, lo: Infinity, hi: -Infinity };
          fig.heat.set(key, h);
          l.heat = h;
          // A color scale is drawn unless every layer it colors keeps out of the key.
          if (l.opt?.legend !== false) h.keyed = true;
          if (p.colorLog) h.log = true;
          for (const it of nums) {
            h.lo = Math.min(h.lo, it.g);
            h.hi = Math.max(h.hi, it.g);
            it.warm = it.g;
            it.g = undefined;
          }
        } else
          for (const it of l.items) {
            it.g = groupOf(it.g);
            if (it.g !== undefined && !fig.groups.includes(it.g)) fig.groups.push(it.g);
          }
        for (const it of l.items) {
          it.sh = groupOf(it.sh);
          if (it.sh !== undefined && !fig.shapes.includes(it.sh)) fig.shapes.push(it.sh);
        }
      }
    // At a moved control the groups keep the order every run met them in, so a name keeps its color, its place in a stack
    // and in the key while the rows reorder (a bar race sorts each frame). A group no run met before comes last.
    if (order) {
      const at = (g) => (order.includes(g) ? order.indexOf(g) : order.length);
      fig.groups.sort((a, b) => at(a) - at(b));
      fig.order = order;
    }
    for (const h of fig.heat.values()) {
      if (h.log && !(h.lo > 0)) {
        h.log = false;
        note(`colors: log takes numbers above 0, and ${h.title} has ${sayAll(h.lo)}; it is drawn without log.`);
      }
      if (!h.log && h.lo > 0 && h.hi / h.lo >= 1000)
        note(
          `color: ${h.title} runs from ${sayAll(h.lo)} to ${sayAll(h.hi)}, so most marks share one shade. .colors({log: true}) spreads them.`
        );
    }

    // 4. Statistics, stacks and what each layer puts on the value axis.
    for (const p of all) {
      const { x: X, y: Y } = p.ax,
        flat = X.kind !== 'names' && Y.kind === 'names'; // flat: the bars lie on their side
      p.flat = flat;
      p.cat = X.kind === 'names' ? 'x' : Y.kind === 'names' ? 'y' : null;
      // orientation is read against the axis of names: vertical bars stand on names along x.
      for (const l of p.layers)
        if (l.orient && p.cat && p.cat !== (l.orient === 'vertical' ? 'x' : 'y')) {
          const [a, b] = [l.x?.col ?? p.base.x, l.y?.col ?? p.base.y].map(quoted);
          stop(
            `${l.type}: orientation "${l.orient}" puts the names on ${p.cat === 'x' ? 'y' : 'x'}, but they are on ${p.cat}. Give the names to the other axis, as .${l.type}({x: ${b}, y: ${a}}).`
          );
        }
      const cat = p.cat,
        val = cat === 'x' ? 'y' : cat === 'y' ? 'x' : null;
      const seat = (it) => `${cat ? it[cat] : it.x}|${it.g ?? ''}`;
      for (const l of p.layers) {
        if (l.fn || !l.items) continue;
        const named = l.seg ? 'line' : l.type,
          who = l.as ? `${named} "${l.as}"` : named;
        // Rows with no place.
        const keys = ['x', 'y'].filter((k) => l[k]),
          bad = { x: [], y: [] };
        l.items = l.items.filter((it) => {
          for (const k of keys) {
            const v = [it[k]].flat(),
              ax = p.ax[k];
            if (v.some((q) => q == null || Number.isNaN(ax.to(q)))) {
              bad[k].push(it);
              return false;
            }
          }
          return true;
        });
        for (const k of keys)
          if (bad[k].length) {
            const it = bad[k][0],
              ax = p.ax[k],
              raw = l[k].ends
                ? l[k].ends.map((e) => e.get(it.row, it.i)).find((v) => tidy(v) == null || Number.isNaN(ax.to(tidy(v))))
                : l[k].get(it.row, it.i),
              col = l[k].col ? ` in "${l[k].col}"` : ` for ${k}`;
            const why =
              ax.log && typeof tidy(raw) === 'number'
                ? `a log axis cannot hold 0 or below`
                : ax.kind === 'names'
                  ? 'no name'
                  : 'no number';
            const all2 = bad[k].length === l.t.rows.length;
            (all2
              ? (t) => {
                  l.dead = t;
                  note(t);
                }
              : note)(
              `${who}: ${all2 ? 'no row has a place' : `${count(bad[k].length, 'row')} of ${l.t.rows.length} left out`}: ${why}${col} (row ${it.i + 1} holds ${JSON.stringify(raw) ?? 'nothing'}).`
            );
          }
        if (l.opt.of) {
          const f = CENTER[l.opt.of] ?? stop(`${who}: of is ${Object.keys(CENTER).join(', ')}, not "${l.opt.of}".`),
            sets = new Map(),
            v2 = val ?? 'y',
            c2 = cat ?? 'x';
          for (const it of l.items) {
            const key = `${it[c2]}|${it.g ?? ''}`;
            (sets.get(key) ?? sets.set(key, []).get(key)).push(it);
          }
          l.items = [...sets.values()].map((s) => ({
            ...s[0],
            [v2]: l.opt.of === 'count' ? s.length : f(s.map((it) => it[v2])),
            n: s.length,
          }));
        }
        if (l.type === 'errors') {
          const word = typeof l.by?.fixed === 'string' ? lower(l.by.fixed) : null,
            v2 = val ?? 'y',
            c2 = cat ?? 'x';
          if (word) {
            const f =
                SPREAD[word] ??
                stop(`errors: by is a column, or ${Object.keys(SPREAD).join(', ')}, not "${l.by.fixed}".`),
              sets = new Map();
            for (const it of l.items) {
              const key = `${it[c2]}|${it.g ?? ''}`;
              (sets.get(key) ?? sets.set(key, []).get(key)).push(it);
            }
            const of = l.opt.of == null ? null : lower(l.opt.of);
            if (of && !['mean', 'median'].includes(of)) stop(`errors: of is mean or median, not "${l.opt.of}".`);
            if (of === 'median' && ['sem', 'sd', 'ci'].includes(word))
              stop(`errors: ${word} is a spread around the mean. Around the median use by: "iqr" or by: "range".`);
            l.items = [...sets.values()].map((s) => {
              const v = s.map((it) => it[v2]);
              let [m, lo, hi, e] = f(v);
              if (of) m = CENTER[of](v);
              return { ...s[0], [v2]: m, lo, hi, e, n: s.length };
            });
            l.word = word.toUpperCase().replace('CI', '95% CI').replace('RANGE', 'range');
          } else
            for (const it of l.items) {
              const v = it[v2];
              if (Array.isArray(v)) {
                [it.lo, it.hi] = v;
                it[v2] = mean(v);
                it.sided = true;
              } else {
                it.e = it.by ?? 0;
                it.lo = v - it.e;
                it.hi = v + it.e;
              }
            }
          l.val = v2;
        }
        if (l.type === 'hist') {
          const k = l.x && !l.x.ends ? 'x' : 'y',
            v = l.items.map((it) => p.ax[k].to(it[k])),
            [a, b] = [Math.min(...v), Math.max(...v)];
          const asked = typeof l.opt.bins === 'number' && l.opt.bins >= 1 ? Math.round(l.opt.bins) : null,
            room = asked ?? Math.max(6, Math.min(24, Math.ceil(Math.sqrt(v.length) * 1.4))),
            t = C.ticks(a, b === a ? a + 1 : b, room * 100, 100),
            step = asked || p.ax[k].log ? (b - a) / room || 1 : t.step,
            start = asked || p.ax[k].log ? a : Math.floor(a / step + 1e-9) * step;
          const bins = new Map();
          l.items.forEach((it, i) => {
            const n = Math.min(Math.floor((v[i] - start) / step + 1e-9), Math.ceil((b - start) / step - 1e-9) - 1 || 0),
              key = `${n}|${it.g ?? ''}`;
            const q = bins.get(key) ?? bins.set(key, { ...it, n: 0, at: n }).get(key);
            q.n++;
          });
          const at = fig.groups,
            sum = new Map();
          l.items = [...bins.values()]
            .sort((p2, q) => p2.at - q.at || at.indexOf(p2.g) - at.indexOf(q.g))
            .map((q) => {
              const under = sum.get(q.at) ?? 0;
              sum.set(q.at, under + q.n);
              const lo = p.ax[k].back(start + q.at * step),
                hi = p.ax[k].back(start + (q.at + 1) * step),
                o = k === 'x' ? 'y' : 'x';
              return { ...q, [k]: [lo, hi], [o]: [under, under + q.n], value: say(q.n), span: [lo, hi] };
            });
          l.val = k === 'x' ? 'y' : 'x';
          l.counts = true;
          l.step = step;
          l.hk = k;
        }
        if (l.type === 'density') {
          const k = val ?? (l.x ? 'x' : 'y'),
            sets = new Map(),
            ax = p.ax[k];
          for (const it of l.items) {
            const key = `${cat ? it[cat] : ''}|${it.g ?? ''}`;
            (sets.get(key) ?? sets.set(key, []).get(key)).push(it);
          }
          l.items = [...sets.values()].map((s) => {
            const v = s.map((it) => ax.to(it[k])),
              q = (quantile(v, 0.75) - quantile(v, 0.25)) / 1.34,
              h = 0.9 * (Math.min(sd(v), q || sd(v)) || 1) * v.length ** -0.2,
              lo = Math.min(...v) - (l.opt.trim === false ? h * 1.5 : 0),
              hi = Math.max(...v) + (l.opt.trim === false ? h * 1.5 : 0);
            const curve = Array.from({ length: 80 }, (_, i) => {
              const t = lo + ((hi - lo) * i) / 79;
              return [
                ax.back(t),
                v.reduce((d, u) => d + Math.exp(-0.5 * ((t - u) / h) ** 2), 0) / (v.length * h * 2.5066),
              ];
            });
            return { ...s[0], curve, n: s.length, mid: median(s.map((it) => it[k])) };
          });
          l.k = k;
          if (!cat) l.val = k === 'x' ? 'y' : 'x';
        }
        if (l.type === 'fit') {
          const sets = new Map();
          for (const it of l.items) {
            const key = it.g ?? '';
            (sets.get(key) ?? sets.set(key, []).get(key)).push(it);
          }
          l.items = [...sets.values()]
            .filter((s) => s.length > 2)
            .map((s) => {
              const u = s.map((it) => X.to(it.x)),
                v = s.map((it) => Y.to(it.y)),
                n = u.length,
                mx = mean(u),
                my = mean(v),
                sxx = u.reduce((a, q) => a + (q - mx) ** 2, 0),
                b = u.reduce((a, q, i) => a + (q - mx) * (v[i] - my), 0) / sxx,
                a0 = my - b * mx;
              const se = Math.sqrt(v.reduce((a, q, i) => a + (q - a0 - b * u[i]) ** 2, 0) / (n - 2)),
                lo = Math.min(...u),
                hi = Math.max(...u),
                t = t95(n - 2);
              return {
                ...s[0],
                curve: Array.from({ length: 40 }, (_, i) => {
                  const q = lo + ((hi - lo) * i) / 39,
                    m = a0 + b * q,
                    e = t * se * Math.sqrt(1 / n + (q - mx) ** 2 / sxx);
                  return [X.back(q), Y.back(m), Y.back(m - e), Y.back(m + e)];
                }),
              };
            });
        }
        // Several rows at one seat: a stack, or a mistake worth a sentence.
        if (l.type === 'bars' && cat && !l[val]?.ends) {
          const seats = new Map();
          for (const it of l.items) {
            const key = l.opt.stack ? String(it[cat]) : seat(it);
            (seats.get(key) ?? seats.set(key, []).get(key)).push(it);
          }
          const full = [...seats].find(([, s]) => s.length > 1);
          if (l.opt.stack)
            for (const [, s] of seats) {
              s.sort((a, b) => fig.groups.indexOf(a.g) - fig.groups.indexOf(b.g));
              const whole = s.reduce((a, it) => a + Math.abs(it[val]), 0);
              let up = 0,
                down = 0;
              for (const it of s) {
                const v = l.opt.stack === 'share' ? (it[val] / whole) * 100 : it[val];
                it.own = v;
                it.total = whole;
                if (v >= 0) {
                  it.span = [up, (up += v)];
                } else {
                  it.span = [down, (down += v)];
                }
              }
              s.at(-1).last = true;
            }
          else if (full)
            note(
              `bars: ${count(full[1].length, 'row')} share one place (${full[0].replace('|', ', ').replace(/, $/, '')}), so bars cover each other. Say of: "mean", or stack: true.`
            );
        }
        if (l.type === 'area' && l.opt.stack) {
          const seats = new Map();
          for (const it of l.items) {
            const key = String(it.x);
            (seats.get(key) ?? seats.set(key, []).get(key)).push(it);
          }
          for (const s of seats.values()) {
            s.sort((a, b) => fig.groups.indexOf(b.g) - fig.groups.indexOf(a.g));
            const whole = s.reduce((a, it) => a + it.y, 0);
            let up = 0;
            for (const it of s) {
              const v = l.opt.stack === 'share' ? (it.y / whole) * 100 : it.y;
              it.own = v;
              it.span = [up, (up += v)];
            }
          }
        }
      }
      // A density over a histogram on the same axis is drawn in the histogram's counts (values times bin width), as ggplot2's after_stat(count) does.
      const hist = p.layers.find((l) => l.type === 'hist' && l.items && l.step);
      if (hist && !cat)
        for (const l of p.layers)
          if (l.type === 'density' && l.items && l.k === hist.hk) {
            for (const it of l.items) it.curve = it.curve.map(([u, d]) => [u, d * it.n * hist.step]);
            l.counts = true;
          }
      // Side by side: when one name holds more than one group and nothing stacks, each group has its own place in the band.
      // Bars, boxes and clouds dodge by color (ggplot2's position_dodge). Points and error bars dodge only over a layer that does,
      // or when told (dodge: true); otherwise they stand on their name, where a line through them runs. shift places a layer by hand.
      const SOLID = ['bars', 'box', 'density'],
        can = p.layers.filter(
          (l) => cat && l.items && [...SOLID, 'points', 'errors', 'text', 'line'].includes(l.type) && !l.opt.stack
        );
      const heldBy = (ls) => {
        const m = new Map();
        for (const l of ls)
          for (const it of l.items)
            if (it.g !== undefined)
              (m.get(String(it[cat])) ?? m.set(String(it[cat]), new Set()).get(String(it[cat]))).add(it.g);
        return m;
      };
      const solid = [
        ...heldBy(
          can.filter(
            (l) => SOLID.includes(l.type) && l.opt.dodge !== false && l.opt.shift === undefined && !l[val]?.ends
          )
        ).values(),
      ].some((q) => q.size > 1);
      for (const l of can)
        l.dodged =
          l.opt.shift === undefined &&
          (l.opt.dodge ?? (SOLID.includes(l.type) || (solid && ['points', 'errors'].includes(l.type))));
      const held = heldBy(can.filter((l) => l.dodged && !l[val]?.ends));
      p.beside = [...held.values()].some((s) => s.size > 1)
        ? fig.groups.filter((g) => [...held.values()].some((s) => s.has(g)))
        : null;
    }

    // 5. Domains.
    const reach = (p, k) => {
      const v = [];
      let zero = false,
        tight = true;
      for (const q of family(p, k)) {
        const ax = q.ax[k];
        for (const l of q.layers) {
          if (l.type === 'rule' || l.type === 'band') {
            for (const u of [l[k]].flat()) if (u != null) v.push(tidy(u));
            continue;
          }
          if (!l.items) continue;
          if (!['line', 'area', 'links', 'hist'].includes(l.type) && !(l.type === 'bars' && l[k]?.ends)) tight = false;
          const based =
            (l.type === 'bars' && q.cat && q.cat !== k && !l[k]?.ends) ||
            (l.type === 'bars' &&
              l[k]?.ends &&
              l.items.length &&
              l.items.every((it) => [it[k]].flat().every((v) => typeof v === 'number' && v >= 0)) &&
              l.items.some((it) => [it[k]].flat().includes(0))) ||
            (l.type === 'bars' && !q.cat && l[k === 'x' ? 'y' : 'x']?.ends && !l[k]?.ends) ||
            (l.type === 'bars' && !q.cat && l[k === 'x' ? 'y' : 'x']?.ends && !l[k]?.ends) ||
            (l.type === 'area' && k === 'y' && !l.y?.ends) ||
            (l.type === 'hist' && l.val === k) ||
            (l.type === 'density' && !q.cat && l.val === k);
          if (based) zero = true;
          for (const it of l.items) {
            if (it.curve) {
              for (const c of it.curve)
                l.type === 'fit'
                  ? v.push(...(k === 'x' ? [c[0]] : [c[2], c[3]]))
                  : l.k === k
                    ? v.push(c[0])
                    : !q.cat && v.push(c[1]);
              continue;
            }
            if (l.type === 'errors' && l.val === k) {
              v.push(it.lo, it.hi);
              continue;
            }
            if (it.span && based && l.type !== 'hist') {
              v.push(...it.span);
              continue;
            }
            if (it[k] != null) v.push(...[it[k]].flat());
          }
        }
        for (const l of q.layers)
          if (l.fn && !l.across && l.type === 'line' && k === 'y' && q.ax.x.domain) {
            const [a, b] = fnSpan(q, l);
            for (let i = 0; i <= 60; i++) {
              const u = l.fn(q.ax.x.back(a + ((b - a) * i) / 60));
              if (Number.isFinite(u)) v.push(u);
            }
          }
      }
      return { v, zero, tight };
    };
    const axes = new Set(all.flatMap((p) => [p.ax.x, p.ax.y])),
      range = (p, k) => {
        const ax = p.ax[k];
        if (ax.domain || ax.kind === 'names') return;
        const { v, zero, tight } = reach(p, k),
          u = v.map(ax.to).filter(Number.isFinite),
          given = ax.spec.domain?.map((d) => (d == null ? null : ax.to(tidy(d))));
        if (k === 'x' && u.length) ax.seen = [Math.min(...u), Math.max(...u)];
        const free = !u.length
          ? [0, 1]
          : tight && k === 'x' && !zero
            ? [Math.min(...u), Math.max(...u)]
            : C.domain(u, (zero || ax.spec.zero) && !ax.log);
        if (free[0] === free[1]) {
          free[0] -= 0.5;
          free[1] += 0.5;
        }
        // One value has no reach of its own: its domain is padding. A control's runs are held to the values instead.
        if (u.length && u.every((w) => w === u[0])) ax.flat = u[0];
        // Whole numbers from 1000 to 9999 are most often years, and a year is written with no comma: 2004.
        ax.whole = !ax.log && u.length > 0 && u.every((w) => Number.isInteger(w) && w >= 1000 && w <= 9999);
        ax.domain = [given?.[0] ?? free[0], given?.[1] ?? free[1]];
        ax.free = free;
        ax.signed = free[0] < 0 && free[1] > 0;
        if (ax.domain.some((d) => !Number.isFinite(d)) || ax.domain[0] >= ax.domain[1])
          stop(
            `${k} domain must be [low, high] in the axis's own numbers${ax.log ? ', above 0 on a log axis' : ''}; it is ${JSON.stringify(ax.spec.domain)}.${highFirst(k, ax.spec.domain)}`
          );
      };
    for (const k of ['x', 'y']) for (const p of all) range(p, k);
    // Panels whose axes measure the same thing (one title, one kind) share its limits.
    const same = new Map();
    for (const p of mains)
      for (const k of ['x', 'y']) {
        const ax = p.ax[k],
          of = lower(ax.title ?? ax.col ?? '');
        if (!of || root.share === false || ax.kind === 'names') continue;
        const key = `${k}|${ax.kind}|${ax.log}|${of}`;
        (same.get(key) ?? same.set(key, []).get(key)).push(ax);
      }
    for (const set of same.values()) {
      const d = [Math.min(...set.map((a) => a.domain[0])), Math.max(...set.map((a) => a.domain[1]))];
      for (const a of set) {
        a.domain = [...d];
        a.free = [...d];
        a.shared = set;
        if (set.some((o) => o.flat !== a.flat)) delete a.flat;
      }
    }

    // 6. The key: what color and shape mean, unless an axis already prints it.
    const usedBy = (g, of) =>
      all.flatMap((p) =>
        p.layers.filter((l) => (l.fn ? l[of] === g : l.items?.some((it) => it[of] === g))).map((l) => ({ p, l }))
      );
    const KIND = {
      bars: 'bar',
      hist: 'bar',
      tiles: 'bar',
      area: 'bar',
      density: 'bar',
      box: 'bar',
      line: 'line',
      fit: 'line',
      links: 'line',
      ellipse: 'line',
    };
    fig.key = [];
    for (const g of fig.groups) {
      const drawn = usedBy(g, 'g'),
        used = drawn.filter(({ l }) => l.opt?.legend !== false);
      // A group only layers with legend: false draw keeps its color, and stays out of the key.
      if (!used.length) {
        fig.key.push({ name: g, skip: true, ...(drawn.length && { drawn: true }) });
        continue;
      }
      const printed = used.every(({ p }) => p.cat && p.ax[p.cat].names.includes(g)),
        kinds = used.map(({ l }) => (l.type === 'area' && l.y?.ends ? 'line' : KIND[l.type])),
        shape =
          used.every(({ l }) => !l.items || l.items.every((it) => it.g !== g || it.sh === undefined || it.sh === g)) &&
          fig.shapes.includes(g)
            ? g
            : null;
      fig.key.push({
        name: g,
        mark: kinds.includes('bar') ? 'bar' : kinds.includes('line') ? 'line' : undefined,
        printed,
        shape,
      });
    }
    if (fig.key.every((k) => k.skip || k.printed)) fig.unkeyed = true;
    const FORMS = ['circle', 'square', 'triangle', 'diamond', 'triangle-down', 'star', 'plus', 'cross'];
    fig.formOf = (n) => {
      const own = all.map((p) => p.shapes[n]).find(Boolean);
      return own ?? FORMS[fig.shapes.indexOf(n) % FORMS.length];
    };
    fig.shapeKey = fig.shapes.filter((n) => !fig.groups.includes(n) && n !== undefined && !FORMS.includes(n));
    // Lines alone in one plot are named at their ends.
    const one = mains.length === 1 && !mains[0].sides.length && all.length === mains.length ? mains[0] : null,
      lines = one?.layers.filter((l) => l.type === 'line' && l.items && !l.series) ?? [];
    fig.ends =
      !!one &&
      lines.length > 0 &&
      fig.groups.length > 1 &&
      fig.groups.length <= M.endLabelsUpTo &&
      !one.layers.some(
        (l) =>
          ['bars', 'density', 'box', 'hist'].includes(l.type) ||
          (l.type === 'area' && !l.y?.ends) ||
          (l.type === 'points' && l.shape)
      ) &&
      one.ax.x.kind !== 'names';

    // 7. What a look can name: every mark with its type, its group, its name, its layer and its row's own values.
    const over = (p) => p.layers.some((l) => ['bars', 'box'].includes(l.type) && !l[p.cat === 'x' ? 'y' : 'x']?.ends);
    // The figure's main mark: the first layer of the first plot that draws a body (a look's plain "color" goes to it).
    const TYPE = {
      points: 'point',
      line: 'line',
      area: 'area',
      bars: 'bar',
      hist: 'bar',
      errors: 'error',
      box: 'box',
      density: 'area',
      tiles: 'cell',
      links: 'link',
      fit: 'line',
      text: 'name',
      ellipse: 'line',
    };
    for (const p of all)
      for (const l of p.layers) {
        l.mark =
          l.type === 'points' && p.cat && over(p) && p.layers.some((q) => q.type === 'bars') && !l.opt.of && !l.shape
            ? 'raw'
            : TYPE[l.type];
        if (!l.mark) continue;
        if (
          !fig.main &&
          ['point', 'bar', 'line', 'area', 'cell', 'box'].includes(l.mark) &&
          (p === mains[0] || !mains.includes(p))
        )
          fig.main = l.mark;
        const list = (fig.types[l.mark] ??= []),
          panel =
            p.title ?? (mains.length > 1 && mains.includes(p) ? String.fromCharCode(65 + mains.indexOf(p)) : undefined);
        const whole = !l.fn && ['line', 'area', 'fit'].includes(l.type),
          units = l.fn ? [{ g: l.g }] : whole ? [...new Set(l.items.map((it) => it.g))].map((g) => ({ g, name: g })) : l.items;
        l.units = new Map();
        for (const u of units) {
          const v = { layer: l.as ?? l.type, ...(panel && { panel }) };
          for (const [k, q] of Object.entries(u.row ?? {})) {
            const t = tidy(q);
            if (t != null && typeof t !== 'object') {
              v[k] = t;
              const b = bare(k);
              if (b !== k) v[b] ??= t;
            }
          }
          if (p.cat && typeof u[p.cat === 'x' ? 'y' : 'x'] === 'number') {
            const k = p.cat === 'x' ? 'y' : 'x';
            v.value = u[k];
            // A mark made of several rows (a mean, a count) carries its first row's columns, but its value column says
            // what the mark shows, so a look that picks on that column reads the bar, not one of its rows.
            const col = l[k]?.col;
            if (col && v[col] !== undefined) {
              v[col] = u[k];
              if (bare(col) !== col) v[bare(col)] = u[k];
            }
          }
          // Where the mark is drawn, in the axes' own values: x and y, a name on a names axis; a span (a bar between two
          // values, a segment, a whole line) runs from x to x2 and from y to y2. These win over a column of that name.
          if (!l.fn)
            for (const k of ['x', 'y']) {
              const seen = whole
                  ? l.items.filter((it) => it.g === u.g).flatMap((it) => [it[k]].flat())
                  : [u[k]].flat(),
                at = seen.filter((q) => q != null && typeof q !== 'object');
              if (!at.length) continue;
              if (!whole && !Array.isArray(u[k])) v[k] = u[k];
              else {
                const n = at.filter((q) => typeof q === 'number');
                if (n.length === at.length) {
                  v[k] = Math.min(...n);
                  v[k + '2'] = Math.max(...n);
                } else v[k] = at[0];
              }
            }
          u.k = list.length;
          l.units.set(u.g, u.k);
          list.push({
            i: u.k,
            name: u.name != null ? String(u.name) : p.cat && u[p.cat] != null ? String(u[p.cat]) : undefined,
            group: u.g ?? (p.cat && u[p.cat] != null ? String(u[p.cat]) : undefined),
            v,
          });
        }
      }
    return fig;
  };

  // ── One width: every place in px ──────────────────────────────────────────────────────────────────────────────────
  const plainLook = {
    on: false,
    style: (t, i, b) => b,
    colors: null,
    axis: () => null,
    labels: 'auto',
    ramp: (f) => f,
    diverge: (f) => f,
    called: (n) => n,
  };
  const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  const ticksOf = (ax, length, size, most = Infinity) => {
    const line = size * S.type.lineHeight,
      every = ax.k === 'x' ? A.xEvery : A.yEvery,
      [a, b] = ax.domain,
      spec = ax.spec,
      top = ax.cap ?? b;
    const room = ax.k === 'x' ? (t) => C.widthOf(t, size) + size * 0.75 : () => line;
    let out;
    if (spec.ticks) {
      const given = Array.isArray(spec.ticks)
        ? spec.ticks.map((v) => [tidy(v), null])
        : Object.entries(spec.ticks).map(([v, t]) => [tidy(v), String(t)]);
      out = given
        .map(([v, t]) => ({ v: ax.to(v), text: t ?? (typeof v === 'number' ? C.format(v) : String(v)) }))
        .filter((t) => t.v >= a - 1e-9 && t.v <= b + 1e-9);
    } else if (ax.log) {
      const p = (v) =>
        Math.abs(v) >= 5 || v <= -4 ? `10^{${v < 0 ? '−' : ''}${Math.abs(v)}}` : C.format(10 ** v, 10 ** v);
      out = [];
      for (let e = Math.ceil(a - 1e-9); e <= b + 1e-9; e++) out.push({ v: e, text: p(e) });
      if (out.length < 3) {
        out = [];
        for (let e = Math.floor(a); e <= b; e++)
          for (const m of [1, 2, 5]) {
            const v = e + Math.log10(m);
            if (v >= a - 1e-9 && v <= b + 1e-9) out.push({ v, text: C.format(m * 10 ** e, 10 ** e) });
          }
      }
    } else if (ax.kind === 'date') {
      const days = b - a,
        n = Math.max(2, Math.min(7, Math.round(length / 110))),
        d0 = new Date(a * 864e5),
        step = [1 / 30, 7 / 30, 0.5, 1, 2, 3, 6, 12, 24, 60, 120].find((m) => days / 30.4 / m <= n) ?? 240;
      out = [];
      if (step >= 1)
        for (let m = Math.ceil((d0.getUTCFullYear() * 12 + d0.getUTCMonth()) / step) * step; ; m += step) {
          const v = Date.UTC(Math.floor(m / 12), m % 12, 1) / 864e5;
          if (v > b) break;
          if (v >= a)
            out.push({
              v,
              text:
                step >= 12
                  ? String(Math.floor(m / 12))
                  : `${MONTHS[m % 12]}${m % 12 === 0 || !out.length ? ` ${Math.floor(m / 12)}` : ''}`,
            });
        }
      else {
        const by = Math.max(1, Math.round(step * 30));
        for (let v = Math.ceil(a); v <= b; v += by) {
          const d = new Date(v * 864e5);
          out.push({ v, text: `${MONTHS[d.getUTCMonth()]} ${d.getUTCDate()}` });
        }
      }
    } else {
      const t = C.ticks(a, b, length, every, room),
        plain = ax.whole && t.values.every((v) => Number.isInteger(v) && v < 1e4);
      out = t.values.map((v, i) => ({
        v,
        text: spec.format
          ? typeof spec.format === 'function'
            ? String(spec.format(v))
            : (plain ? named(v) : t.text[i]) + spec.format
          : plain
            ? named(v)
            : t.text[i],
      }));
    }
    out = out.filter((t) => t.v <= top + 1e-9);
    // Ticks whose words would touch give way: every second, third ... one stays.
    const px = (v) => ((v - a) / (b - a)) * length,
      need = (t) => (ax.k === 'x' ? C.widthOf(t.text, size) + size * 0.5 : line * 0.95);
    for (let n = 1; n < out.length; n++) {
      const kept = out.filter((_, i) => i % n === (ax.log ? (out.length - 1) % n : 0));
      if (kept.every((t, i) => !i || px(t.v) - px(kept[i - 1].v) >= (need(t) + need(kept[i - 1])) / 2)) {
        out = kept;
        break;
      }
    }
    if (!spec.format && out.length > 1 && out.every((t) => /^[−-]?[\d,]+\.0+$/.test(t.text)))
      out = out.map((t) => ({ ...t, text: t.text.replace(/\.0+$/, '') })); // whole steps say whole numbers
    return out;
  };

  // The groups whose lines are named at their ends: the line layers' groups of the one plot.
  const endGroups = (fig) =>
    !fig.ends
      ? []
      : [
          ...new Set(
            fig.mains[0].layers.filter((l) => l.type === 'line' && l.items).flatMap((l) => l.items.map((it) => it.g))
          ),
        ].filter((g) => g !== undefined);
  const scene = (fig, given) => {
    const {
      width,
      size,
      L,
      look = plainLook,
      view = null,
      tall: asked = null,
      letters = true,
      ends: endsAsked = true,
    } = given;
    // Lines alone in one plot are named at their ends, unless a name is wider than 35% of the figure: then the key
    // names them all. A page that shows a key for its own reasons (a look asked for one) says ends: false.
    // labels "none" in a look takes the words off the marks: the values over bars and in tiles, and the names at
    // lines' ends, which the key gives instead.
    const namesOff = look.on && look.labels === 'none';
    const endsOn =
      endsAsked &&
      !namesOff &&
      fig.ends &&
      endGroups(fig).every((g) => C.widthOf(String(look.called(g)), size) <= width * 0.35);
    const { root, mains, all } = fig,
      line = size * S.type.lineHeight,
      ops = [],
      drawnBy = new Map(),
      allLines = [],
      marks = [],
      notes = new Map(),
      note = (t) => notes.set(t, true);
    const tickStyle = look.on ? look.style('tick', null, { size, color: L.ink }) : { size, color: L.ink },
      ts = tickStyle.size;

    // Colors: the groups in order; a script's colors() may say a word, a hex, rgb(), hsl(), a figure variable or [r, g, b];
    // a look lies over all of them. One that is no color is drawn in ink, and the receipt names it.
    const hue = (c) => {
      if (c == null) return null;
      if (typeof c === 'string' && /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(c.trim())) return full(c.trim());
      const w = typeof c === 'string' ? lower(c).trim() : null;
      if (w != null && Object.hasOwn(HUES, w)) return L.series[HUES[w]];
      if (w != null && WORD(c)) return wordTone(WORD(c));
      const named = w == null ? null : { ink: L.ink, black: L.ink, muted: L.muted, light: L.otherArea, gray: L.other, grey: L.other }[w];
      if (named) return named;
      const h = L.colorOf ? L.colorOf(c) : C.colorOf(c);
      if (h) return h;
      note(
        `The color ${quoted(c)} is not a color here, so it is drawn in ink. Give a word, as "steelblue", a hex, as "#3b6fb6", or rgb(59, 111, 182).`
      );
      return L.ink;
    };
    // A hue word is the palette's own color of that hue when one is near (navy is not; blue is), else that hue made at the
    // palette's lightness and moved until it reads 3:1 on the ground. A CSS name is kept as given.
    const readable = (h) => {
      const [Lv, Cv, H] = toLch(h),
        dark = C.contrast(L.ground, '#000000') < 5;
      let c = h;
      for (let k = 0; k < 40 && C.contrast(c, L.ground) < 3; k++)
        c = fromLch(Math.min(0.96, Math.max(0.08, Lv + (dark ? 1 : -1) * 0.02 * (k + 1))), Cv, H);
      return c;
    };
    const wordTone = (w) => {
      if (LW.css[w.replace(/ /g, '')] && LW.hues[w] == null) return LW.css[w.replace(/ /g, '')];
      const H = LW.hues[w],
        gap = (a, b) => Math.min(Math.abs(a - b), 360 - Math.abs(a - b)),
        want = LW.hueLight?.[w];
      let best = null,
        d = 99;
      for (const c of L.series) {
        const [Lc, Cc, Hc] = toLch(c);
        if (Cc > 0.06 && gap(Hc, H) < d && (want == null || Math.abs(Lc - want) <= 0.12)) {
          d = gap(Hc, H);
          best = c;
        }
      }
      return best && d <= 16 ? best : readable(fromLch(want ?? 0.55, 0.13, H));
    };
    const tones = Object.assign({}, ...all.map((p) => p.tones)),
      shown = fig.key.filter((k) => !k.skip || k.drawn).map((k) => k.name),
      roleOf = (c) =>
        Object.hasOwn(HUES, lower(c))
          ? `series:${HUES[lower(c)]}`
          : ['gray', 'grey'].includes(lower(c))
            ? 'other'
            : null;
    let next = 0;
    const taken = new Set(
      Object.values(tones)
        .filter((t) => t && Object.hasOwn(HUES, lower(t)))
        .map((t) => HUES[lower(t)])
    );
    // Colors go by the order every run of the controls met the groups in, so a group absent from one frame takes no
    // other group's color.
    const met = fig.order ? [...fig.order, ...shown.filter((n) => !fig.order.includes(n))] : shown,
      role = met.map((n) => {
        const t = tones[n];
        if (t) return roleOf(t) ?? 'ink';
        if (C.isQuiet(n)) return 'other';
        while (taken.has(next)) next++;
        return next < L.series.length ? `series:${next++}` : 'other';
      }),
      roles = shown.map((n) => role[met.indexOf(n)]);
    // Names on an axis with one color each say nothing by it, so past two they share the first.
    const plainly =
      fig.unkeyed && !fig.key.some((k) => k.drawn) && shown.length > 2 && !Object.values(tones).some(Boolean);
    const plain = shown.map((n, i) =>
      tones[n] ? hue(tones[n]) : plainly ? L.series[0] : roles[i] === 'other' ? L.other : L.series[+roles[i].slice(7)]
    );
    const dressed =
      look.on && look.colors
        ? look.colors(
            shown,
            plainly
              ? shown.map((_, i) => (roles[i] === 'other' ? 'other' : 'series:0'))
              : roles.map((r, i) => (r === 'ink' ? 'series:0' : r))
          )
        : plain;
    const toneOf = new Map(
      shown.map((n, i) => [n, roles[i] === 'ink' && look.on && dressed[i] === L.series[0] ? plain[i] : dressed[i]])
    );
    // A group the palette has no color left for is gray, and the receipt says which. The tool says it alike.
    const gray = (c) => String(c).toLowerCase() === L.other.toLowerCase(),
      spent = shown.filter((n, i) => roles[i] === 'other' && !tones[n] && !C.isQuiet(n) && gray(toneOf.get(n)));
    if (spent.length) {
      const name = (n) => {
        const t = String(n).split(/\s+/).filter(Boolean).join(' ');
        return !t ? 'unnamed' : [...t].length > 40 ? [...t].slice(0, 40).join('') + '…' : t;
      };
      note(`Groups past the tenth (${listed(spent.map(name), 3)}) share the gray; group them or split the figure.`);
    }
    const heatOf = (h) => {
      if (h.log) {
        const a = Math.log10(h.lo),
          b = Math.log10(h.hi);
        return (v) => look.ramp(L.ramp)(b === a ? 1 : (Math.log10(v) - a) / (b - a));
      }
      const signed = h.lo < 0 && h.hi > 0,
        far = Math.max(Math.abs(h.lo), Math.abs(h.hi));
      return signed
        ? (v) => look.diverge(L.diverge)(v / far)
        : (v) => look.ramp(L.ramp)(h.hi === h.lo ? 1 : (v - h.lo) / (h.hi - h.lo));
    };
    const colorOf = (l, it) =>
      it.warm != null && l.heat
        ? heatOf(l.heat)(it.warm)
        : it.g !== undefined
          ? toneOf.get(it.g)
          : l.lit
            ? hue(l.lit)
            : L.series[0];
    const keyed = fig.unkeyed ? [] : fig.key.filter((k) => !k.skip && !k.printed),
      sOf = (g) => {
        const i = keyed.findIndex((k) => k.name === g);
        return i < 0 ? undefined : i;
      },
      shOf = (n) => {
        const i = fig.shapeKey.indexOf(n);
        return i < 0 ? undefined : keyed.length + i;
      };

    // The order on the page: rows of plots. A row that would be too narrow becomes several.
    const lcm = (a, b) => {
      const g = (p, q) => (q ? g(q, p % q) : p);
      return (a * b) / g(a, b);
    };
    const least = (p) => Math.max(size * 12, p.ax.x.kind === 'names' ? p.ax.x.names.length * size * 2.2 + 40 : 0);
    const rowsOf = (n) => {
      if (!n.dir) return [[{ p: n }]];
      if (n.dir === 'column')
        return n.kids.flatMap((k, i) => rowsOf(k).map((r) => Object.assign(r, { weight: n.heights?.[i] })));
      if (n.kids.every((k) => !k.dir)) {
        const weights = n.widths ?? n.kids.map(() => 1),
          whole = weights.reduce((a, b) => a + b, 0),
          fits = (k) =>
            k === n.kids.length
              ? n.kids.every((p, i) => (width * weights[i]) / whole >= least(p))
              : width / k >= Math.max(...n.kids.map(least));
        let k = n.kids.length;
        while (k > 1 && !fits(k)) k--;
        if (k < n.kids.length && k > 1 && n.kids.length % k === 1) k = Math.max(1, k - 1);
        const out = [];
        for (let i = 0; i < n.kids.length; i += k)
          out.push(
            Object.assign(
              n.kids.slice(i, i + k).map((p, j) => ({ p, weight: weights[i + j] })),
              { of: k }
            )
          );
        return out;
      }
      // Stacks side by side: each kid is a column of its own.
      const stacks = n.kids.map((k) => rowsOf(k)),
        deep = Math.max(...stacks.map((s) => s.length));
      if (width / n.kids.length < size * 14) return stacks.flat();
      return Array.from({ length: deep }, (_, r) =>
        stacks.flatMap((s, c) =>
          s.length === 1
            ? r
              ? []
              : s[0].map((q) => ({ ...q, down: deep, c }))
            : (s[r] ?? []).map((q) => ({ ...q, c }))
        )
      );
    };
    const rows = rowsOf(root),
      cols = rows.reduce((m, r) => lcm(m, Math.max(1, ...r.map((q) => (q.c ?? -1) + 1), r.of ?? r.length)), 1),
      cells = [];
    rows.forEach((r, i) => {
      const n = Math.max(r.of ?? r.length, ...r.map((q) => (q.c ?? -1) + 1)),
        w = cols / n;
      r.forEach((q, j) => cells.push({ p: q.p, weight: q.weight, r: i, c: (q.c ?? j) * w, w, h: q.down ?? 1 }));
    });
    const lettered = letters && cells.length > 1 && root.letters !== false,
      weightOf = Array.from(
        { length: cols },
        (_, c) => Math.max(...cells.filter((q) => q.w === 1 && q.c === c).map((q) => q.weight ?? 1), 0) || 1
      );
    // A shared axis is printed once: at the left of a row and at the foot of a column.
    for (const q of cells) {
      const ax = q.p.ax,
        like = (o, k) =>
          o &&
          (o.p.ax[k] === ax[k] ||
            (ax[k].shared && ax[k].shared.includes(o.p.ax[k])) ||
            (ax[k].kind === 'names' && o.p.ax[k].kind === 'names' && String(ax[k].names) === String(o.p.ax[k].names)));
      q.hideY = cells.some((o) => o.r === q.r && o.h === q.h && o.c + o.w === q.c && like(o, 'y'));
      q.hideX = cells.some((o) => o.r === q.r + q.h && o.c <= q.c && o.c + o.w >= q.c + q.w && like(o, 'x'));
    }

    // Margins of one plot around its own plotting area.
    const textW = (t) => C.widthOf(t, ts),
      namesY = (ax, w) => ax.names.map((n) => C.wrap(n, w, ts).lines);
    const titled = (ax) => {
      const a = look.on ? look.axis(ax.k) : null;
      return a?.title !== undefined ? a.title || null : ax.title;
    };
    const crossed = (ax, W, l, r) =>
      C.layout({
        width: l + W + r,
        height: 1000,
        size: ts,
        x: { names: ax.names },
        y: { domain: [0, 1], values: [] },
        left: Math.max(l, 14),
        right: Math.max(r, 2),
      });
    const namedAt = (p) =>
      !endsOn
        ? null
        : [
            ...new Set(p.layers.filter((l) => l.type === 'line' && l.items).flatMap((l) => l.items.map((it) => it.g))),
          ].filter((g) => g !== undefined);
    const pitch = (p) => {
      const n = p.beside?.length ?? 1,
        cloud = p.layers.some((l) => l.type === 'density'),
        dense = p.ax.y.names.length > 16;
      const most = Math.max(1, ...namesY(p.ax.y, Math.min(width * 0.36, 220)).map((q) => q.length));
      return Math.max(
        cloud
          ? size * 6.6
          : p.layers.some((l) => l.type === 'box')
            ? size * 3
            : Math.max(size * (dense ? 1.4 : 1.75), n * size * 1.15 + size * 0.7),
        most > 1 ? most * line + size * 0.5 : 0
      );
    };
    const headOf = (t, room) => {
      const r = Math.max(40, room),
        w = C.wrap(t, r, size),
        widest = Math.max(...w.lines.map((q) => C.widthOf(q, size)));
      return {
        lines: w.lines.slice(0, 2),
        size: widest > r ? Math.max(size * 0.8, (size * r) / widest) : size,
        fits: w.lines.length <= 2 && widest * Math.max(0.8, r / widest) <= r + 0.5,
      };
    };
    // Counts written on bar tops (a text layer at the bars' own x and y): the tallest bar reaches the top of the plot, so
    // the plot keeps one line of room above it for that bar's count.
    const countsOnBars = (p) => {
      const yOf = (l) => l.opt.y ?? p.base.y,
        bars = p.layers.filter((l) => l.type === 'bars');
      return (
        p.cat === 'x' &&
        p.layers.some(
          (l) =>
            l.type === 'text' &&
            l.opt.dy == null &&
            typeof yOf(l) === 'string' &&
            bars.some((b) => yOf(b) === yOf(l) && !b.y?.ends)
        )
      );
    };
    const margins = (p, W, H, { hideX, hideY, letter } = {}) => {
      const { x: X, y: Y } = p.ax,
        m = { l: 0, r: 2, t: Math.ceil(size * (countsOnBars(p) ? 1.25 : 0.45)), b: 0 };
      const noX = X.spec.hide || p.noX,
        noY = Y.spec.hide || p.noY;
      if (!noY) {
        const tw = Math.max(
            0,
            ...(Y.kind === 'names'
              ? namesY(Y, Math.min(width * 0.36, 220)).flat()
              : ticksOf(Y, H, ts).map((t) => t.text)
            ).map(textW)
          ),
          yt0 = !hideY && titled(Y);
        // A title longer than its plot is tall is written flat beside it. A flat title wider than a quarter of the figure
        // would take the plot's room, so it is turned instead, in up to three lines that fit the side.
        const flat = yt0 ? C.widthOf(yt0, size) : 0,
          turned = yt0 ? C.wrap(yt0, H + 40, size).lines : [];
        p.flatY =
          !!yt0 &&
          flat > H + 24 &&
          !(flat > width * 0.25 && turned.length <= 3 && turned.every((t) => C.widthOf(t, size) <= H + 40));
        p.tickW = tw;
        m.l = hideY
          ? A.tick
          : A.tick +
            A.tickGap +
            tw +
            (!yt0
              ? 0
              : p.flatY
                ? C.widthOf(yt0, size) + A.titleGap
                : C.wrap(yt0, H + 40, size).lines.length * line + A.titleGap);
      }
      if (!noX) {
        if (X.kind === 'names') {
          const a = crossed(X, W, m.l, m.r),
            n = a.xTicks;
          m.b =
            A.tick +
            A.tickGap +
            (n.dodge ? Math.max(...n.dodge) + 1 : Math.max(1, ...n.text.map((t) => t.length))) * line;
          if (hideX) m.b = A.tick;
        } else {
          m.b = hideX ? A.tick : A.tick + A.tickGap + line;
          const t = hideX ? [] : ticksOf(X, W, ts);
          if (t.length) {
            const e = t.at(-1),
              end = ((X.spec.reverse ? X.domain[1] - t[0].v : e.v - X.domain[0]) / (X.domain[1] - X.domain[0])) * W;
            m.r = Math.max(m.r, textW(e.text) / 2 - (W - end));
          }
        }
        if (titled(X) && !hideX) m.b += A.titleGap + C.wrap(titled(X), W + m.l, size).lines.length * line;
      }
      // The names at the line ends need their width and the 16 px a name moved off its line's end starts at (V.endLabels).
      const ends = namedAt(p);
      if (ends?.length)
        m.r = Math.max(m.r, 16 + Math.max(...ends.map((g) => Math.min(width * 0.4, C.widthOf(look.called(g), size)))));
      if (p.title || letter)
        m.t +=
          line *
            (p.title ? headOf(p.title, W + m.r - 2 - (letter ? Math.max(0, size * 1.7 - m.l) : 0)).lines.length : 1) +
          2;
      const main = { ...m };
      for (const s of p.sides) {
        const q = s.p,
          up = s.where === 'above' || s.where === 'below',
          long = up ? H : W,
          own = Math.round(
            Math.max(
              size * 3,
              long * (s.size ?? 0.22),
              !up && q.layers.length && q.layers.every((l) => l.type === 'text')
                ? Math.min(
                    width * 0.45,
                    4 +
                      Math.max(
                        0,
                        ...q.layers.flatMap((l) =>
                          (l.items ?? []).map((it) => C.widthOf(String(l.text?.get(it.row, it.i) ?? ''), size))
                        )
                      )
                  )
                : 0
            )
          ),
          gap = s.gap ?? 8;
        q[up ? 'noX' : 'noY'] = true;
        s.own = own;
        s.gapPx = gap;
        const n = margins(q, up ? W : own, up ? own : H);
        s.m = n;
        if (s.where === 'above') {
          const lift = gap + own + n.t;
          s.off = m.t - (p.title || letter ? line + 2 : 0) - size * 0.45;
          m.t = lift + (p.title || letter ? line + 2 : 0);
          m.l = Math.max(m.l, n.l);
          m.r = Math.max(m.r, n.r);
        }
        if (s.where === 'below') {
          s.off = m.b;
          m.b += gap + own + n.b;
          m.l = Math.max(m.l, n.l);
        }
        if (s.where === 'right') {
          s.off = m.r > 2 ? 0 : 0;
          m.r = gap + own + n.r;
          m.b = Math.max(m.b, n.b);
        }
        if (s.where === 'left') {
          s.off = m.l;
          m.l += gap + own + n.l;
          m.b = Math.max(m.b, n.b);
        }
      }
      m.main = main;
      return m;
    };
    const gapX = size * 1.1,
      gapY = size * 0.9,
      W = Array(cols).fill(width / cols),
      H = Array(rows.length).fill(200),
      LM = Array(cols).fill(0),
      RM = Array(cols).fill(0),
      TM = Array(rows.length).fill(0),
      BM = Array(rows.length).fill(0);
    const spanW = (q) =>
      W.slice(q.c, q.c + q.w).reduce((a, b) => a + b, 0) +
      (q.w > 1
        ? LM.slice(q.c + 1, q.c + q.w).reduce((a, b) => a + b, 0) +
          RM.slice(q.c, q.c + q.w - 1).reduce((a, b) => a + b, 0) +
          gapX * (q.w - 1)
        : 0);
    const spanH = (q) =>
      H.slice(q.r, q.r + q.h).reduce((a, b) => a + b, 0) +
      (q.h > 1
        ? TM.slice(q.r + 1, q.r + q.h).reduce((a, b) => a + b, 0) +
          BM.slice(q.r, q.r + q.h - 1).reduce((a, b) => a + b, 0) +
          gapY * (q.h - 1)
        : 0);
    const natural = (q, w) => {
      const p = q.p,
        own = p.base.height,
        n =
          p.ax.y.kind === 'names' && !p.layers.some((l) => l.type === 'tiles' && l.square)
            ? p.ax.y.names.length * pitch(p)
            : null;
      const usual =
        n ??
        (cells.length === 1
          ? Math.max(170, C.height(width) - q.m.t - q.m.b)
          : Math.max(140, Math.min(400, 0.5 * w + 70)));
      // aspect: one unit on y as long as `aspect` units on x (ggplot2's coord_fixed); 1 makes a calibration plot square. The plot
      // is at most 1.4 times as tall as it is wide; past that the receipt says so.
      if (p.base.aspect != null) {
        const a = Number(p.base.aspect),
          X = p.ax.x,
          Y = p.ax.y;
        if (!(a > 0.05 && a < 20))
          stop(
            `plot: aspect is a number above 0, one unit on y over one unit on x; it is ${JSON.stringify(p.base.aspect)}.`
          );
        if (X.kind === 'names' || Y.kind === 'names') stop('plot: aspect needs number axes on both sides.');
        const want = w * a * ((Y.domain[1] - Y.domain[0]) / (X.domain[1] - X.domain[0])),
          // A plot too short to read its points and its names is drawn taller: a quarter of its width, 140 px at least.
          least = Math.min(w * 1.4, Math.max(140, w * 0.25));
        if (want > w * 1.4)
          note(
            `plot: aspect ${a} would make the plot ${(want / w).toFixed(1)} times as tall as wide; it is drawn 1.4 times, so y is shortened.`
          );
        if (want < least)
          note(
            `plot: aspect ${a} would make the plot ${Math.round(want)} px tall, too short to read; it is drawn ${Math.round(least)} px tall, so y is stretched. aspect is one unit on y over one unit on x; for the plot's height give height, as plot({height: 300}).`
          );
        return Math.max(least, Math.min(w * 1.4, want));
      }
      return own == null ? usual : own > 10 ? own : usual * own;
    };
    for (let pass = 0; pass < 4; pass++) {
      for (const q of cells)
        q.m = margins(q.p, spanW(q), spanH(q), { hideX: q.hideX, hideY: q.hideY, letter: lettered });
      for (let c = 0; c < cols; c++) {
        LM[c] = Math.max(0, ...cells.filter((q) => q.c === c).map((q) => q.m.l));
        RM[c] = Math.max(0, ...cells.filter((q) => q.c + q.w - 1 === c).map((q) => q.m.r));
      }
      rows.forEach((_, r) => {
        TM[r] = Math.max(0, ...cells.filter((q) => q.r === r).map((q) => q.m.t));
        BM[r] = Math.max(0, ...cells.filter((q) => q.r + q.h - 1 === r).map((q) => q.m.b));
      });
      const free = width - LM.reduce((a, b) => a + b, 0) - RM.reduce((a, b) => a + b, 0) - gapX * (cols - 1),
        whole = weightOf.reduce((a, b) => a + b, 0);
      for (let c = 0; c < cols; c++) W[c] = Math.max(20, (free * weightOf[c]) / whole);
      const tallest = rows.map(
          (_, r) => Math.max(0, ...cells.filter((q) => q.r === r && q.h === 1).map((q) => natural(q, spanW(q)))) || 160
        ),
        w0 = rows.map((r) => r.weight ?? null);
      const heavy = Math.max(...w0.map((v) => v ?? 1)),
        base = w0.some(Boolean) ? tallest[w0.findIndex((v) => (v ?? 1) === heavy)] : 0;
      rows.forEach((_, r) => {
        H[r] = w0.some(Boolean) ? (base * (w0[r] ?? 1)) / heavy : tallest[r];
      });
    }
    const left = (c) =>
      LM.slice(0, c + 1).reduce((a, b) => a + b, 0) +
      RM.slice(0, c).reduce((a, b) => a + b, 0) +
      W.slice(0, c).reduce((a, b) => a + b, 0) +
      gapX * c;
    // A numeric color has a ramp as its key, above the plots.
    // legend "none" in a look hides the color scale and the size key with the key; "bottom" puts them under the plots.
    const keyless = look.on && look.legend === 'none',
      under = look.on && look.legend === 'bottom';
    const ramps = keyless ? [] : [...fig.heat.values()].filter((h) => h.keyed),
      sizer =
        !keyless &&
        all
          .flatMap((p) => p.layers)
          .find(
            (l) =>
              l.type === 'points' && l.size && l.size.fixed === undefined && l.items?.length && l.opt.legend !== false
          ),
      rmax = size * 0.75;
    const sizeKey =
      sizer &&
      (() => {
        const far = Math.max(...sizer.items.map((it) => it.size ?? 0)),
          nice = (v) => Number(v.toPrecision(v >= 10 ? 2 : 1));
        if (!(far > 0)) return null;
        const items = [...new Set([nice(far / 4), nice(far / 2), nice(far)])]
            .filter((v) => v > 0)
            .map((v) => ({ text: say(v), r: Math.max(2.5, Math.sqrt(v / far) * size * 0.75) })),
          title = bare(sizer.size.col ?? 'size');
        return {
          title,
          items,
          w:
            (title ? C.widthOf(title, size) + 10 : 0) +
            items.reduce((t, it) => t + it.r * 2 + 16 + C.widthOf(it.text, size), 0),
        };
      })();
    const rampW = (h) =>
      (bare(h.title) ? C.widthOf(bare(h.title), size) + 12 : 0) +
      C.widthOf(sayAll(h.lo), size) +
      16 +
      Math.min(150, width * 0.26) +
      C.widthOf(sayAll(h.hi) + unitOf(h.title), size);
    const rampEnd = ramps.length ? (ramps.length - 1) * (width / 2) + rampW(ramps.at(-1)) : 0,
      sizeRow = sizeKey && ramps.length && rampEnd + 24 + sizeKey.w > width ? 1 : 0;
    const rowH = Math.max(line, sizeKey ? rmax * 2 + 2 : 0),
      rampRoom = ramps.length || sizeKey ? rowH * (1 + sizeRow) + 8 : 0,
      rampTall = under ? 0 : rampRoom,
      lift = sizeKey ? rmax + 1 + size * 0.35 - size * 0.95 : 0;
    const top = (r) =>
      rampTall +
      TM.slice(0, r + 1).reduce((a, b) => a + b, 0) +
      BM.slice(0, r).reduce((a, b) => a + b, 0) +
      H.slice(0, r).reduce((a, b) => a + b, 0) +
      gapY * r;
    let rx = 0;
    const scales = [];
    for (const h of ramps) {
      scales.push({
        op: 'ramp',
        x: rx,
        y: lift,
        w: Math.min(150, width * 0.26),
        h: size * 0.7,
        title: bare(h.title),
        unit: unitOf(h.title),
        lo: sayAll(h.lo < 0 && h.hi > 0 ? -Math.max(-h.lo, h.hi) : h.lo),
        hi: sayAll(h.lo < 0 && h.hi > 0 ? Math.max(-h.lo, h.hi) : h.hi),
        at: h.log
          ? (t) => heatOf(h)(10 ** (Math.log10(h.lo) + (Math.log10(h.hi) - Math.log10(h.lo)) * t))
          : (t) => heatOf(h)(h.lo < 0 && h.hi > 0 ? (2 * t - 1) * Math.max(-h.lo, h.hi) : h.lo + (h.hi - h.lo) * t),
      });
      rx += width / 2;
    }
    if (sizeKey)
      scales.push({
        op: 'sizes',
        x: sizeRow || !ramps.length ? 0 : rampEnd + 24,
        mid: rmax + 1 + sizeRow * rowH,
        title: sizeKey.title,
        color: L.muted,
        items: sizeKey.items,
      });
    let height = Math.ceil(top(rows.length - 1) + H.at(-1) + BM.at(-1));
    // Under the plots, the scales sit below the lowest axis.
    if (under && rampRoom) {
      for (const o of scales) o.op === 'ramp' ? (o.y += height + 8) : (o.mid += height + 8);
      height += rampRoom + 8;
    }
    ops.push(...scales);
    const words = []; // the boxes of all printed words, for what comes later and for the check
    let drawing = null;
    const push0 = ops.push;
    // A curve or region that lies along the axis line (within 1.5 px of it, end to end) cannot be seen, so it is not counted as drawn.
    const PAIRS = /^M-?[\d.]+ -?[\d.]+(L-?[\d.]+ -?[\d.]+)*Z?$/;
    const onAxis = (o, p) => {
      if (!o.clip || !['line', 'field', 'wash', 'region'].includes(o.op) || !PAIRS.test(o.d ?? '')) return false;
      const n = o.d.match(/-?[\d.]+/g).map(Number);
      if (n.length < 4) return false;
      const ys = n.filter((_, i) => i % 2),
        xs = n.filter((_, i) => !(i % 2)),
        bottom = o.clip[1] + o.clip[3] - 1,
        left = o.clip[0] + 1,
        drawnX = !(p?.ax.x.spec.hide || p?.noX),
        drawnY = !(p?.ax.y.spec.hide || p?.noY);
      return (drawnX && ys.every((v) => v >= bottom - 1.5)) || (drawnY && xs.every((v) => v <= left + 1.5));
    };
    ops.push = function (...a) {
      if (drawing)
        for (const o of a)
          if (
            !o.axis &&
            o.op !== 'names' &&
            (o.op !== 'word' || drawing.type === 'text') &&
            !(o.op === 'shade' && drawing.type !== 'band')
          ) {
            if (onAxis(o, drawing.p)) {
              note(
                `${drawing.as ? `${drawing.type} "${drawing.as}"` : drawing.type}: it lies on the axis line, so it cannot be seen; its values are tiny next to the axis. Give it its own axis (a plot beside), or leave it out.`
              );
              continue;
            }
            drawnBy.set(drawing, (drawnBy.get(drawing) ?? 0) + (o.op === 'points' ? (o.marks?.length ?? 0) : 1));
          }
      return push0.apply(this, a);
    };
    const word = (o) => {
      const lines = [o.text].flat(),
        w = Math.max(...lines.map((t) => C.widthOf(t, o.size))),
        h = o.size * 1.05 + (lines.length - 1) * o.size * S.type.lineHeight,
        x0 = o.anchor === 'end' ? o.x - w : o.anchor === 'middle' ? o.x - w / 2 : o.x;
      // A turned word reads upward from (x, y): "start" begins there, "end" ends there, "middle" is centered on it.
      // Turned, the box runs from the tops of the letters to their descenders, and to the baseline when there are none.
      const up = o.anchor === 'start' ? w : o.anchor === 'end' ? 0 : w / 2,
        low = /[gjpqyQ,;()[\]{}|@$µ]/.test([o.text].flat().join('')) ? 0.25 : 0.05;
      o.box = o.turned
        ? [o.x - o.size * 0.8, o.y - up, o.x + o.size * low, o.y + w - up]
        : [x0, o.y - o.size * 0.82, x0 + w, o.y - o.size * 0.82 + h];
      words.push(o);
      ops.push({ op: 'word', ...o });
      return o;
    };

    const place = (p, rect, o = {}) => {
      const { x: X, y: Y } = p.ax,
        plot = { left: rect.x, right: rect.x + rect.w, top: rect.y, bottom: rect.y + rect.h };
      const dx = (view?.x && o.main && X.kind !== 'names' && view.x) || X.domain,
        dy0 = (view?.y && o.main && Y.kind !== 'names' && view.y) || Y.domain;
      const lx = look.on && o.main ? look.axis('x') : null,
        ly = look.on && o.main ? look.axis('y') : null,
        fit = (ax, d, a) =>
          !a || ax.kind === 'names' ? d : [a.min != null ? ax.to(a.min) : d[0], a.max != null ? ax.to(a.max) : d[1]];
      const cat = p.cat,
        val = cat === 'x' ? 'y' : 'x',
        state = { dx: fit(X, dx, lx), dy: fit(Y, dy0, ly) };
      const scale = (ax, k) => {
        const [a, b] =
            k === 'x'
              ? [plot.left, plot.right]
              : ax.kind === 'names'
                ? [plot.top, plot.bottom]
                : [plot.bottom, plot.top],
          turn = ax.spec.reverse ? [b, a] : [a, b];
        if (ax.kind === 'names') return (v) => turn[0] + ((ax.to(v) + 0.5) / ax.names.length) * (turn[1] - turn[0]);
        return (v) => {
          const d = k === 'x' ? state.dx : state.dy;
          return turn[0] + ((ax.to(v) - d[0]) / (d[1] - d[0])) * (turn[1] - turn[0]);
        };
      };
      const x = scale(X, 'x'),
        y = scale(Y, 'y'),
        band = cat ? (cat === 'x' ? rect.w : rect.h) / p.ax[cat].names.length : 0;
      const at = { plot, x, y, band, p };
      // A look's gap sets the share of its room a bar takes, and the widest bar grows or shrinks with it: with no gap,
      // bars meet. A width the layer gives wins.
      const spaced = look.on && look.look?.gap != null,
        barShare = spaced ? look.gap(M.bar) : M.bar,
        barMost = !spaced ? M.barMax : barShare >= 1 ? Infinity : (M.barMax * barShare) / M.bar;
      // Where one group stands in the band of its name, and how wide it may be.
      const slot = (l, it) => {
        const groups = p.beside && it.g !== undefined && l.dodged ? p.beside : null,
          n = groups?.length ?? 1,
          wide = l.opt.width,
          share = l.type === 'box' ? M.box : barShare,
          most = l.type === 'box' ? M.boxMax : barMost,
          full = Math.min(
            band * (typeof wide === 'number' ? wide : share),
            (typeof wide === 'number' ? Infinity : most) * n
          );
        const each = full / n,
          c0 = (cat === 'x' ? x : y)(it[cat]) + (l.opt.shift ?? 0) * band * (cat === 'y' ? 1 : 1);
        return {
          c: groups ? c0 - full / 2 + each * (groups.indexOf(it.g) + 0.5) : c0,
          w: each - (n > 1 ? M.barGap : 0),
        };
      };
      // Brackets need room over the marks under them: the value axis grows until they fit, without new ticks.
      const braces = p.layers.filter((l) => l.type === 'bracket'),
        placedBraces = [];
      if (braces.length && cat) {
        const V = val === 'y' ? Y : X,
          tops = new Map(),
          dk = val === 'y' ? 'dy' : 'dx',
          pad = M.points[0].diameter / 2 + 4,
          text = size * 0.95;
        for (const l of p.layers)
          for (const it of l.items ?? []) {
            if (!['bars', 'points', 'errors', 'box'].includes(l.type)) continue;
            const s = slot(l, it),
              key = Math.round(s.c),
              v = Math.max(
                ...[it.hi, it.span?.[1], ...[it[val]].flat()].filter((q) => typeof q === 'number').map(V.to)
              );
            tops.set(key, Math.max(tops.get(key) ?? -Infinity, v));
          }
        const seat = (e, of) => {
          const name = e[0],
            it = {
              [cat]: name,
              g: e[1] !== undefined ? String(e[1]) : p.beside?.includes(String(name)) ? String(name) : undefined,
            };
          if (Number.isNaN(p.ax[cat].to(name)))
            stop(`bracket: "${name}" is not on the axis. It has ${listed(p.ax[cat].names)}.`);
          if (e[1] !== undefined && !p.beside?.includes(String(e[1])))
            stop(
              `bracket: "${e[1]}" is not a group beside another here${p.beside ? `. The groups are ${listed(p.beside)}` : ''}.`
            );
          const l = p.layers.find((q) => q.type === 'bars' || q.type === 'box') ?? {
            opt: {},
            type: 'points',
            dodged: true,
          };
          return slot(l, it).c;
        };
        const list = braces
          .map((b) => {
            const [a, c] = [seat(b.a), seat(b.b)].sort((q, r) => q - r);
            return { b, a, c };
          })
          .sort((q, r) => q.c - q.a - (r.c - r.a));
        const base = state[dk][1],
          d0 = state[dk][0];
        V.cap = base;
        const go = () => {
          const done = [];
          let high = Infinity;
          const len = val === 'y' ? rect.h : rect.w,
            px = (v) => ((v - d0) / (state[dk][1] - d0)) * len; // distance from the axis
          for (const q of list) {
            const under =
              Math.max(...[...tops].filter(([c]) => c >= q.a - 2 && c <= q.c + 2).map(([, v]) => px(v)), 0) + pad + 4;
            let at2 = under;
            for (let moved = true, turns = 0; moved && turns <= done.length; turns++) {
              moved = false;
              for (const d of done)
                if (d.a <= q.c + 3 && d.c >= q.a - 3 && Math.abs(d.at - at2) < text + 9 - 1e-6) {
                  at2 = d.at + text + 9;
                  moved = true;
                }
            }
            done.push({ ...q, at: at2 });
            high = Math.min(high, len - at2 - text - 1);
          }
          return [done, high];
        };
        let [done, high] = go();
        for (let i = 0; i < 12 && high < 0; i++) {
          const len = val === 'y' ? rect.h : rect.w;
          state[dk] = [d0, d0 + ((state[dk][1] - d0) * len) / Math.max(len * 0.3, len + high - 1)];
          [done, high] = go();
        }
        placedBraces.push(...done);
      }
      // A count written under a bar that falls below zero needs a line of room under the lowest such bar, inside the plot,
      // since under the plot is the x axis line. The value axis grows down until it fits.
      if (
        cat === 'x' &&
        Y.kind === 'number' &&
        !Y.log &&
        countsOnBars(p) &&
        Y.spec.domain?.[0] == null &&
        ly?.min == null &&
        !(view?.y && o.main)
      ) {
        const yOf = (l) => l.opt.y ?? p.base.y,
          written = p.layers.filter((l) => l.type === 'text' && l.opt.dy == null).map(yOf),
          low = Math.min(
            ...p.layers
              .filter((l) => l.type === 'bars' && !l.y?.ends && !l.opt.stack && written.includes(yOf(l)))
              .flatMap((l) => l.items.map((it) => Y.to(it.y)))
              .filter(Number.isFinite)
          ),
          [d0, d1] = state.dy,
          r = (size * 1.05 + 8) / rect.h;
        if (low < 0 && r < 0.5 && ((low - d0) / (d1 - d0)) * rect.h < size * 1.05 + 8)
          state.dy = [(low - r * d1) / (1 - r), d1];
      }
      at.state = state;
      // ── the axes
      const A2 = { x: { ...X, domain: state.dx }, y: { ...Y, domain: state.dy } };
      const noX = X.spec.hide || p.noX,
        noY = Y.spec.hide || p.noY,
        tx = X.kind === 'names' ? null : ticksOf(A2.x, rect.w, ts),
        ty = Y.kind === 'names' ? null : ticksOf(A2.y, rect.h, ts);
      const ink = { stroke: L.ink, width: A.line };
      const inkX = !noX,
        inkY = !noY,
        ticksBack = ops.length;
      at.inkX = inkX;
      at.inkY = inkY;
      if (!tickStyle.hidden) {
        if (!noY)
          (Y.kind === 'names'
            ? Y.names.map((n, i) => ({ v: n, text: C.wrap(n, Math.min(width * 0.36, 220), ts).lines }))
            : ty.map((t) => ({ ...t, v: Y.back(t.v) }))
          ).forEach((t) => {
            const py = y(t.v),
              n = [t.text].flat();
            if (py < plot.top - 1 || py > plot.bottom + 1) return;
            ops.push({ op: 'line', axis: 1, d: `M${plot.left - A.tick} ${py}H${plot.left}`, ...ink });
            if (!o.hideY)
              word({
                text: n,
                x: plot.left - A.tick - A.tickGap,
                y: py + ts * 0.35 - ((n.length - 1) / 2) * ts * S.type.lineHeight,
                anchor: 'end',
                size: ts,
                color: tickStyle.color,
                italic: Y.spec.italic,
                role: 'tick',
              });
          });
        if (!noX && X.kind === 'names') {
          const a = crossed(X, rect.w, o.l ?? 14, o.r ?? 2),
            off = plot.left - a.plot.left;
          X.names.forEach((n, i) => {
            const px = x(n);
            ops.push({ op: 'line', axis: 1, d: `M${px} ${plot.bottom}V${plot.bottom + A.tick}`, ...ink });
            if (o.hideX) return;
            const lines = a.xTicks.text[i];
            if (lines.length)
              word({
                text: lines,
                x: a.xTicks.at && !X.spec.reverse ? a.xTicks.at[i] + off : px,
                y: plot.bottom + A.tick + A.tickGap + ts * 0.78 + (a.xTicks.dodge?.[i] ?? 0) * line,
                anchor: 'middle',
                size: ts,
                color: tickStyle.color,
                italic: X.spec.italic,
                role: 'tick',
                tick: 'x',
              });
          });
          if (a.xTicks.every > 1 && !o.hideX)
            note(
              `At ${width}px only every ${a.xTicks.every === 2 ? 'second' : a.xTicks.every === 3 ? 'third' : `${a.xTicks.every}th`} x name is printed.`
            );
        } else if (!noX)
          tx.forEach((t) => {
            const px = x(X.back(t.v));
            ops.push({ op: 'line', axis: 1, d: `M${px} ${plot.bottom}V${plot.bottom + A.tick}`, ...ink });
            if (!o.hideX) {
              const half = textW(t.text) / 2;
              word({
                text: t.text,
                x: Math.max(half, Math.min(width - half, px)),
                y: plot.bottom + A.tick + A.tickGap + ts * 0.78,
                anchor: 'middle',
                size: ts,
                color: tickStyle.color,
                role: 'tick',
                tick: 'x',
              });
            }
          });
      }
      const head = look.on ? look.style('axis', null, { size, color: L.ink }) : { size, color: L.ink };
      const xt = noX || o.hideX || head.hidden || o.span?.x === 'none' ? null : titled(X),
        yt = noY || o.hideY || head.hidden || o.span?.y === 'none' ? null : titled(Y),
        sx = Array.isArray(o.span?.x) ? o.span.x : [plot.left, plot.right],
        sy = Array.isArray(o.span?.y) ? o.span.y : [plot.top, plot.bottom],
        mid = (t, a, b, room) => {
          const half = C.widthOf(t, size) / 2;
          return Math.max(half, Math.min(room - half, (a + b) / 2));
        };
      if (xt) {
        const n = C.wrap(xt, rect.w + (o.l ?? 0), size).lines;
        n.forEach((t, i) =>
          word({
            text: t,
            x: mid(t, sx[0], sx[1], width),
            y: plot.bottom + (o.b ?? 0) - size * 0.28 - (n.length - 1 - i) * line,
            anchor: 'middle',
            size: head.size,
            color: head.color,
            role: 'axis',
          })
        );
      }
      if (yt && p.flatY)
        word({
          text: yt,
          x: plot.left - A.tick - A.tickGap - (p.tickW ?? 0) - A.titleGap,
          y: (sy[0] + sy[1]) / 2 + size * 0.35,
          anchor: 'end',
          size: head.size,
          color: head.color,
          role: 'axis',
        });
      else if (yt) {
        const n = C.wrap(yt, rect.h + 40, size).lines;
        n.forEach((t, i) =>
          word({
            text: t,
            x: plot.left - (o.l ?? 0) + size * 0.82 + i * line,
            y: mid(t, sy[0], sy[1], height),
            anchor: 'middle',
            turned: true,
            size: head.size,
            color: head.color,
            role: 'axis',
          })
        );
      }
      // grid: true in a look draws a hairline at each number tick, under the marks.
      if (look.on && look.grid === true) {
        const hair = { op: 'line', axis: 1, grid: 1, stroke: L.hairline, width: A.zero || 1 };
        if (ty && !noY)
          for (const t of ty) {
            const py = y(Y.back(t.v));
            if (py > plot.top + 0.5 && py < plot.bottom - 0.5) ops.push({ ...hair, d: `M${plot.left} ${py}H${plot.right}` });
          }
        if (tx && !noX)
          for (const t of tx) {
            const px = x(X.back(t.v));
            if (px > plot.left + 0.5 && px < plot.right - 0.5) ops.push({ ...hair, d: `M${px} ${plot.top}V${plot.bottom}` });
          }
      }
      if (inkX || inkY)
        ops.push({
          op: 'line',
          axis: 1,
          frame: 1,
          d:
            inkX && inkY
              ? `M${plot.left} ${plot.top}V${plot.bottom}H${plot.right}`
              : inkY
                ? `M${plot.left} ${plot.top}V${plot.bottom}`
                : `M${plot.left} ${plot.bottom}H${plot.right}`,
          ...ink,
        });
      for (const k of ['x', 'y']) {
        const ax = p.ax[k],
          d = k === 'x' ? state.dx : state.dy;
        if (
          ax.kind === 'number' &&
          !ax.log &&
          d[0] < 0 &&
          d[1] > 0 &&
          (p.layers.some((l) => l.type === 'bars' && cat && cat !== k) || ax.spec.zero)
        )
          ops.push({
            op: 'line',
            axis: 1,
            d: k === 'y' ? `M${plot.left} ${y(0)}H${plot.right}` : `M${x(0)} ${plot.top}V${plot.bottom}`,
            stroke: L.ink,
            width: A.zero,
            opacity: 0.28,
          });
      }
      const axesInfo = {
        plot,
        x,
        y,
        band,
        names: !!cat,
        yNames: Y.kind === 'names',
        xd: state.dx,
        yd: state.dy,
        warped: X.log || Y.log || X.kind === 'date' || !!X.spec.reverse || !!Y.spec.reverse,
        xTicks: {},
        yTicks: { text: [] },
      };
      at.info = axesInfo;

      // ── the layers
      const cut = (v, a, b) => Math.max(a, Math.min(b, v)),
        inX = (v) => v >= plot.left - 1 && v <= plot.right + 1,
        inY = (v) => v >= plot.top - 1 && v <= plot.bottom + 1;
      // A rule or band at a value its axis has no place for: on names, the names it could have meant.
      const unplaced = (l, k, u) =>
        note(
          p.ax[k].kind === 'names'
            ? `${l.type}: ${JSON.stringify(u)} is not a name on the ${k} axis (${listed(p.ax[k].names, 6)}), so it is not drawn.`
            : `${l.type}: ${JSON.stringify(u)} has no place on the ${k} axis.`
        );
      const own = [],
        segments = [],
        // The edges of areas, curves and ellipses, and the ends of links with the way each points, for the placer below.
        edges = [],
        tips = [],
        chain = (pts) =>
          pts.slice(1).map((q, i) => [
            { x: pts[i][0], y: pts[i][1] },
            { x: q[0], y: q[1] },
          ]),
        seats = new Map(),
        outside = new Map(),
        flat = new Map(),
        lost = (l, k) => {
          const o = outside.get(l) ?? outside.set(l, { n: 0, x: 0, y: 0 }).get(l);
          o.n++;
          o[k]++;
        },
        boxes = [],
        // A line or area runs past a domain the script set: the part past it is cut, and the receipt says so.
        cutBy = (l, pts) => {
          for (const [px, py] of pts)
            if (!inX(px) && p.ax.x.spec.domain) lost(l, 'x');
            else if (!inY(py) && p.ax.y.spec.domain) lost(l, 'y');
        };
      const mark = (m) => {
        m.axes = axesInfo;
        own.push(m);
        return m;
      };
      // The placer. A word a script or a rule places stands where it crosses nothing: no drawn point, line, edge of an area
      // or curve, and no other word. Points and lines go in a grid the first time a word asks, once every layer is drawn.
      const CELL = 32;
      let grid = null;
      const cellsOf = (b, f) => {
        for (let i = Math.floor(b[0] / CELL); i <= Math.floor(b[2] / CELL); i++)
          for (let j = Math.floor(b[1] / CELL); j <= Math.floor(b[3] / CELL); j++) f(i + ',' + j);
      };
      const gridOf = () => {
        if (grid) return grid;
        grid = new Map();
        const add = (b, v) => cellsOf(b, (k) => (grid.get(k) ?? grid.set(k, []).get(k)).push(v));
        for (const m of own)
          if (!m.box && !m.soft && Number.isFinite(m.x) && Number.isFinite(m.y)) {
            const r = m.r ?? 3;
            add([m.x - r, m.y - r, m.x + r, m.y + r], m);
          }
        for (const q of [...segments, ...edges])
          if (q.every((v) => Number.isFinite(v.x) && Number.isFinite(v.y)))
            add(
              [Math.min(q[0].x, q[1].x), Math.min(q[0].y, q[1].y), Math.max(q[0].x, q[1].x), Math.max(q[0].y, q[1].y)],
              q
            );
        return grid;
      };
      // How many points and lines a box crosses, kept `gap` px from lines and `near` px from points.
      // A line through a word strikes it out, so a line counts for more than a point behind it when nothing is clear.
      const crossing = (b, gap = 2, near = gap, lineCost = 1) => {
        const seen = new Set();
        let n = 0;
        cellsOf([b[0] - gap, b[1] - gap, b[2] + gap, b[3] + gap], (k) => {
          for (const v of gridOf().get(k) ?? []) {
            if (seen.has(v)) continue;
            seen.add(v);
            const r = (v.r ?? 3) + near;
            if (Array.isArray(v)) n += C.crosses(b, v, gap) ? lineCost : 0;
            else if (v.x + r > b[0] && v.x - r < b[2] && v.y + r > b[1] && v.y - r < b[3]) n++;
          }
        });
        return n;
      };
      // Inside the plot, off its axis lines; a word may reach into the margin on the right where no side plot stands.
      const roomRight = (p.sides ?? []).some((q) => q.where === 'right') ? 0 : Math.max(0, (o.r ?? 0) - 2),
        inPlot = (b) =>
          b[0] >= plot.left + 2 &&
          b[2] <= plot.right + roomRight - 1 &&
          b[1] >= plot.top - 2 &&
          b[3] <= plot.bottom - 2 &&
          !(at.reserved ?? []).some((q) => meets(q, b));
      // The places a word may take around its point (ax, ay), three steps out in eight directions, nearest to where the
      // script put it (its center gx, gy) first. Below counts as farther, unless the script moved the word down: a word
      // under its point reads as the name of what is under it. A word at the end of a link stands past its tip, along it.
      const DIRS = [
        [0, -1],
        [1, 0],
        [0, 1],
        [-1, 0],
        [1, -1],
        [-1, -1],
        [1, 1],
        [-1, 1],
      ];
      const placesAround = (ax, ay, w, s, [gx, gy] = [ax, ay], down = false) => {
        // A place that would cross the plot's side is slid back inside it.
        const h = s * 1.05,
          lo = plot.left + 2 + w / 2,
          hi = plot.right + roomRight - 1 - w / 2,
          at = (x0, cy) => {
            const cx = lo <= hi ? Math.min(hi, Math.max(lo, x0)) : x0;
            return {
              x: cx,
              y: cy - h / 2 + s * 0.82,
              anchor: 'middle',
              size: s,
              box: [cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2],
            };
          },
          dot = own.find((m) => !m.box && !m.soft && Math.abs(m.x - ax) < 1 && Math.abs(m.y - ay) < 1),
          r = dot ? (dot.r ?? 3) : 0,
          out = [];
        const tip = tips.find((t) => Math.abs(t.x - ax) < 1.5 && Math.abs(t.y - ay) < 1.5);
        if (tip) {
          const d = 4 + (tip.head ? s * 0.4 : 0) + (Math.abs(tip.ux) * w) / 2 + (Math.abs(tip.uy) * h) / 2;
          out.push(at(ax + tip.ux * d, ay + tip.uy * d));
        }
        const ring = [];
        for (const g of [4, 4 + s / 2, 4 + s])
          for (const [ux, uy] of DIRS) {
            const cx = ux ? ax + ux * (g + r + w / 2) : gx,
              cy = uy ? ay + uy * (g + r + h / 2) : gy,
              far = (uy > 0) !== down && uy !== 0 ? 1.2 * s : 0;
            ring.push([Math.hypot(cx - gx, cy - gy) + far, at(cx, cy)]);
          }
        // Then a line or two farther above or below, for a long word where every near place crosses a curve.
        const farther = [];
        for (const g of [4 + 2 * s, 4 + 3 * s])
          for (const uy of [-1, 1]) {
            const cy = ay + uy * (g + r + h / 2);
            farther.push([Math.abs(cy - gy) + ((uy > 0) !== down ? 1.2 * s : 0), at(gx, cy)]);
          }
        const near = (q) => q.sort((a, b) => a[0] - b[0]).map((v) => v[1]);
        return [...out, ...near(ring), ...near(farther)];
      };
      // A layer's own opacity is where its marks start; a look may change it from there.
      const faded = (l, base) => (l.opt?.opacity != null ? { ...base, opacity: l.opt.opacity } : base);
      const styled = (l, it, base) => (look.on ? look.style(l.mark, it.k, faded(l, base)) : faded(l, base));
      const called = (p2, it) => {
        const g = it.g,
          c = cat ? it[cat] : null,
          n = it.name ?? (c != null ? named(c) : null);
        return [...new Set([n, g].filter((v) => v != null).map(String))].join(', ');
      };
      const told = (it, k) => {
        const ax = p.ax[k],
          v = it[k];
        return Array.isArray(v)
          ? `${say(ax.kind === 'date' ? v[0] : v[0])} to ${say(v[1])}${ax.unit}`
          : `${say(v)}${ax.unit}`;
      };
      const reading = (l, it) =>
        l.hover
          ? String(l.hover.get(it.row, it.i) ?? '')
          : it.value != null
            ? `${it.value}${l.counts ? '' : p.ax[val].unit}`
            : cat
              ? p.ax[val].kind === 'names'
                ? ''
                : told(it, val)
              : `${told(it, 'x')}, ${told(it, 'y')}`;
      const path = (pts) => 'M' + pts.map(([a, b]) => `${a.toFixed(1)} ${b.toFixed(1)}`).join('L');
      const stepped = (pts) => pts.flatMap((q, i) => (i ? [[q[0], pts[i - 1][1]], q] : [q]));
      const clipped = { clip: [plot.left - 1, plot.top - 4, rect.w + 2, rect.h + 5] };
      const groupsOf = (l) => {
        const m = new Map();
        for (const it of l.items) (m.get(it.g) ?? m.set(it.g, []).get(it.g)).push(it);
        return m;
      };
      // One line or area per value of `series` within each color group.
      const seriesOf = (l) => {
        const m = new Map();
        for (const it of l.items) {
          const key = `${it.g ?? ''}\u0000${it.ser}`;
          (m.get(key) ?? m.set(key, []).get(key)).push(it);
        }
        return m;
      };
      const hasErrors = p.layers.some((l) => l.type === 'errors'),
        overBars = p.layers.some((l) => l.type === 'bars' && cat && !l[val]?.ends),
        overBox = p.layers.some((l) => l.type === 'box'),
        dots = p.layers.some((l) => l.type === 'points' && l.items?.length);
      const cursor = !cat && !dots && p.layers.some((l) => ['line', 'area'].includes(l.type) && l.items);
      if (cursor) axesInfo.cursor = true;

      const w0 = words.length,
        inkX0 = at.inkX,
        inkY0 = at.inkY;
      for (const l of p.layers.filter((q) => q.type === 'band')) {
        drawing = l;
        const k = l.x ? 'x' : 'y',
          [a, b] = l[k].map((v) => (k === 'x' ? x : y)(tidy(v))).sort((q, r) => q - r),
          c = l.color ? (literal(l.color) ? hue(l.color) : (toneOf.get(l.color) ?? hue(l.color))) : L.ink;
        const gone = l[k].find((v) => !Number.isFinite((k === 'x' ? x : y)(tidy(v))));
        if (gone !== undefined) {
          unplaced(l, k, gone);
          continue;
        }
        ops.push({
          op: 'shade',
          box:
            k === 'x'
              ? [cut(a, plot.left, plot.right), plot.top, cut(b, plot.left, plot.right), plot.bottom]
              : [plot.left, cut(a, plot.top, plot.bottom), plot.right, cut(b, plot.top, plot.bottom)],
          color: c,
          opacity: l.color ? 0.16 : 0.07,
          under: 1,
        });
      }
      for (const l of p.layers) {
        drawing = l;
        const s0 = (it) => sOf(it.g) ?? shOf(it.sh);
        if (l.type === 'line') {
          const sets = l.fn ? new Map([[l.g, null]]) : l.series ? seriesOf(l) : groupsOf(l);
          for (const [g0, items] of sets) {
            const g = l.series && items ? items[0].g : g0;
            let pts, raw;
            if (l.fn) {
              const [a, b] = fnSpan(p, l, state.dx);
              raw = Array.from({ length: 181 }, (_, i) => X.back(a + ((b - a) * i) / 180));
              pts = raw.map((v) => [x(v), Y.to(l.fn(v)) != null ? y(l.fn(v)) : NaN]);
              const bad = pts.filter((q) => !Number.isFinite(q[1])).length;
              if (bad === pts.length) {
                note(
                  `line: the function gives no number anywhere on the x axis (${say(raw[0])} to ${say(raw.at(-1))}).`
                );
                continue;
              }
              pts = pts.filter((q) => Number.isFinite(q[1]));
            } else {
              const sorted = l.opt.order === 'given' || cat ? items : [...items].sort((q, r) => X.to(q.x) - X.to(r.x));
              pts = sorted.map((it) =>
                l.dodged && cat
                  ? cat === 'x'
                    ? [slot(l, it).c, y(it.y)]
                    : [x(it.x), slot(l, it).c]
                  : [x(it.x), y(it.y)]
              );
              raw = sorted;
              cutBy(l, pts);
            }
            if (l.opt.step) pts = stepped(pts);
            const color = l.fn
                ? l.g !== undefined
                  ? toneOf.get(l.g)
                  : l.lit
                    ? hue(l.lit)
                    : L.ink
                : colorOf(l, items[0]),
              st = look.on
                ? look.style('line', l.units.get(g), faded(l, { color, width: M.line }))
                : faded(l, { color, width: M.line });
            if (st.hidden) continue;
            const dash = dashOf(l.dash?.fixed, l.type);
            // One point is a dot: the line's round end, a little wider (the first frame of an animation has one day).
            const one = pts.length === 1,
              heavy = Math.min(3, l.opt.weight ?? 1);
            if ((l.opt.weight ?? 1) > 3)
              note(`line: weight is times the usual width, at most 3; ${l.opt.weight} is drawn as 3.`);
            ops.push({
              op: 'line',
              d: one ? `M${pts[0][0].toFixed(1)} ${pts[0][1].toFixed(1)}h0.01` : path(pts),
              stroke: L.lineOf(st.color),
              width: (l.ruled ? M.rule : (st.width ?? M.line)) * heavy * (one ? 2.2 : 1),
              dash: one ? undefined : (st.dash ?? dash),
              opacity: st.opacity ?? (l.series ? 0.5 : undefined),
              s: sOf(g),
              round: 1,
              ...clipped,
            });
            if (!l.series)
              segments.push(
                ...pts.slice(1).map((q, i) => [
                  { x: pts[i][0], y: pts[i][1] },
                  { x: q[0], y: q[1] },
                ])
              );
            else edges.push(...chain(pts));
            if (!l.fn) {
              const silent =
                l.series || (dots && p.layers.some((q) => q.type === 'points' && q.items?.length && q.t === l.t));
              if (!silent)
                raw.forEach((it) => {
                  if (inX(x(it.x)) && inY(y(it.y)))
                    mark({
                      x: x(it.x),
                      y: y(it.y),
                      r: 3,
                      s: sOf(g),
                      color: st.color,
                      value: l.hover ? reading(l, it) : told(it, 'y'),
                      name: g ?? (cat ? called(p, it) : undefined),
                      at: `${cat ? '' : `${bare(titled(X) ?? '')} `}${say(it.x)}${X.unit}`.trim(),
                      soft: 1,
                    });
                });
              if (endsOn && g !== undefined && !l.series) {
                const e = pts.at(-1);
                (at.ends ??= []).push({
                  name: look.called(g),
                  y: e[1],
                  x: e[0],
                  color: st.color,
                  s: sOf(g),
                  i: l.units.get(g),
                });
              }
            }
          }
        } else if (l.type === 'area') {
          const sets = l.series ? seriesOf(l) : groupsOf(l),
            range = !!l.y?.ends;
          for (const [g0, items] of [...sets].reverse()) {
            const g = l.series ? items[0].g : g0,
              who = l.series ? [g, items[0].ser].filter((v) => v != null).join(', ') : g;
            const sorted = [...items].sort((q, r) => X.to(q.x) - X.to(r.x)),
              hold = (v) => cut(v, plot.top, plot.bottom),
              color = colorOf(l, items[0]),
              st = look.on ? look.style('area', l.units.get(g), faded(l, { color })) : faded(l, { color });
            if (st.hidden) continue;
            cutBy(
              l,
              sorted.map((it) => [x(it.x), y(range ? it.y[1] : (it.span?.[1] ?? it.y))])
            );
            let hi = sorted.map((it) => [x(it.x), hold(y(range ? it.y[1] : (it.span?.[1] ?? it.y)))]),
              lo = sorted.map((it) => [
                x(it.x),
                hold(y(range ? it.y[0] : (it.span?.[0] ?? Math.max(0, Y.back(state.dy[0]))))),
              ]);
            if (l.opt.step) {
              hi = stepped(hi);
              lo = stepped(lo);
            }
            edges.push(...chain(hi), ...(range ? chain(lo) : []));
            ops.push({
              op: range ? 'wash' : l.opt.stack ? 'region' : 'field',
              d: path([...hi, ...lo.reverse()]) + 'Z',
              top: path(hi),
              color: st.color,
              opacity: st.opacity,
              s: sOf(g),
              ...clipped,
            });
            if (!range)
              sorted.forEach((it, i) =>
                mark({
                  x: x(it.x),
                  y: hold(y(it.span?.[1] ?? it.y)),
                  r: 3,
                  s: sOf(g),
                  color: st.color,
                  value: `${say(it.own ?? it.y)}${l.opt.stack === 'share' ? '%' : Y.unit}`,
                  name: who,
                  at: `${bare(titled(X) ?? '')} ${say(it.x)}${X.unit}`.trim(),
                  soft: 1,
                })
              );
          }
        } else if (l.type === 'bars' || l.type === 'hist') {
          for (const it of l.items) {
            const color = colorOf(l, it),
              st = styled(l, it, { color });
            if (st.hidden) continue;
            // A bar that falls below zero ends at its bottom: a count is written under that end.
            let b,
              falls = false;
            const ends = (k) => [it[k]].flat().map(k === 'x' ? x : y);
            if (l.type === 'hist' || (!cat && (l.x?.ends || l.y?.ends))) {
              const ex =
                  l.x?.ends || l.type === 'hist'
                    ? ends('x')
                    : l.y?.ends && typeof it.x === 'number' && X.kind === 'number'
                      ? [x(Math.max(0, X.back(state.dx[0]))), x(it.x)]
                      : null,
                ey =
                  l.y?.ends || l.type === 'hist'
                    ? ends('y')
                    : l.x?.ends && typeof it.y === 'number' && Y.kind === 'number'
                      ? [y(it.y), y(Math.max(0, Y.back(state.dy[0])))]
                      : null,
                thick = size * 0.9 * (l.opt.width ?? 1);
              // A bar across x on a number y axis fills from 0 to its y, so at y 0 it has no height (and across y, at x 0).
              const k0 = !l.y?.ends && ey ? 'y' : !l.x?.ends && ex && l.type !== 'hist' ? 'x' : null;
              if (k0 && Math.abs((k0 === 'y' ? ey : ex)[0] - (k0 === 'y' ? ey : ex)[1]) < 0.5)
                flat.set(l, { k: k0, n: (flat.get(l)?.n ?? 0) + 1 });
              b = [
                ex?.[0] ?? x(it.x) - thick / 2,
                ey?.[1] ?? y(it.y) - thick / 2,
                ex?.[1] ?? x(it.x) + thick / 2,
                ey?.[0] ?? y(it.y) + thick / 2,
              ];
            } else if (!cat) {
              const step = Math.min(
                  ...[...new Set(l.items.map((q) => x(q.x)))]
                    .sort((q, r) => q - r)
                    .map((v, i, a) => (i ? v - a[i - 1] : Infinity))
                ),
                w = Math.min(barMost, (Number.isFinite(step) ? step : rect.w / 4) * barShare);
              b = [x(it.x) - w / 2, y(it.y), x(it.x) + w / 2, y(Math.max(0, Y.back(state.dy[0])))];
            } else {
              const q = slot(l, it),
                v =
                  it.span ??
                  (l[val]?.ends
                    ? it[val]
                    : [p.ax[val].log ? p.ax[val].back(state[val === 'x' ? 'dx' : 'dy'][0]) : 0, it[val]]),
                to = v.map(val === 'x' ? x : y);
              falls = cat === 'x' && to[1] > to[0];
              b =
                cat === 'x'
                  ? [q.c - q.w / 2, to[1], q.c + q.w / 2, to[0]]
                  : [to[0], q.c - q.w / 2, to[1], q.c + q.w / 2];
            }
            b = [Math.min(b[0], b[2]), Math.min(b[1], b[3]), Math.max(b[0], b[2]), Math.max(b[1], b[3])];
            if (
              b[2] < plot.left - 0.5 ||
              b[0] > plot.right + 0.5 ||
              b[3] < plot.top - 0.5 ||
              b[1] > plot.bottom + 0.5
            ) {
              lost(l, b[2] < plot.left - 0.5 || b[0] > plot.right + 0.5 ? 'x' : 'y');
              continue;
            }
            b = [
              cut(b[0], plot.left, plot.right),
              cut(b[1], plot.top, plot.bottom),
              cut(b[2], plot.left, plot.right),
              cut(b[3], plot.top, plot.bottom),
            ];
            if (l[val]?.ends || (!cat && l.x?.ends))
              if (b[2] - b[0] < 2) {
                const m = (b[0] + b[2]) / 2;
                b[0] = m - 1;
                b[2] = m + 1;
              }
            const m = mark({
              x: (b[0] + b[2]) / 2,
              y: cat === 'y' ? (b[1] + b[3]) / 2 : b[1],
              box: b,
              s: s0(it),
              color: st.color,
              value:
                l.type === 'hist'
                  ? count(it.n, 'value')
                  : l.opt.stack
                    ? `${say(it.own)}${l.opt.stack === 'share' ? '%' : p.ax[val].unit}`
                    : reading(l, it),
              name:
                l.type === 'hist'
                  ? `${say(it.span[0])} to ${say(it.span[1])}${p.ax[l.val === 'y' ? 'x' : 'y'].unit}${it.g ? `, ${it.g}` : ''}`
                  : called(p, it) + (it.n ? `, n = ${it.n}` : ''),
            });
            ops.push({
              op: 'bar',
              box: b,
              color: st.color,
              st: look.on ? st : undefined,
              opacity: st.opacity,
              s: m.s,
              m,
              flush: l.type === 'hist',
              falls,
            });
            if (cat && !l.opt.stack) seats.set(`${it[cat]}|${it.g ?? ''}`, m);
            boxes.push(b);
            const label =
              l.label?.rule === true
                ? l.opt.stack
                  ? it.last
                    ? say(it.total)
                    : null
                  : say(it[val])
                : l.label?.get
                  ? !l.opt.stack || it.last
                    ? l.label.get(it.row, it.i)
                    : null
                  : typeof l.label?.rule === 'function'
                    ? !l.opt.stack || it.last
                      ? l.label.rule(it.row, it.i)
                      : null
                    : null;
            if (label != null && label !== '' && !namesOff)
              (at.later ??= []).push(() => {
                const t = String(label),
                  w = C.widthOf(t, size),
                  up = cat !== 'y',
                  neg = it[val] < 0;
                const tx = up
                  ? { x: m.x, y: neg ? b[3] + size : b[1] - 5, anchor: 'middle' }
                  : neg
                    ? { x: b[0] - 5, y: m.y + size * 0.35, anchor: 'end' }
                    : { x: b[2] + 5, y: m.y + size * 0.35 };
                if (!up && tx.x + w > width) {
                  tx.x = b[2] - 5;
                  tx.anchor = 'end';
                  tx.color = L.inkOn(L.body(st.color).fill);
                }
                word({ text: t, ...tx, size, color: tx.color ?? L.ink, s: m.s, role: 'value' });
              });
          }
        } else if (l.type === 'box') {
          const sets = new Map();
          for (const it of l.items) {
            const key = `${it[cat] ?? ''}|${it.g ?? ''}`;
            (sets.get(key) ?? sets.set(key, []).get(key)).push(it);
          }
          if (!cat) {
            note('box: one axis must hold names.');
            continue;
          }
          for (const items of sets.values()) {
            const it = items[0],
              b = C.box(items.map((q) => q[val])),
              q = slot(l, it),
              V = val === 'y' ? y : x,
              color = colorOf(l, it),
              st = styled(l, it, { color });
            if (st.hidden) continue;
            const [lo, q1, md, q3, hi] = [b.low, b.q1, b.median, b.q3, b.high].map(V),
              w = q.w,
              seg = (a, c) => (cat === 'x' ? `M${a[0]} ${a[1]}L${c[0]} ${c[1]}` : `M${a[1]} ${a[0]}L${c[1]} ${c[0]}`),
              box = cat === 'x' ? [q.c - w / 2, q3, q.c + w / 2, q1] : [q1, q.c - w / 2, q3, q.c + w / 2];
            const tint = it.g !== undefined && !plainly;
            const m = mark({
              x: (box[0] + box[2]) / 2,
              y: (box[1] + box[3]) / 2,
              box,
              s: sOf(it.g),
              color: st.color,
              weak: 1,
              value: `Median ${say(b.median)}${p.ax[val].unit}`,
              name: `${called(p, { [cat]: it[cat], g: it.g })}, ${say(b.q1)} to ${say(b.q3)}, n = ${items.length}`,
            });
            ops.push({
              op: 'box',
              box,
              whiskers: seg([q.c, lo], [q.c, q1]) + seg([q.c, q3], [q.c, hi]),
              median: seg([q.c - w / 2, md], [q.c + w / 2, md]),
              thin: w < 26,
              color: st.color,
              fill: tint ? null : L.ground,
              tint,
              s: sOf(it.g),
              opacity: st.opacity,
              m,
            });
            boxes.push(box);
            seats.set(`${it[cat]}|${it.g ?? ''}`, m);
          }
        } else if (l.type === 'density') {
          const most = Math.max(...l.items.flatMap((it) => it.curve.map((c) => c[1])));
          for (const it of l.items) {
            const color = colorOf(l, it),
              st = styled(l, it, { color });
            if (st.hidden) continue;
            let d, pts;
            if (cat) {
              const q = slot(l, it),
                room = (typeof l.opt.width === 'number' ? l.opt.width : 0.8) * band,
                side = l.opt.side ?? 'both',
                V = val === 'x' ? x : y,
                dir = side === 'down' || side === 'right' ? 1 : -1;
              const off = (c, k) => q.c + k * 0.5 * (c[1] / most) * room,
                to = (c, o2) =>
                  cat === 'y' ? [cut(V(c[0]), plot.left, plot.right), o2] : [o2, cut(V(c[0]), plot.top, plot.bottom)];
              pts = it.curve.map((c) => to(c, off(c, dir)));
              const back = side === 'both' ? it.curve.map((c) => to(c, off(c, 1))) : it.curve.map((c) => to(c, q.c));
              d = path([...pts, ...back.reverse()]) + 'Z';
            } else {
              pts = it.curve.map((c) => (l.k === 'x' ? [x(c[0]), y(c[1])] : [x(c[1]), y(c[0])]));
              const foot =
                l.k === 'x'
                  ? [
                      [pts.at(-1)[0], plot.bottom],
                      [pts[0][0], plot.bottom],
                    ]
                  : [
                      [plot.left, pts.at(-1)[1]],
                      [plot.left, pts[0][1]],
                    ];
              d = path([...pts, ...foot]) + 'Z';
            }
            edges.push(...chain(pts));
            // Over a histogram a density is its outline only, in ink (or its group's line color), so the bars stay seen.
            if (l.counts && !cat) {
              ops.push({
                op: 'line',
                d: path(pts),
                stroke: it.g !== undefined ? L.lineOf(st.color) : L.ink,
                width: M.line,
                s: sOf(it.g),
                round: 1,
                ...clipped,
              });
              continue;
            }
            ops.push({
              op: 'field',
              d,
              top: null,
              edge: path(pts) + (cat && (l.opt.side ?? 'both') === 'both' ? '' : ''),
              color: st.color,
              opacity: st.opacity,
              see: !cat && l.items.length > 1,
              s: sOf(it.g),
              ...clipped,
            });
          }
        } else if (l.type === 'fit') {
          for (const it of l.items) {
            const color = it.g !== undefined ? colorOf(l, it) : l.lit ? hue(l.lit) : L.ink,
              st = look.on
                ? look.style('line', l.units.get(it.g), faded(l, { color, width: M.line }))
                : faded(l, { color, width: M.line });
            if (st.hidden) continue;
            const pts = it.curve.map((c) => [x(c[0]), y(c[1])]);
            edges.push(...chain(pts));
            ops.push(
              {
                op: 'wash',
                d:
                  path([
                    ...it.curve.map((c) => [x(c[0]), y(c[3])]),
                    ...it.curve.map((c) => [x(c[0]), y(c[2])]).reverse(),
                  ]) + 'Z',
                color: st.color,
                opacity: st.opacity,
                s: sOf(it.g),
                ...clipped,
              },
              {
                op: 'line',
                d: path(pts),
                stroke: L.lineOf(st.color),
                width: st.width,
                dash: st.dash,
                opacity: st.opacity,
                s: sOf(it.g),
                round: 1,
                ...clipped,
              }
            );
          }
        } else if (l.type === 'errors') {
          const V = l.val === 'y' ? y : x,
            up = l.val === 'y';
          if ((l.opt.weight ?? 1) > 3)
            note(`errors: weight is times the usual width, at most 3; ${l.opt.weight} is drawn as 3.`);
          for (const it of l.items) {
            const q = cat ? slot(l, it) : { c: up ? x(it.x) : y(it.y), w: 24 },
              lo = cut(V(it.lo), up ? plot.top : plot.left, up ? plot.bottom : plot.right),
              hi = cut(V(it.hi), up ? plot.top : plot.left, up ? plot.bottom : plot.right),
              cap = Math.max(4, Math.min(M.capMax, q.w * (l.opt.width ?? M.cap))) / 2,
              st = styled(l, it, {
                color: overBars || it.g === undefined ? L.ink : toneOf.get(it.g),
                width: M.boxLine * Math.min(3, l.opt.weight ?? 1),
              });
            if (st.hidden) continue;
            const seg = up
              ? `M${q.c} ${lo}V${hi}M${q.c - cap} ${lo}h${2 * cap}M${q.c - cap} ${hi}h${2 * cap}`
              : `M${lo} ${q.c}H${hi}M${lo} ${q.c - cap}v${2 * cap}M${hi} ${q.c - cap}v${2 * cap}`;
            ops.push({
              op: 'line',
              d: seg,
              stroke: L.lineOf(st.color),
              width: st.width ?? M.boxLine,
              opacity: st.opacity,
              s: sOf(it.g),
            });
            const key = cat ? `${it[cat]}|${it.g ?? ''}` : `${it.x}|${it.g ?? ''}`,
              word2 = it.e != null ? ` ± ${say(it.e)}` : null,
              text = (v) => (word2 ? v.replace(/^([^\s%]+)/, `$1${word2}`) : `${v} (${say(it.lo)} to ${say(it.hi)})`);
            const on = seats.get(key);
            if (on && !on.told) {
              on.value = text(on.value);
              on.told = 1;
            } else if (!on) {
              const px = up ? q.c : V(it[l.val]),
                py = up ? V(it[l.val]) : q.c;
              (at.errors ??= []).push({ key, text, px, py, it });
            }
            boxes.push(
              up
                ? [q.c - cap, Math.min(lo, hi), q.c + cap, Math.max(lo, hi)]
                : [Math.min(lo, hi), q.c - cap, Math.max(lo, hi), q.c + cap]
            );
          }
        } else if (l.type === 'points') {
          const base = C.diameter(l.items.length, rect.w < 300 ? 400 : 720),
            sized = l.size && l.size.fixed === undefined,
            far = sized ? Math.max(...l.items.map((it) => it.size ?? 0)) : 0,
            raw = l.mark === 'raw';
          let list = [];
          const crowd =
            cat &&
            !sized &&
            l.items.length > new Set(l.items.map((it) => `${it[cat]}|${it.g ?? ''}`)).size &&
            p.ax[val].kind !== 'names' &&
            !p.layers.some((q) => q.type === 'line' && q.series && q.t === l.t);
          if (crowd) {
            const sets = new Map();
            for (const it of l.items) {
              const key = `${it[cat]}|${it.g ?? ''}`;
              (sets.get(key) ?? sets.set(key, []).get(key)).push(it);
            }
            const V = val === 'y' ? y : x,
              all2 = [...sets.values()].map((s) => [...s].sort((q, r) => q[val] - r[val])),
              seat2 = slot(l, all2[0][0]).w,
              gap = raw && hasErrors && seat2 > 30 ? 12 : 0,
              room =
                (overBox && typeof l.opt.width !== 'number'
                  ? Math.min((band / (p.beside?.length ?? 1)) * M.swarm, seat2 * 1.2)
                  : seat2) - gap;
            const cloud = C.swarm(
                all2.map((s) => s.map((it) => it[val])),
                (v) => V(v),
                room
              ),
              d = raw ? Math.min(7, cloud.diameter) : cloud.diameter;
            all2.forEach((s, k) => {
              const q = slot(l, s[0]);
              cloud.groups[k].forEach((c, j) => {
                const it = s[j],
                  dx = gap ? c.dx + ((Math.sign(c.dx) || (j % 2 ? 1 : -1)) * (gap + d * 0.4)) / 2 : c.dx;
                list.push({ it, x: cat === 'x' ? q.c + dx : c.y, y: cat === 'x' ? c.y : q.c + dx, r: d / 2 });
              });
            });
          } else
            list = l.items.map((it) => {
              const q = cat ? slot(l, it) : null;
              return {
                it,
                x: cat === 'x' ? q.c : x(it.x),
                y: cat === 'y' ? q.c : y(it.y),
                r: sized
                  ? Math.max(2.5, Math.sqrt((it.size ?? 0) / far) * size * 0.75)
                  : typeof l.size?.fixed === 'number'
                    ? l.size.fixed / 2
                    : raw
                      ? 3.5
                      : base / 2,
              };
            });
          list = list.filter((q) => (inX(q.x) && inY(q.y)) || (lost(l, inX(q.x) ? 'y' : 'x'), false));
          if (!cat && l.shape == null && fig.groups.length)
            list.sort((a, b) => (toneOf.get(b.it.g) === L.other) - (toneOf.get(a.it.g) === L.other)); // gray under
          const out = list.map(({ it, x: px, y: py, r }) => {
            const color = colorOf(l, it),
              c = it.g === undefined && l.shape && !l.lit ? L.ink : color,
              form =
                it.sh !== undefined ? (SHAPE_WORDS.includes(it.sh) ? it.sh : fig.formOf(it.sh)) : l.form;
            const m = mark({
              x: px,
              y: py,
              r,
              s: s0(it),
              color: c,
              i: it.k,
              type: l.mark,
              shape: form,
              value: cat && p.ax[val].kind === 'names' ? (it.sh ?? it.g ?? `${it.x}, ${it.y}`) : reading(l, it),
              name: [
                ...new Set(
                  [
                    it.sh !== undefined && p.ax[val ?? 'x'].kind !== 'names' ? it.sh : null,
                    it.name,
                    cat ? called(p, it) : it.g,
                  ]
                    .filter((v) => v != null)
                    .map(String)
                ),
              ].join(', '),
            });
            if (raw || l.opt.open) {
              m.open = true;
              m.dot = { fill: L.ground, stroke: L.lineOf(c), 'stroke-width': 1.1 };
            } else if (c === L.ink) m.dot = { fill: L.ink, stroke: L.ground };
            if (l.opt.opacity != null) m.opacity = l.opt.opacity;
            m.row = it.row;
            m.word0 = it.name != null ? String(it.name) : null;
            m.order = it.i;
            if (!crowd || l.opt.of) {
              const key = `${it[cat ?? 'x']}|${it.g ?? ''}`,
                w = at.errors?.find((e) => e.key === key && !e.used);
              if (w) {
                m.value = cat ? w.text(m.value) : `${told(it, 'x')}, ${w.text(told(it, 'y'))}`;
                w.used = 1;
              } else if (!seats.has(key)) {
                if (!cat) m.value0 = [told(it, 'x'), told(it, 'y')];
                seats.set(key, m);
              }
            }
            return m;
          });
          ops.push({ op: 'points', marks: out, d: base });
          const rule = l.label?.rule ?? (l.label ? 'col' : null);
          if (rule) {
            const says = (m) => {
              const v =
                typeof rule === 'function'
                  ? rule(m.row, m.order)
                  : rule === 'col'
                    ? l.label.get(m.row, m.order)
                    : rule === true || typeof rule === 'number'
                      ? m.word0
                      : null;
              return v === true ? m.word0 : v == null || v === false || v === '' ? null : String(v);
            };
            let picks = out
              .map((m) => {
                const t = says(m);
                return t ? Object.assign(Object.create(m), { name: t, mark0: m }) : null;
              })
              .filter(Boolean);
            if (typeof rule === 'number') picks = picks.slice(0, rule);
            if (!picks.length && out.length)
              note(
                `points: label named nothing. Give points a name: "column", and label: true, a number, a column or row => true.`
              );
            (at.names ??= []).push({ picks, marks: out, most: Math.max(picks.length, 1) });
          }
        } else if (l.type === 'tiles') {
          const nx =
              X.kind === 'names'
                ? rect.w / X.names.length
                : rect.w / Math.max(1, new Set(l.items.map((it) => it.x)).size),
            ny =
              Y.kind === 'names'
                ? rect.h / Y.names.length
                : rect.h / Math.max(1, new Set(l.items.map((it) => it.y)).size),
            gx = nx > 8 ? 2 : nx > 4 ? 1 : 0,
            gy = ny > 8 ? 2 : 1,
            wf = l.opt.width ?? 1,
            hf = typeof l.opt.height === 'number' ? l.opt.height : null,
            labels = [];
          for (const it of l.items) {
            const color = it.warm != null ? heatOf(l.heat)(it.warm) : colorOf(l, it),
              st = styled(l, it, { color });
            if (st.hidden) continue;
            const sx = Array.isArray(it.x) ? it.x.map(x).sort((a, c) => a - c) : null,
              sy = Array.isArray(it.y) ? it.y.map(y).sort((a, c) => a - c) : null;
            const w = sx ? sx[1] - sx[0] : (nx - gx) * wf,
              h = sy ? sy[1] - sy[0] : (ny - gy) * (hf ?? it.high ?? 1),
              cx = sx ? (sx[0] + sx[1]) / 2 : x(it.x),
              cy = sy ? (sy[0] + sy[1]) / 2 : y(it.y),
              b = [cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2];
            const quiet = l.lit && ['light'].includes(lower(l.lit));
            const m = quiet
              ? null
              : mark({
                  x: cx,
                  y: cy,
                  box: b,
                  s: s0(it),
                  color: st.color,
                  value: l.hover
                    ? reading(l, it)
                    : it.warm != null
                      ? `${say(it.warm)}${unitOf(l.heat.title)}`
                      : (it.g ?? ''),
                  name: [it.name ?? it.y, it.x].map(String).join(', '),
                });
            ops.push({
              op: 'tile',
              box: b,
              color: st.color,
              s: m?.s,
              m,
              quiet,
              flat: it.warm != null,
              opacity: st.opacity,
              // The row and the place a word needs to share to be this cell's own (check: words on cells).
              row: it.row,
              key: [it.x, it.y],
            });
            const label =
              l.label?.rule === true ? (it.warm != null ? say(it.warm) : it.g) : l.label?.get?.(it.row, it.i);
            if (label != null && !namesOff) labels.push({ text: String(label), cx, cy, w, color: st.color });
          }
          // A cell's label is printed at the page's size while every one fits, else at the style's smallest size, the
          // same for all; one with no room even then is left out, and the receipt says how many.
          const room = (q, s) => C.widthOf(q.text, s) < q.w - 4,
            small =
              (size / C.textSize(width)) *
              Math.min(...[S.type.text].flat().map((q) => (typeof q === 'number' ? q : q.size))),
            ts = labels.every((q) => room(q, size)) ? size : Math.min(size, small),
            out = labels.filter((q) => !room(q, ts));
          for (const q of labels)
            if (room(q, ts))
              (at.later ??= []).push(() =>
                word({
                  text: q.text,
                  x: q.cx,
                  y: q.cy + ts * 0.35,
                  anchor: 'middle',
                  size: ts,
                  color: L.inkOn(q.color),
                  role: 'value',
                  on: 1,
                })
              );
          if (out.length)
            note(
              `tiles: at ${width}px ${count(out.length, 'label')} of ${labels.length} had no room in ${out.length === 1 ? 'its cell' : 'their cells'} and ${out.length === 1 ? 'is' : 'are'} not printed.`
            );
        } else if (l.type === 'ellipse') {
          for (const it of l.items) {
            const color = colorOf(l, it),
              st = styled(l, it, { color, width: M.line * 0.75 });
            if (st.hidden) continue;
            const ring = it.ring.map(([a, b]) => [x(a), y(b)]);
            edges.push(...chain([...ring, ring[0]]));
            ops.push({
              op: 'line',
              d: path(it.ring.map(([a, b]) => [x(a), y(b)])) + 'Z',
              stroke: L.lineOf(st.color),
              width: (st.width ?? M.line * 0.75) * Math.min(3, l.opt.weight ?? 1),
              dash: st.dash ?? dashOf(l.dash?.fixed, 'ellipse'),
              opacity: st.opacity,
              s: s0(it),
              round: 1,
              ...clipped,
            });
          }
        } else if (l.type === 'links') {
          for (const it of l.items) {
            const xs = [it.x].flat().map(x),
              ys = [it.y].flat().map(y),
              a = [xs[0], ys[0]],
              b = [xs[1] ?? xs[0], ys[1] ?? ys[0]],
              color = it.g !== undefined ? colorOf(l, it) : l.lit ? hue(l.lit) : L.ink,
              st = styled(l, it, { color, width: M.boxLine });
            if (st.hidden) continue;
            if (Math.max(a[0], b[0]) < plot.left || Math.min(a[0], b[0]) > plot.right) {
              lost(l, 'x');
              continue;
            }
            const arrow = l.arrow?.get(it.row, it.i),
              wide = (st.width ?? M.boxLine) * (l.opt.weight ?? 1),
              run = Math.hypot(b[0] - a[0], b[1] - a[1]);
            if (run > 0) {
              const [ux, uy] = [(b[0] - a[0]) / run, (b[1] - a[1]) / run];
              tips.push({ x: b[0], y: b[1], ux, uy, head: !!arrow }, { x: a[0], y: a[1], ux: -ux, uy: -uy });
            }
            let d = `M${a[0]} ${a[1]}L${b[0]} ${b[1]}`;
            if (arrow) {
              const back = arrow === '-' || arrow === -1 || arrow === 'start',
                many = ['+', '-', 1, -1].includes(arrow),
                len = Math.hypot(b[0] - a[0], b[1] - a[1]),
                ux = (b[0] - a[0]) / len,
                uy = (b[1] - a[1]) / len,
                k = many ? size * 0.22 : size * 0.4;
              const tip = (t) => {
                const px = a[0] + ux * t,
                  py = a[1] + uy * t,
                  q = back ? -1 : 1;
                d += `M${px - q * ux * k - uy * k} ${py - q * uy * k + ux * k}L${px} ${py}L${px - q * ux * k + uy * k} ${py - q * uy * k - ux * k}`;
              };
              if (many) {
                const n = Math.floor(len / (size * 1.6));
                for (let i = 1; i <= n; i++) tip((len * i) / (n + 1));
              } else tip(back ? 0 : len);
            }
            ops.push({
              op: 'line',
              d,
              stroke: L.lineOf(st.color),
              width: wide,
              dash: dashOf(l.dash?.fixed, 'links'),
              opacity: st.opacity,
              s: sOf(it.g),
              round: 1,
              ...clipped,
            });
            segments.push([
              { x: a[0], y: a[1] },
              { x: b[0], y: b[1] },
            ]);
          }
        } else if (l.type === 'text') {
          const me = l;
          (at.first ??= []).push(() => {
            drawing = me;
            // Each word with its place in data units, and the bar it stands on when it is written at a bar's top.
            const entries = [];
            for (const it of l.items) {
              const raw = l.text ? tidy(l.text.get(it.row, it.i)) : it.name,
                t = String(typeof raw === 'number' && l.opt.format ? l.opt.format(raw) : (raw ?? ''));
              if (!t) continue;
              const st = styled(l, it, {
                size,
                // A word's own color is held to reading contrast on this ground, as a group's is: dark ink stays readable in dark.
                color: it.g !== undefined ? L.wordOf(colorOf(l, it)) : l.lit ? L.wordOf(hue(l.lit)) : L.ink,
              });
              if (st.hidden) continue;
              const q0 = cat && l.dodged ? slot(l, it).c : null,
                cx =
                  (cat === 'x' && q0 != null ? q0 : x(it.x) + (cat === 'x' ? (l.opt.shift ?? 0) * band : 0)) +
                  (l.opt.dx ?? 0),
                cy =
                  (cat === 'y' && q0 != null ? q0 : y(it.y) + (cat === 'y' ? (l.opt.shift ?? 0) * band : 0)) +
                  (l.opt.dy ?? 0);
              const bar =
                l.opt.dy == null &&
                cat === 'x' &&
                [...ops]
                  .reverse()
                  .find(
                    (o) =>
                      o.op === 'bar' &&
                      o.box[0] <= cx &&
                      o.box[2] >= cx &&
                      Math.abs((o.falls ? o.box[3] : o.box[1]) - cy) < 1.5
                  );
              if (!inX(cx) || !inY(cy)) {
                lost(l, inX(cx) ? 'y' : 'x');
                continue;
              }
              entries.push({ it, t, st, cx, cy, ax: cx - (l.opt.dx ?? 0), ay: cy - (l.opt.dy ?? 0), bar: bar || null });
            }
            // A word at a bar's top sits on it, or just inside when there is no room above. Turned, it reads upward from
            // the bar's top, or downward inside a bar tall enough to hold it. Above the plot there is the room the margins
            // kept for the tallest bar's count (countsOnBars), less a panel's title.
            const room = countsOnBars(p) ? Math.ceil(size * (p.title ? 0.8 : 1.25)) - 1 : 1;
            const spot = (e, level) => {
              const own = e.bar && level.size ? level.size : e.st.size,
                w = C.widthOf(e.t, own);
              if (e.bar?.falls) return under(e, level, own, w);
              if (e.bar && level.turn) {
                const [, top0, , low] = e.bar.box,
                  top = Math.min(top0, plot.bottom - 4),
                  down = /[gjpqyQ,;()[\]{}|@$µ]/.test(e.t) ? 0.25 : 0.05,
                  bx = e.cx + (own * (0.8 - down)) / 2;
                if (top - 4 - w >= plot.top - room)
                  return {
                    x: bx,
                    y: top - 4,
                    anchor: 'start',
                    size: own,
                    turned: true,
                    box: [bx - own * 0.8, top - 4 - w, bx + own * down, top - 4],
                  };
                if (low - top >= w + 8 && e.bar.box[2] - e.bar.box[0] >= own * 0.85)
                  return {
                    x: bx,
                    y: top + 4,
                    anchor: 'end',
                    size: own,
                    turned: true,
                    box: [bx - own * 0.8, top + 4, bx + own * down, top + 4 + w],
                  };
                return null;
              }
              const anchor = l.opt.anchor ?? 'middle',
                // A word on a bar rests on it, at least 4 px above the x axis line when the bar is barely there.
                rest = e.bar && Math.min(e.bar.box[1], plot.bottom - 4),
                above = !e.bar || rest - own * 1.05 >= plot.top - room,
                cy = !e.bar ? e.cy : above ? rest - own * 0.55 : e.bar.box[1] + own * 0.75;
              // Inside its bar a word has to fit in the bar, or it reads as a word on the bar's edge.
              if (!above && (w > e.bar.box[2] - e.bar.box[0] - 4 || e.bar.box[3] - e.bar.box[1] < own * 1.3))
                return null;
              const half = anchor === 'start' ? 0 : anchor === 'end' ? w : w / 2,
                px = Math.max(plot.left + half, Math.min(Math.max(plot.right, width) - (w - half), e.cx));
              // A count stands over its own bar: one that would have to move sideways onto the next bar has no room.
              if (e.bar && Math.abs(px - e.cx) > 0.5) return null;
              return {
                x: px,
                y: cy + own * 0.35,
                anchor,
                size: own,
                box: [px - half, cy - own * 0.5, px - half + w, cy + own * 0.55],
              };
            };
            // A bar below zero mirrors one above it: its count stands 4 px under its end, clear of the bar and at least 4 px
            // above the x axis line, or just inside the end when there is no room under it. Turned, it reads upward and ends
            // 4 px under the end, or starts 4 px inside a bar long enough to hold it.
            const under = (e, level, own, w) => {
              const [l0, zero, r0, end] = e.bar.box,
                floor = plot.bottom - 4;
              if (level.turn) {
                const low = /[gjpqyQ,;()[\]{}|@$µ]/.test(e.t) ? 0.25 : 0.05,
                  bx = e.cx + (own * (0.8 - low)) / 2,
                  box = (a, b) => [bx - own * 0.8, a, bx + own * low, b];
                if (end + 4 + w <= floor)
                  return { x: bx, y: end + 4, anchor: 'end', size: own, turned: true, box: box(end + 4, end + 4 + w) };
                if (end - zero >= w + 8 && r0 - l0 >= own * 0.85)
                  return {
                    x: bx,
                    y: end - 4,
                    anchor: 'start',
                    size: own,
                    turned: true,
                    box: box(end - 4 - w, end - 4),
                  };
                return null;
              }
              // The box is the word's own (word): from 0.82 of the size above the baseline to 0.23 below it.
              const tall = own * 1.05,
                below = end + 4 + tall <= floor;
              // Inside its bar a word has to fit in the bar, or it reads as a word on the bar's edge.
              if (!below && (w > r0 - l0 - 4 || end - zero < tall + 8)) return null;
              const anchor = l.opt.anchor ?? 'middle',
                half = anchor === 'start' ? 0 : anchor === 'end' ? w : w / 2,
                px = Math.max(plot.left + half, Math.min(Math.max(plot.right, width) - (w - half), e.cx));
              if (Math.abs(px - e.cx) > 0.5) return null;
              const top = below ? end + 4 : end - 4 - tall;
              return {
                x: px,
                y: top + own * 0.82,
                anchor,
                size: own,
                box: [px - half, top, px - half + w, top + tall],
              };
            };
            const bars = ops.filter((o) => o.op === 'bar');
            const lay = (level) => {
              const put = [],
                placed = [],
                dropped = [];
              // Numbers end to end need air between them to read as two. Turned digits side by side keep about 3 px of white
              // inside their boxes, so 1 px between the boxes is enough.
              const gap = level.turn ? 1 : 4;
              let touching = 0;
              // Flat words keep 4 px from every word, turned ones 1 px from each other.
              const free = (s, e) => {
                const g = s.turned ? gap : 4;
                return (
                  !put.some((q) => q[0] < s.box[2] + g && q[2] > s.box[0] - g && q[1] < s.box[3] && q[3] > s.box[1]) &&
                  // A count on a bar stays off every other bar: on a falling row of bars a wide count leans on its neighbour.
                  !(e.bar && bars.some((b) => b !== e.bar && meets(b.box, s.box, 0.5)))
                );
              };
              // A word on no bar stands where the script put it when that crosses nothing, or at the first place around its
              // point that does. With none, it keeps a place clear of other words, over a line or a point if it must (the
              // check names it), and where the script put it last of all.
              const clearOfWords = (s) => !words.some((q) => meets(q.box, s.box, -2));
              for (const e of entries) {
                if (!e.bar) {
                  const given = spot(e, level),
                    w = C.widthOf(e.t, e.st.size),
                    middle = given ? [(given.box[0] + given.box[2]) / 2, (given.box[1] + given.box[3]) / 2] : [e.cx, e.cy],
                    around = placesAround(e.ax, e.ay, w, e.st.size, middle, (l.opt.dy ?? 0) > 0),
                    all = [given, ...around].filter(Boolean),
                    // The script's own place may stand outside the plot, but not on an axis line.
                    onAxis = (b) =>
                      (inkY0 && b[0] < plot.left + 1 && b[2] > plot.left - 1) ||
                      (inkX0 && b[1] < plot.bottom + 1 && b[3] > plot.bottom - 3),
                    may = (q) => free(q, e) && (q === given ? !onAxis(q.box) : inPlot(q.box));
                  // The first place that crosses nothing, else the one that crosses least.
                  const open = all.filter((q) => may(q) && clearOfWords(q)),
                    costs = open.map((q) => crossing(q.box, 2, 2, 3)),
                    least = costs.length ? costs.indexOf(Math.min(...costs)) : -1;
                  const s = least >= 0 ? open[least] : given && free(given, e) ? given : null;
                  if (!s) {
                    dropped.push(e);
                    continue;
                  }
                  put.push(s.box);
                  placed.push({ e, s });
                  continue;
                }
                let s = spot(e, level);
                // A count that has no room turned may still stand flat at the same size (the tallest bar's, above it).
                if (level.turn && e.bar && !(s && free(s, e))) {
                  const flat = spot(e, { size: level.size });
                  if (flat && free(flat, e)) s = flat;
                }
                if (!s || !free(s, e)) {
                  dropped.push(e);
                  continue;
                }
                const [l0, t0, r0, b0] = s.box;
                if (
                  e.bar &&
                  ((inkY0 && l0 < plot.left + 1 && r0 > plot.left - 1) ||
                    (inkX0 && t0 < plot.bottom + 1 && b0 > plot.bottom - 3))
                )
                  touching++;
                put.push(s.box);
                placed.push({ e, s });
              }
              return { placed, dropped, lost: dropped.filter((e) => e.bar).length, touching };
            };
            // A number written on a bar is data: it is never left out while a smaller size or a turned word fits. The words
            // on bars step down to the smallest text size the style allows, then turn, and only then are left out.
            // The style's smallest size, times the person's own text scale (the page's size over the style's at this width).
            const smallest =
                (size / C.textSize(width)) *
                Math.min(...[S.type.text].flat().map((q) => (typeof q === 'number' ? q : q.size))),
              onBars = entries.filter((e) => e.bar),
              levels = [{}];
            if (onBars.length) {
              if (onBars.some((e) => e.st.size > smallest)) levels.push({ size: smallest });
              levels.push({ size: Math.min(smallest, ...onBars.map((e) => e.st.size)), turn: true });
            }
            let best = null;
            for (const level of levels) {
              const r = lay(level);
              if (!best || r.lost < best.lost || (r.lost === best.lost && r.touching < best.touching)) best = r;
              if (!r.lost && !r.touching) break;
            }
            const faint = [];
            for (const { e, s } of best.placed) {
              // A word on a filled mark (a bar or a cell) is read against that fill. Its color from the plot gives way to
              // the ink that reads there; a color the script gave stays, and the receipt says when it reads under 4.5:1.
              const mx = (s.box[0] + s.box[2]) / 2,
                my = (s.box[1] + s.box[3]) / 2,
                under = [...ops]
                  .reverse()
                  .find(
                    (o) =>
                      (o.op === 'bar' || o.op === 'tile') &&
                      o.box[0] <= mx &&
                      o.box[2] >= mx &&
                      o.box[1] <= my &&
                      o.box[3] >= my
                  );
              let color = e.st.color;
              if (under) {
                const fill = under.op === 'tile' && under.flat ? under.color : L.body(under.color).fill;
                if (C.contrast(color, fill) < 4.5) {
                  if (l.opt.color === undefined) color = L.inkOn(fill);
                  else if (!faint.includes(e.t)) faint.push(e.t);
                }
              }
              word({
                text: e.t,
                x: s.x,
                y: s.y,
                anchor: s.anchor,
                size: s.size,
                turned: s.turned,
                color,
                italic: l.opt.italic,
                s: sOf(e.it.g),
                role: 'name',
                layered: 1,
                row: e.it.row,
                key: [e.it.x, e.it.y],
              });
            }
            const dropped = best.dropped.map((e) => e.t);
            if (faint.length)
              note(
                `text: ${count(faint.length, 'word')} ${faint.length === 1 ? 'reads' : 'read'} under 4.5:1 on the fill under ${faint.length === 1 ? 'it' : 'them'}: ${listed(faint, 5)}. Leave out color, and the words take the ink that reads there.`
              );
            if (dropped.length)
              note(
                `text: at ${width}px ${count(dropped.length, 'word')} had no room beside the others and ${dropped.length === 1 ? 'is' : 'are'} not printed: ${listed(dropped, 5)}.`
              );
          });
        } else if (l.type === 'rule') {
          const k = l.x != null ? 'x' : 'y',
            v = (k === 'x' ? x : y)(tidy(l[k])),
            st = look.on
              ? look.style('rule', null, {
                  color: l.color ? (literal(l.color) ? hue(l.color) : (toneOf.get(String(l.color)) ?? hue(l.color))) : L.ink,
                  width: M.rule,
                  dash:
                    l.dash === false ? null : l.dash == null || l.dash === true ? M.ruleDash : dashOf(l.dash, 'rule'),
                })
              : {
                  color: l.color ? (literal(l.color) ? hue(l.color) : (toneOf.get(String(l.color)) ?? hue(l.color))) : L.ink,
                  width: M.rule,
                  dash:
                    l.dash === false ? null : l.dash == null || l.dash === true ? M.ruleDash : dashOf(l.dash, 'rule'),
                };
          if (!Number.isFinite(v)) {
            unplaced(l, k, l[k]);
            continue;
          }
          if (k === 'x' ? !inX(v) : !inY(v)) {
            lost(l, k);
            continue;
          }
          if (st.hidden) continue;
          ops.push({
            op: 'line',
            d: k === 'x' ? `M${v} ${plot.bottom}V${plot.top}` : `M${plot.left} ${v}H${plot.right}`,
            stroke: st.color,
            width: st.width,
            dash: st.dash,
          });
          segments.push(
            k === 'x'
              ? [
                  { x: v, y: plot.top, rule: 1 },
                  { x: v, y: plot.bottom },
                ]
              : [
                  { x: plot.left, y: v, rule: 1 },
                  { x: plot.right, y: v },
                ]
          );
          if (l.name)
            (at.later ??= []).push(
              () =>
                printed(l.name) ||
                settleWord(
                  l.name,
                  k === 'x'
                    ? [
                        [v + 6, plot.top + size * 0.8, 'start'],
                        [v - 6, plot.top + size * 0.8, 'end'],
                        [v + 6, plot.bottom - size * 0.6, 'start'],
                        [v - 6, plot.bottom - size * 0.6, 'end'],
                        [v + 6, (plot.top + plot.bottom) / 2 + size * 0.3, 'start'],
                        [v - 6, (plot.top + plot.bottom) / 2 + size * 0.3, 'end'],
                      ]
                    : [
                        [plot.right, v - 6, 'end'],
                        [plot.left + 6, v - 6, 'start'],
                        [plot.right, v + size, 'end'],
                        [plot.left + 6, v + size, 'start'],
                        [(plot.left + plot.right) / 2, v - 6, 'middle'],
                        [(plot.left + plot.right) / 2, v + size, 'middle'],
                      ],
                  l.color ? L.wordOf(st.color) : L.ink,
                  'rule'
                )
            );
        } else if (l.type === 'draw') {
          const pen = {
            size,
            L,
            plot,
            x,
            y,
            band,
            color: (n) => toneOf.get(String(n)) ?? hue(n),
            line: (pts, o2 = {}) => {
              const q = pts.map((v) => v);
              if (q.flat().some((v) => !Number.isFinite(v)))
                return void note(
                  'draw: a line has a place that is not a number. x() and y() take a value or a name of the axis.'
                );
              ops.push({
                op: 'line',
                d: path(q) + (o2.close ? 'Z' : ''),
                stroke: pen.color(o2.color ?? 'ink'),
                fill: o2.fill && pen.color(o2.fill),
                width: o2.width ?? M.boxLine,
                dash: o2.dash === true ? M.ruleDash : o2.dash,
                opacity: o2.opacity,
                round: 1,
              });
            },
            path: (d, o2 = {}) => {
              if (/NaN|undefined|Infinity/.test(d)) return void note('draw: a path has a place that is not a number.');
              ops.push({
                op: 'line',
                d,
                stroke: o2.color === null ? 'none' : pen.color(o2.color ?? 'ink'),
                fill: o2.fill && pen.color(o2.fill),
                width: o2.width ?? M.boxLine,
                opacity: o2.opacity,
              });
            },
            circle: (a, b, r, o2 = {}) => {
              if (![a, b, r].every(Number.isFinite))
                return void note('draw: a circle has a place that is not a number.');
              ops.push({
                op: 'points',
                marks: [
                  mark({ x: a, y: b, r, color: pen.color(o2.color ?? 'blue'), value: o2.value ?? '', name: o2.name }),
                ],
                d: r * 2,
              });
            },
            bar: (a, b, c, d, o2 = {}) => {
              if (![a, b, c, d].every(Number.isFinite))
                return void note('draw: a bar has a place that is not a number.');
              const box = [Math.min(a, c), Math.min(b, d), Math.max(a, c), Math.max(b, d)],
                m = mark({ x: (a + c) / 2, y: box[1], box, value: o2.value ?? '', name: o2.name });
              ops.push({ op: 'bar', box, color: pen.color(o2.color ?? 'blue'), m });
            },
            text: (t, a, b, o2 = {}) => {
              if (![a, b].every(Number.isFinite))
                return void note(`draw: the text "${t}" has a place that is not a number.`);
              word({
                text: String(t),
                x: a,
                y: b,
                anchor: o2.anchor ?? 'start',
                size,
                color: pen.color(o2.color ?? 'ink'),
                italic: o2.italic,
                role: 'name',
              });
            },
          };
          l.fn(pen);
        }
      }
      drawing = null;
      // A rule's or a band's name takes the first of its places that crosses nothing (the placer's points, lines and edges,
      // the bars, the words, the room kept for a figure's key), else the one that crosses least.
      const settleWord = (text, spots, color, role) => {
        const w = C.widthOf(text, size),
          box = ([a, b, t]) => {
            const l = t === 'end' ? a - w : t === 'middle' ? a - w / 2 : a;
            return [l, b - size * 0.85, l + w, b + size * 0.25];
          };
        const hits = (b) =>
          own.filter((m) => m.box && m.box[0] < b[2] && m.box[2] > b[0] && m.box[1] < b[3] && m.box[3] > b[1]).length +
          crossing(b, 1, 0) +
          40 *
            words.filter((q) => q.box[0] < b[2] + 2 && q.box[2] > b[0] - 2 && q.box[1] < b[3] && q.box[3] > b[1])
              .length +
          (b[0] < 0 || b[2] > width ? 50 : 0) +
          // Past the plot's sides a name crosses the axis line or the key.
          (b[0] < plot.left + 1 || b[2] > Math.max(plot.right, width) - 1 ? 5 : 0) +
          (at.reserved?.filter((q) => q[0] < b[2] && q[2] > b[0] && q[1] < b[3] && q[3] > b[1]).length ?? 0) * 4;
        const ok = spots.filter((q) => Number.isFinite(q[0]) && Number.isFinite(q[1]));
        if (!ok.length) return;
        const best = ok.map((q, i) => [hits(box(q)) * 10 + i, q]).sort((a, b) => a[0] - b[0])[0][1];
        word({ text, x: best[0], y: best[1], anchor: best[2], size, color, role, placed: 1 });
      };
      // A name a text layer of this plot already prints is printed once: the script's own word says it.
      const printed = (name) => words.slice(w0).some((q) => q.layered && [q.text].flat().join(' ') === String(name));
      for (const f of at.first ?? []) f();
      drawing = null;
      const bandSpots = (l, k, a, b) =>
        k === 'x'
              ? [
                  ...(b - a > C.widthOf(l.name, size)
                    ? [
                        [(a + b) / 2, plot.top + size * 0.85, 'middle'],
                        [(a + b) / 2, plot.bottom - size * 0.6, 'middle'],
                      ]
                    : []),
                  [b + 6, plot.top + size * 0.85, 'start'],
                  [a - 6, plot.top + size * 0.85, 'end'],
                  [b + 6, plot.top + size * 0.85 + line, 'start'],
                  [a - 6, plot.top + size * 0.85 + line, 'end'],
                  [a - 6, plot.bottom - size * 0.6, 'end'],
                  [b + 6, plot.bottom - size * 0.6, 'start'],
                ]
              : [
                  [plot.right - 4, a + size, 'end'],
                  [plot.left + 6, a + size, 'start'],
                  [plot.right - 4, b - 6, 'end'],
                ];
      // Bands that share a name (one band for each row of a table) are named once, at the first of their places that is free.
      const byName = new Map();
      for (const l of p.layers.filter((q) => q.type === 'band' && q.name)) {
        const n = String(l.name);
        if (!byName.has(n)) byName.set(n, []);
        byName.get(n).push(l);
      }
      for (const [, same] of byName) {
        const l = same[0],
          c = l.color ? L.wordOf(literal(l.color) ? hue(l.color) : (toneOf.get(l.color) ?? hue(l.color))) : L.ink,
          spots = same.flatMap((l) => {
            const k = l.x ? 'x' : 'y',
              [a, b] = l[k].map((v) => (k === 'x' ? x : y)(tidy(v))).sort((q, r) => q - r);
            return !Number.isFinite(a) || !Number.isFinite(b) ? [] : bandSpots(l, k, a, b);
          });
        (at.later ??= []).push(() => printed(l.name) || settleWord(l.name, spots, c, 'rule'));
      }
      for (const q of placedBraces) {
        drawing = q.b;
        const len = 5,
          to = (d) => (val === 'y' ? plot.bottom - d : plot.left + d),
          t = to(q.at),
          small = size * (q.b.text === 'NS' ? 0.87 : 1);
        ops.push({
          op: 'line',
          d: val === 'y' ? `M${q.a} ${t + len}V${t}H${q.c}V${t + len}` : `M${t - len} ${q.a}H${t}V${q.c}H${t - len}`,
          stroke: L.ink,
          width: M.boxLine * 0.85,
        });
        const sharp = /^\*+$/.test(q.b.text);
        if (val === 'y')
          word({
            text: q.b.text,
            x: (q.a + q.c) / 2,
            y: t - (sharp ? -size * 0.12 : size * 0.28),
            anchor: 'middle',
            size: small,
            color: L.ink,
            role: 'bracket',
            tall: sharp ? 0.5 : 1,
          });
        else
          word({
            text: q.b.text,
            x: t + 6,
            y: (q.a + q.c) / 2 + (sharp ? size * 0.5 : size * 0.35),
            anchor: 'start',
            size: small,
            color: L.ink,
            role: 'bracket',
          });
      }
      drawing = null;
      at.own = own;
      at.segments = segments;
      at.boxes = boxes;
      allLines.push(...segments);
      // ── insets, in the emptiest corner unless told where
      for (const i of p.insets) {
        const [fw, fh] = i.size ?? [0.46, 0.4],
          iw = Math.min(rect.w * 0.6, Math.max(size * 8.5, rect.w * fw)),
          ih = Math.min(rect.h * 0.48, Math.max(size * 5.5, rect.h * fh));
        let q = i.p;
        if (i.zoom) {
          q = {
            ...p,
            sides: [],
            insets: [],
            title: null,
            layers: p.layers.filter(
              (l) => !['rule', 'band', 'bracket', 'text', 'errors'].includes(l.type) || l.type === 'errors'
            ),
            ax: {
              x: {
                ...X,
                title: undefined,
                domain: (i.zoom.x ?? []).length ? i.zoom.x.map((v) => X.to(tidy(v))) : X.domain,
                cap: undefined,
              },
              y: {
                ...Y,
                title: undefined,
                domain: (i.zoom.y ?? []).length ? i.zoom.y.map((v) => Y.to(tidy(v))) : Y.domain,
                cap: undefined,
              },
            },
          };
          q.layers = q.layers.map((l) => ({ ...l, p: q, label: null }));
          q.zoomed = true;
        }
        const im = margins(q, iw * 0.7, ih * 0.7),
          box = { w: iw, h: ih },
          ties = p.layers.length ? own : [];
        const spots = {
          'top right': [plot.right - iw, plot.top],
          'top left': [plot.left + 14, plot.top],
          'bottom right': [plot.right - iw, plot.bottom - ih - 12],
          'bottom left': [plot.left + 14, plot.bottom - ih - 12],
          'middle right': [plot.right - iw, (plot.top + plot.bottom - ih) / 2],
          'middle left': [plot.left + 14, (plot.top + plot.bottom - ih) / 2],
        };
        const busy = ([a, b]) =>
          ties.filter((m) =>
            m.box
              ? m.box[0] < a + iw && m.box[2] > a && m.box[1] < b + ih && m.box[3] > b
              : m.x > a - 4 && m.x < a + iw + 4 && m.y > b - 4 && m.y < b + ih + 4
          ).length +
          segments.filter((g) =>
            [0, 0.5, 1].some((t) => {
              const sx = g[0].x + (g[1].x - g[0].x) * t,
                sy = g[0].y + (g[1].y - g[0].y) * t;
              return sx > a && sx < a + iw && sy > b && sy < b + ih;
            })
          ).length;
        const where =
            i.at == null
              ? null
              : ({ ne: 'top right', nw: 'top left', se: 'bottom right', sw: 'bottom left' }[lower(i.at)] ??
                lower(i.at)
                  .replace(/[-_]+/g, ' ')
                  .replace('upper', 'top')
                  .replace('lower', 'bottom')
                  .replace(/^(right|left) (top|bottom)$/, '$2 $1')),
          key =
            where ??
            Object.keys(spots)
              .map((k) => [busy(spots[k]), k])
              .sort((a, b) => a[0] - b[0])[0][1],
          spot = spots[key] ?? stop(`inset: at is ${Object.keys(spots).join(', ')}, not "${i.at}".`),
          covers = busy(spot);
        if (covers > 3)
          note(`The inset covers ${covers} marks of its plot. Give it another place (at) or a smaller size.`);
        ops.push({
          op: 'shade',
          box: [spot[0] - 6, spot[1] - 4, spot[0] + iw + 4, spot[1] + ih + 4],
          color: L.ground,
          opacity: 1,
        });
        const inner = { x: spot[0] + im.l, y: spot[1] + im.t, w: iw - im.l - im.r, h: ih - im.t - im.b };
        if (i.zoom) {
          const zx = (i.zoom.x ?? X.domain.map(X.back))
              .map((v) => cut(x(tidy(v)), plot.left, plot.right))
              .sort((a, b) => a - b),
            zy = (i.zoom.y ?? Y.domain.map(Y.back))
              .map((v) => cut(y(tidy(v)), plot.top, plot.bottom))
              .sort((a, b) => a - b);
          ops.push({ op: 'line', d: `M${zx[0]} ${zy[0]}H${zx[1]}V${zy[1]}H${zx[0]}Z`, stroke: L.muted, width: 1 });
          const right = spot[0] > zx[1],
            leftward = spot[0] + iw < zx[0];
          const ties2 = right
            ? [
                [zx[1], zy[0], inner.x, inner.y],
                [zx[1], zy[1], inner.x, inner.y + inner.h],
              ]
            : leftward
              ? [
                  [zx[0], zy[0], inner.x + inner.w, inner.y],
                  [zx[0], zy[1], inner.x + inner.w, inner.y + inner.h],
                ]
              : spot[1] > zy[1]
                ? [
                    [zx[0], zy[1], inner.x, inner.y],
                    [zx[1], zy[1], inner.x + inner.w, inner.y],
                  ]
                : [
                    [zx[0], zy[0], inner.x, inner.y + inner.h],
                    [zx[1], zy[0], inner.x + inner.w, inner.y + inner.h],
                  ];
          for (const t of ties2)
            ops.push({ op: 'line', d: `M${t[0]} ${t[1]}L${t[2]} ${t[3]}`, stroke: L.muted, width: 1, opacity: 0.6 });
        }
        (at.reserved ??= []).push([spot[0] - 6, spot[1] - 4, spot[0] + iw + 4, spot[1] + ih + 4]);
        const held = own.filter(
          (m) => !(m.x > spot[0] - 6 && m.x < spot[0] + iw + 4 && m.y > spot[1] - 4 && m.y < spot[1] + ih + 4)
        );
        own.length = 0;
        own.push(...held);
        const from = ops.length,
          inset = place(q, inner, { l: im.l, r: im.r, b: im.b });
        for (const o of ops.slice(from)) o.inset = 1;
        marks.push(...inset.own);
      }
      for (const f of at.later ?? []) f();
      for (const w of words.slice(w0))
        if (
          !['tick', 'axis', 'panel', 'letter'].includes(w.role) &&
          ((inkY0 && w.box[0] < plot.left + 1 && w.box[2] > plot.left - 1) ||
            (inkX0 && w.box[1] < plot.bottom + 1 && w.box[3] > plot.bottom - 3))
        )
          note(
            `"${[w.text].flat().join(' ')}" touches the ${w.box[0] < plot.left + 1 && w.box[2] > plot.left - 1 ? 'y' : 'x'} axis line. Move it inside the plot${w.anchor === 'start' ? '' : ', or give it anchor: "start"'}.`
          );
      for (const n of at.names ?? [])
        ops.push({
          op: 'names',
          ...n,
          plot: { ...plot, right: Math.max(plot.right, Math.min(width, plot.right + 0)) },
          segments,
          boxes: [...words.map((w) => w.box), ...boxes, ...(at.reserved ?? [])],
        });
      if (at.ends) {
        // Where the page prints them (V.endLabels): beside the plot, or just past a line that stops short of its edge,
        // spread so no two touch. Their boxes are words like any other, so the checks see them.
        const by = new Map();
        for (const it of at.ends) {
          const k = [...by.keys()].find((v) => Math.abs(v - it.x) < 2) ?? it.x;
          (by.get(k) ?? by.set(k, []).get(k)).push(it);
        }
        for (const [x0, items] of by) {
          const right = x0 < plot.right - (plot.right - plot.left) * 0.08 ? x0 + 4 : plot.right;
          for (const it of C.spread(items, size * 1.3, plot.bottom)) {
            const tx = right + (Math.abs(it.at - it.y) > 3 ? 16 : 8),
              base = it.at + size * 0.35;
            words.push({
              text: it.name,
              role: 'end',
              inside: right < plot.right,
              box: [tx, base - size * 0.82, tx + C.widthOf(String(it.name), size), base - size * 0.82 + size * 1.05],
            });
          }
        }
        ops.push({ op: 'ends', items: at.ends, plot });
      }
      // Marks with no place in the plot: the axis they fell off is named, and why it could not hold them.
      for (const [l, o] of outside)
        if (!view && !p.zoomed && !ly && !lx) {
          const n = o.n,
            off = ['x', 'y'].filter((q) => o[q]),
            k = off.find((q) => p.ax[q].spec.domain) ?? (off.length === 1 ? off[0] : null),
            ax = k ? p.ax[k] : null,
            all2 = l.items?.length ?? 1,
            where = ax?.spec.domain
              ? `the ${k} domain [${ax.spec.domain.map((v) => (v == null ? 'auto' : v)).join(', ')}]`
              : k
                ? `the ${k} axis`
                : 'the axes',
            why =
              ax?.kind === 'names' && ax.why
                ? ` ${k} is an axis of names (${listed(ax.names, 3)}) because ${ax.why} is text; give that layer numbers there, or leave it out.`
                : ' Widen the domain or leave it out.';
          const cut = ['line', 'area'].includes(l.type);
          note(
            cut
              ? `${l.type}: ${n === 1 ? '1 point' : `${n} points`} of ${all2} ${n === 1 ? 'lies' : 'lie'} outside ${where}, so the ${l.type} is cut there.${why}`
              : `${l.type}: ${n === all2 ? (n === 1 ? 'it lies' : `all ${n} lie`) : `${n} of ${all2} lie`} outside ${where}, so ${n === 1 ? 'it is' : 'they are'} not drawn.${why}`
          );
        }
      for (const [l, { k, n }] of flat) {
        const o = k === 'y' ? 'x' : 'y',
          all2 = l.items?.length ?? n;
        note(
          `bars: ${n === all2 ? (n === 1 ? 'it has' : `all ${n} have`) : `${n} of ${all2} have`} no ${k === 'y' ? 'height' : 'width'}: a bar across ${o} fills from 0 to its ${k}, and ${k} is 0 there. Give ${k} two ends, as ${k}: ["low", "high"], or put ${k} on an axis of names.`
        );
      }
      return at;
    };

    const put = [],
      rects = cells.map((q) => ({ x: left(q.c), y: top(q.r), w: spanW(q), h: spanH(q) })),
      shared = new Map();
    for (const k of ['x', 'y']) {
      const by = new Map();
      cells.forEach((q, i) => {
        const t = titled(q.p.ax[k]);
        if (!t || (k === 'x' ? q.hideX : q.hideY)) return;
        const at = k === 'x' ? `${q.r}|${q.h}|${rects[i].y + rects[i].h}` : `${q.c}|${q.w}|${rects[i].x}`;
        (by.get(at) ?? by.set(at, []).get(at)).push(i);
      });
      for (const list of by.values())
        if (list.length > 1 && new Set(list.map((i) => titled(cells[i].p.ax[k]))).size === 1) {
          const r = list.map((i) => rects[i]);
          list.forEach(
            (i, j) =>
              ((shared.get(i) ?? shared.set(i, {}).get(i))[k] = j
                ? 'none'
                : k === 'x'
                  ? [Math.min(...r.map((q) => q.x)), Math.max(...r.map((q) => q.x + q.w))]
                  : [Math.min(...r.map((q) => q.y)), Math.max(...r.map((q) => q.y + q.h))])
          );
        }
    }
    const heads = [],
      headline = (p, rect, q, head, tx) => {
        const h2 = headOf(p.title, rect.x + rect.w + RM[q.c + q.w - 1] - tx - 2);
        word({ text: h2.lines, x: tx, y: head, anchor: 'start', size: h2.size, color: L.ink, role: 'panel' });
        if (!h2.fits) note(`At ${width}px the panel title "${p.title}" is wider than its panel; a shorter one fits.`);
      };
    for (const [i, q] of cells.entries()) {
      const p = q.p,
        rect = rects[i],
        o = {
          l: LM[q.c],
          r: RM[q.c + q.w - 1],
          b: q.m.main.b,
          hideX: q.hideX,
          hideY: q.hideY,
          main: cells.length === 1,
          span: shared.get(i),
        };
      o.l = q.m.main.l;
      const a = place(p, rect, o);
      put.push(a);
      const head = rect.y - q.m.t + size * 0.45 + size * 0.62;
      // A panel's letter and title go in once every panel has its words (below), so a y title shared down a column
      // can keep the letters of the whole column to its right.
      if (lettered) heads.push({ i, q, p, rect, head });
      else if (p.title) headline(p, rect, q, head, rect.x);
      for (const s of p.sides) {
        const up = s.where === 'above' || s.where === 'below',
          r2 =
            s.where === 'above'
              ? { x: rect.x, w: rect.w, h: s.own, y: rect.y - s.gapPx - s.own }
              : s.where === 'below'
                ? { x: rect.x, w: rect.w, h: s.own, y: rect.y + rect.h + s.off + s.gapPx }
                : s.where === 'right'
                  ? { y: rect.y, h: rect.h, w: s.own, x: rect.x + rect.w + s.gapPx }
                  : { y: rect.y, h: rect.h, w: s.own, x: rect.x - s.off - s.gapPx - s.own };
        const b = place(s.p, r2, { l: s.m.main.l, r: s.m.main.r, b: s.m.main.b });
        put.push(b);
      }
    }
    // A panel's letter sits at its left edge, clear of any turned axis title there: one that runs down a column moves
    // the letters of the whole column right of it, so they still line up.
    const ls = size * 1.2,
      letterBox = (x, h, t) => [x, h.head - ls * 0.82, x + C.widthOf(t, ls), h.head - ls * 0.82 + ls * 1.05],
      clear = new Map();
    for (const h of heads) {
      const t = String.fromCharCode(65 + h.i),
        x0 = Math.max(0, h.rect.x - LM[h.q.c]),
        under = words.filter((w) => w.role === 'axis' && w.turned && meets(w.box, letterBox(x0, h, t), 1.5));
      if (under.length)
        clear.set(h.q.c, Math.max(clear.get(h.q.c) ?? 0, ...under.map((w) => w.box[2] + size * 0.35)));
    }
    for (const h of heads) {
      const lx = Math.max(h.rect.x - LM[h.q.c], clear.get(h.q.c) ?? -Infinity);
      word({ text: String.fromCharCode(65 + h.i), x: Math.max(0, lx), y: h.head, anchor: 'start', size: ls, color: L.ink, role: 'letter' });
      if (h.p.title) headline(h.p, h.rect, h.q, h.head, Math.max(h.rect.x, lx + size * 1.7));
    }
    marks.push(...put.flatMap((a) => a.own));
    marks.forEach((m, i) => {
      m.q = i;
    });
    const solo = cells.length === 1 && !all.some((p) => p.sides.length || p.insets.length) ? put[0] : null;
    const key = [
      ...keyed.map((k) => ({
        name: k.name,
        group: k.name,
        color: toneOf.get(k.name),
        mark: k.mark,
        shape: k.shape ? fig.formOf(k.name) : undefined,
      })),
      ...fig.shapeKey.map((n) => ({ name: n, color: L.ink, shape: fig.formOf(n) })),
    ];
    // A name at a line's end that lands on points, a bar, another line or a word is no name there: the key names the
    // lines instead, at this width.
    if (endsOn) {
      const ends = words.filter((w) => w.role === 'end'),
        hit = (b) =>
          marks.some((m) =>
            m.box
              ? meets(m.box, b)
              : !m.soft &&
                m.x + (m.r ?? 3) > b[0] &&
                m.x - (m.r ?? 3) < b[2] &&
                m.y + (m.r ?? 3) > b[1] &&
                m.y - (m.r ?? 3) < b[3]
          ) ||
          allLines.some((q) => C.crosses(b, q, 0)) ||
          words.some((w) => w.role !== 'end' && meets(w.box, b));
      if (ends.some((w) => w.inside && hit(w.box))) return scene(fig, { ...given, ends: false });
    }
    // The drawing is as tall as its lowest word: a tick under a plot with no axis under it hangs half a line below.
    const low = Math.max(0, ...words.map((o) => o.box[3]));
    if (low > height - 1) height = Math.ceil(low + 2);
    return {
      width,
      // The text size the scene was placed at, which the checks measure with too (18 px at 760, not 15).
      size,
      height,
      ops,
      drawnBy,
      lines: allLines,
      marks,
      words,
      key,
      ends: endsOn,
      solo: solo?.info,
      cursor: !!solo?.info.cursor,
      notes: [...notes.keys()],
      cells: cells.length,
    };
  };

  // ── What a drawing has to answer for, in sentences ─────────────────────────────────────────────────────────────────
  const meets = (a, b, by = 0) => a[0] < b[2] - by && a[2] > b[0] + by && a[1] < b[3] - by && a[3] > b[1] + by;
  const check = (fig, sc) => {
    const out = [...sc.notes];
    if (!sc.marks.length && !sc.ops.some((o) => ['line', 'field', 'wash', 'region'].includes(o.op) && !o.axis))
      return { empty: true, said: [...fig.notes.keys(), ...out] };
    const broken = sc.ops.filter(
      (o) => /NaN|undefined|Infinity/.test(o.d ?? '') || o.box?.some((v) => !Number.isFinite(v))
    );
    if (broken.length)
      out.push(
        `${count(broken.length, 'shape')} had a place that is not a number and ${broken.length === 1 ? 'was' : 'were'} not drawn.`
      );
    const w = sc.words.filter((o) => o.role !== 'bracket'),
      pairs = [];
    for (let i = 0; i < w.length; i++)
      for (let j = i + 1; j < w.length; j++) if (meets(w[i].box, w[j].box, 1.5)) pairs.push([w[i], w[j]]);
    if (pairs.length)
      out.push(
        `At ${sc.width}px ${count(pairs.length, 'pair')} of words touch: ${listed(pairs.slice(0, 3).map(([a, b]) => `"${[a.text].flat().join(' ')}" and "${[b.text].flat().join(' ')}"`))}.`
      );
    const edge = (o) =>
        o.box[0] < -1.5
          ? 'left'
          : o.box[2] > sc.width + 1.5
            ? 'right'
            : o.box[1] < -6
              ? 'top'
              : o.box[3] > sc.height + 4
                ? 'bottom'
                : null,
      ROLE = { tick: 'tick label', title: 'axis title', key: 'key entry', bracket: 'bracket text', end: 'line name' };
    const cut = sc.words.filter(edge);
    if (cut.length)
      out.push(
        `At ${sc.width}px ${listed(cut.slice(0, 3).map((o) => `the ${ROLE[o.role] ?? 'word'} "${[o.text].flat().join(' ')}" runs past the ${edge(o)} edge`))}${o2(cut)}.`
      );
    // Words a script placed in data units can land on its own points and lines when the figure is narrow.
    const onMarks = sc.words.filter(
      (o) =>
        o.layered &&
        (sc.marks.some(
          (m) =>
            !m.box &&
            m.x + (m.r ?? 3) > o.box[0] &&
            m.x - (m.r ?? 3) < o.box[2] &&
            m.y + (m.r ?? 3) > o.box[1] &&
            m.y - (m.r ?? 3) < o.box[3]
        ) ||
          (sc.lines ?? []).some((q) => !q[0].rule && C.crosses(o.box, q, -1)))
    );
    if (onMarks.length)
      out.push(
        `At ${sc.width}px ${count(onMarks.length, 'word')} of text ${onMarks.length === 1 ? 'sits' : 'sit'} on points or lines: ${listed(onMarks.slice(0, 3).map((o) => `"${[o.text].flat().join(' ')}"`))}. Move them with dx or dy (pixels), or put them in a plot beside it, as .right(plot(table, {y}).text({...}), {size: 0.3}).`
      );
    // A word a script writes on a heatmap reads against the cell under it. One that runs over a cell's edge reads on two
    // fills, or on a cell and the ground, and no one ink reads on both.
    const cells = sc.ops.filter((o) => o.op === 'tile'),
      over = (a, b) =>
        Math.min(a[2], b[2]) - Math.max(a[0], b[0]) >= 2 && Math.min(a[3], b[3]) - Math.max(a[1], b[1]) >= 2,
      within = (a, b) => a[0] >= b[0] - 1 && a[2] <= b[2] + 1 && a[1] >= b[1] - 1 && a[3] <= b[3] + 1;
    // A word on a cell reads as that cell's own. It is, when it comes from the cell's row or names the cell's place; names
    // written from another table over a column of cells (genes over the last sample) cover cells they do not label.
    const same = (a, b) => String(a) === String(b),
      labels = (o, c) =>
        (o.row != null && o.row === c.row) || (!!o.key && same(o.key[0], c.key[0]) && same(o.key[1], c.key[1])),
      covered = (o) => cells.filter((c) => over(o.box, c.box));
    const foreign = cells.length
      ? sc.words.filter((o) => o.layered && covered(o).length && !covered(o).some((c) => labels(o, c)))
      : [];
    if (foreign.length)
      out.push(
        `At ${sc.width}px ${count(foreign.length, 'word')} of text ${foreign.length === 1 ? 'sits' : 'sit'} on cells ${foreign.length === 1 ? 'it does' : 'they do'} not label: ${listed(
          foreign.map((o) => `"${[o.text].flat().join(' ')}"`),
          3
        )}. Put ${foreign.length === 1 ? 'it' : 'them'} in a plot beside the cells, as .right(plot(table, {y}).text({...}), {size: 0.3}).`
      );
    const astride = cells.length
      ? sc.words.filter(
          (o) =>
            o.layered &&
            !foreign.includes(o) &&
            cells.some((c) => over(o.box, c.box)) &&
            !cells.some((c) => within(o.box, c.box))
        )
      : [];
    if (astride.length)
      out.push(
        `At ${sc.width}px ${count(astride.length, 'word')} of text ${astride.length === 1 ? 'runs' : 'run'} over the edge of a cell: ${listed(
          astride.map((o) => `"${[o.text].flat().join(' ')}"`),
          3
        )}. Keep each word inside one cell, or put them in a plot beside it, as .right(plot(table, {y}).text({...}), {size: 0.3}).`
      );
    const struck = sc.words.filter(
      (o) => o.placed && (sc.lines ?? []).some((q) => !q[0].rule && C.crosses(o.box, q, 2))
    );
    if (struck.length)
      out.push(
        `At ${sc.width}px ${listed(struck.map((o) => `"${[o.text].flat().join(' ')}"`))} ${struck.length === 1 ? 'sits' : 'sit'} on a line. Give the rule no name and say it in the caption, or move it.`
      );
    // A rule's or a band's name is placed clear of the points where it can be; where it cannot, it is said. (A line's own
    // hover places are soft: they are not drawn, and the line is checked above.)
    const dotted = sc.words.filter(
      (o) =>
        o.placed &&
        !struck.includes(o) &&
        sc.marks.some(
          (m) =>
            !m.box &&
            !m.soft &&
            m.x + (m.r ?? 3) > o.box[0] &&
            m.x - (m.r ?? 3) < o.box[2] &&
            m.y + (m.r ?? 3) > o.box[1] &&
            m.y - (m.r ?? 3) < o.box[3]
        )
    );
    if (dotted.length)
      out.push(
        `At ${sc.width}px ${listed(dotted.map((o) => `"${[o.text].flat().join(' ')}"`))} ${dotted.length === 1 ? 'sits' : 'sit'} on points. Give the rule no name and say it in the caption, or move it.`
      );
    for (const n of sc.ops.filter((o) => o.op === 'names')) {
      const got = new Set(
          C.placeNames(n.picks, n.marks, sc.size, n.plot, {
            lines: n.segments,
            boxes: n.boxes,
            most: n.most,
          }).map((q) => q.name)
        ),
        lost = n.picks.map((q) => q.name).filter((q) => !got.has(q));
      if (lost.length)
        out.push(
          `At ${sc.width}px ${count(lost.length, 'name')} had no free place and ${lost.length === 1 ? 'reads' : 'read'} on hover: ${listed(lost, 6)}.`
        );
    }
    return { said: [...fig.notes.keys(), ...out] };
  };
  const o2 = (cut) => (cut.length > 3 ? ` (and ${cut.length - 3} more)` : '');
  // What was drawn, for the receipt and for a reader who cannot see it.
  const kindOf = (l) => (l.seg ? 'segment' : l.ruled ? 'rule' : l.type);
  // The marks a layer would draw, before any placing: a line or an area per series, a box per group, one for a layer with
  // no rows (a rule, a function), and one per item otherwise.
  const planned = (p, l) => {
    const k = kindOf(l);
    return !l.items
      ? 1
      : ['line', 'area'].includes(k)
        ? new Set(l.items.map((it) => `${it.g}|${it.ser ?? ''}`)).size
        : k === 'box'
          ? new Set(l.items.map((it) => `${it[p.cat]}|${it.g}`)).size
          : l.items.length;
  };
  const capped = (fig) => {
    const n = fig.all.reduce((sum, p) => sum + p.layers.reduce((a, l) => a + planned(p, l), 0), 0);
    if (n > MOST_MARKS) tooMany(n);
    return fig;
  };
  const summary = (fig, sc) => {
    const NAMES = {
        points: 'point',
        bars: 'bar',
        errors: 'error bar',
        tiles: 'cell',
        line: 'line',
        area: 'area',
        box: 'box',
        density: 'density curve',
        hist: 'histogram bar',
        links: 'link',
        ellipse: 'ellipse',
        segment: 'segment',
        fit: 'fitted line',
        bracket: 'bracket',
        text: 'word',
        rule: 'reference line',
        band: 'shaded range',
        draw: 'own drawing',
      },
      n = new Map();
    const none = [];
    for (const p of fig.all)
      for (const [li, l] of p.layers.entries()) {
        const k = kindOf(l),
          c = sc ? (sc.drawnBy.get(l) ?? 0) : planned(p, l);
        if (sc && !c) {
          none.push(`${l.seg ? 'line' : l.type}${l.as ? ` "${l.as}"` : ''}`);
          continue;
        }
        n.set(k, (n.get(k) ?? 0) + c);
      }
    const parts = [...n].map(([k, c]) => count(c, NAMES[k], { box: 'boxes' }[NAMES[k]]));
    return (
      (fig.mains.length > 1 ? `${fig.mains.length} panels, ` : '') +
      (parts.join(', ') || 'nothing') +
      (none.length ? `. Nothing visible from ${listed([...new Set(none)])}` : '')
    );
  };
  // layers: [{"mark": "points", ...the method's options}] is the chain plot(plot).points(...)...; x and y are .x() and .y().
  const fromLayers = (api, { plot: base, layers, x: ax, y: ay, colors }) => {
    if (!Array.isArray(layers) || !layers.length) stop('layers: give a list, as [{"mark": "points"}].');
    let q = api.plot(...(base ? [base] : []));
    layers.forEach((L, i) => {
      const { mark, ...o } = L ?? {},
        who = `Layer ${i + 1}`;
      if (typeof mark !== 'string' || !/^[A-Za-z_]\w*$/.test(mark))
        stop(`${who} has no mark. Say one, as {"mark": "points"}.`);
      if (mark === 'bracket') {
        q = q.bracket(o.a, o.b, o.text ?? o.p);
        return;
      }
      const f = q[mark];
      if (typeof f !== 'function') stop(`${who}: there is no mark "${mark}".`);
      q = f(o);
    });
    if (ax !== undefined) q = q.x(ax);
    if (ay !== undefined) q = q.y(ay);
    if (colors) q = q.colors(colors);
    return q;
  };

  // ── One call, from start to end: its controls, its runs, and what it says back ─────────────────────────────────────
  // The page, a test and the worker each run the script their own way (`run`); everything else is here, so all three say
  // the same thing about the same call.
  const CONTROL_WORDS = {
    slider: 'number',
    range: 'number',
    select: 'choice',
    toggle: 'boolean',
    checkbox: 'boolean',
    switch: 'boolean',
    animation: 'frames',
    play: 'frames',
    time: 'frames',
  };
  // Up to four controls under a figure: a number, a choice, a switch and frames. The script reads VALUE.<name>.
  const fields = (list) => {
    if (list == null) return [];
    if (!Array.isArray(list)) list = Object.entries(list).map(([name, f]) => ({ name, ...f }));
    if (list.length > 4) stop(`controls: at most 4 fit under a figure, not ${list.length}.`);
    return list.map((f, i) => {
      const type =
          CONTROL_WORDS[f.type] ??
          f.type ??
          (f.values ? 'frames' : f.options ? 'choice' : typeof f.value === 'boolean' ? 'boolean' : 'number'),
        name = f.name ?? `c${i + 1}`;
      if (!['number', 'choice', 'boolean', 'frames'].includes(type))
        stop(`controls: "${name}" has type "${f.type}". The types are number, choice, boolean and frames.`);
      if (type === 'number' && !(Number.isFinite(f.min) && Number.isFinite(f.max) && f.max > f.min))
        stop(`controls: "${name}" needs min and max, with max above min.`);
      if (type === 'number' && f.log && f.min <= 0) stop(`controls: "${name}" is log, so min must be above 0.`);
      if (type === 'choice' && !(f.options?.length > 1)) stop(`controls: "${name}" needs two or more options.`);
      if (type === 'frames' && !(f.values?.length > 1))
        stop(`controls: "${name}" needs two or more values to step through.`);
      const value =
        f.value ??
        (type === 'number' ? f.min : type === 'choice' ? f.options[0] : type === 'boolean' ? false : f.values[0]);
      return { ...f, type, name, label: f.label ?? name, value };
    });
  };
  // The values tried before the person moves anything: each control alone at its ends and middle, frames all through
  // (at most 60 of them).
  const probes = (list) =>
    list.flatMap((f) =>
      (f.type === 'number'
        ? [f.min, f.max, f.log ? Math.sqrt(f.min * f.max) : (f.min + f.max) / 2]
        : f.type === 'choice'
          ? f.options
          : f.type === 'boolean'
            ? [!f.value]
            : f.values.length <= 60
              ? f.values
              : f.values.filter((_, i) => i % Math.ceil(f.values.length / 60) === 0)
      )
        .filter((v) => v !== f.value)
        .map((v) => ({ f, v }))
    );
  // A control's value as the row under the figure prints it: a whole number as it is written (the year 2001, not 2,000).
  const shown = (f, v) =>
    f.type === 'boolean'
      ? v
        ? 'On'
        : 'Off'
      : typeof v === 'number'
        ? `${Number.isInteger(v) ? named(v) : C.format(v)}${f.unit ? (/^[%°]/.test(f.unit) ? '' : ' ') + f.unit : ''}`
        : String(v);
  const settings = (list, values) => list.map((f) => `${f.name} = ${shown(f, values[f.name])}`).join(', ');
  // Where a mistake was made: the line of the script, quoted, so the model can find it. A runner names the script
  // figure-script.js and puts it on its second line.
  const where = (e, script) => {
    if (e?.whole) return '';
    const m = /figure-script\.js:(\d+)(?::(\d+))?/.exec(String(e?.stack));
    const n = m && +m[1] - 1,
      text = n > 0 && String(script ?? '').split('\n')[n - 1];
    return text ? ` Line ${n}: ${text.trim().slice(0, 140)}` : '';
  };
  const failure = (e, script) =>
    e instanceof Mistake
      ? e.message + where(e, script)
      : `${e?.name ?? 'Error'}: ${e?.message ?? e}.${where(e, script)}`;
  // The names a script has in scope, in this order: the kit's words, TABLE (and its old name INPUT), VALUE and V.
  const make = (data, run, values, host, order) => {
    const book = read(data.table ?? data.input),
      names = Object.keys(book.api);
    if (data.script == null && data.layers) fromLayers(book.api, data);
    else
      run(
        String(data.script ?? ''),
        [...names, 'TABLE', 'INPUT', 'VALUE', 'V'],
        [...Object.values(book.api), book.TABLE, book.TABLE, Object.freeze({ ...values }), host]
      );
    return { book, fig: capped(book.done(order)) };
  };
  const spanOf = (a, b) => (a && b ? [Math.min(a[0], b[0]), Math.max(a[1], b[1])] : (a ?? b));
  // The call made ready to draw: its controls read, the script run at their values and at every probe, and the number
  // axes held at the union of what the runs draw, so they stay still while a control moves. Throws what cannot be drawn.
  const settled = (data, run, { host = {} } = {}) => {
    const list = fields(data.controls),
      values = Object.fromEntries(list.map((f) => [f.name, f.value])),
      { book, fig } = make(data, run, values, host);
    // What one run adds to an axis held still: its domain, or the one value it drew, never the padding around it.
    const reach = (ax) => (ax.flat !== undefined ? [ax.flat, ax.flat] : ax.domain);
    const said = [],
      hold = fig.all.map((p) => ({
        x: p.ax.x.kind !== 'names' ? reach(p.ax.x) : null,
        y: p.ax.y.kind !== 'names' ? reach(p.ax.y) : null,
      }));
    // The groups in the order the runs meet them: this run's first, then each new one as a later run meets it.
    const met = [...fig.groups];
    let reordered = false;
    for (const { f, v } of probes(list)) {
      try {
        const other = make(data, run, { ...values, [f.name]: v }, host).fig;
        if (other.groups.join('\u0000') !== fig.groups.join('\u0000')) reordered = true;
        for (const g of other.groups) if (!met.includes(g)) met.push(g);
        if (other.all.length !== fig.all.length) continue;
        other.all.forEach((p, i) => {
          for (const k of ['x', 'y'])
            if (hold[i][k] && p.ax[k].kind === fig.all[i].ax[k].kind && !!p.ax[k].log === !!fig.all[i].ax[k].log)
              hold[i][k] = spanOf(hold[i][k], reach(p.ax[k]));
        });
      } catch (e) {
        said.push(
          `With ${f.name} = ${shown(f, v)} the script fails: ${String(e.message).replace(/\.?$/, '.')}${where(e, data.script)}`
        );
        break;
      }
    }
    const pin = (g) => {
      g.all.forEach((p, i) => {
        for (const k of ['x', 'y'])
          if (hold[i]?.[k] && hold[i][k][0] < hold[i][k][1] && p.ax[k].kind !== 'names' && !p.ax[k].spec.domain)
            p.ax[k].domain = hold[i][k];
      });
      return g;
    };
    // Runs that meet the groups alike change nothing; others keep each group's color and place at every value.
    const order = reordered ? met : undefined;
    if (order) fig.order = order;
    pin(fig);
    return {
      fields: list,
      values,
      book,
      fig,
      said,
      pin,
      // The same call at new values, held to the same axes: what a moved control draws.
      again: (vals) => pin(make(data, run, vals, host, order).fig),
    };
  };
  // What one drawing says: its counts, the controls' values and every problem, as the page tells it at that width.
  const told = (plan, fig, sc) => {
    const c = check(fig, sc),
      all = [...plan.said, ...c.said],
      controls = plan.fields.length ? ` Controls: ${settings(plan.fields, plan.values)}.` : '';
    return {
      empty: !!c.empty,
      said: all,
      text: `${c.empty ? 'Nothing was drawn' : `Drawn: ${summary(fig, sc)}`}.${controls}${all.length ? ' ' + all.join(' ') : ''}`,
    };
  };
  // The marks a look is judged against (generic-plot.md 6.1): each mark type's items with their name, group, rank and own
  // values. Rank is 1 for the largest value of its type; a type with no values ranks its items in order.
  const MARKS_UP_TO = 5000;
  const marksOf = (fig) => {
    const out = {};
    for (const [type, items] of Object.entries(fig.types)) {
      const valued = items.filter((it) => typeof it.v.value === 'number'),
        order = valued.length === items.length ? [...items].sort((a, b) => b.v.value - a.v.value || a.i - b.i) : items,
        rank = new Map(order.map((it, i) => [it, i + 1]));
      out[type] = items.slice(0, MARKS_UP_TO).map((it) => ({
        name: it.name ?? null,
        group: it.group ?? null,
        rank: rank.get(it),
        v: it.v,
      }));
    }
    return out;
  };
  // The dry run: the call drawn at a chat's two widths with no page, and the receipt the model reads. `L` is the page's
  // look (Parchment light), `size` the page's text size at a width.
  const dry = (data, run, { L, look = plainLook, widths = [760, 360], size = C.textSize, host = {} } = {}) => {
    let plan, at;
    try {
      plan = settled(data, run, { host });
      // Some mistakes show only once there are places (a bracket on a group that is not there).
      at = widths.map((width) => {
        const sc = scene(plan.fig, { width, size: size(width), L, look });
        return { width, size: size(width), sc, ...told(plan, plan.fig, sc) };
      });
    } catch (e) {
      const said = failure(e, data.script);
      return { drawn: false, receipt: `This figure could not be drawn. ${said}`, problems: [said] };
    }
    const { fig } = plan;
    const problems = [...new Set(at.flatMap((w) => w.said))],
      first = at[0],
      controls = plan.fields.length ? ` Controls: ${settings(plan.fields, plan.values)}.` : '';
    const counts = first.empty ? 'Nothing was drawn' : `Drawn: ${summary(fig, first.sc)}`;
    return {
      drawn: !first.empty,
      receipt: `${counts}.${controls}${problems.length ? ' ' + problems.join(' ') : ''}`,
      problems,
      main: fig.main ?? 'point',
      marks: marksOf(fig),
      // What each width drew, in the receipt's words. Counts do not depend on the width; placement problems may.
      counts: Object.fromEntries(at.map(({ width, sc, empty }) => [width, empty ? '' : summary(fig, sc)])),
      widths: at.map(({ width, size: s, sc, text, said }) => ({ width, size: s, height: sc.height, text, said })),
    };
  };
  return {
    read,
    scene,
    check,
    summary,
    fromLayers,
    Mistake,
    say,
    fields,
    probes,
    shown,
    settings,
    where,
    failure,
    settled,
    told,
    marksOf,
    dry,
  };
};
