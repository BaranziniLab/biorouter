// The page side of the plot library: what `scene` answers, painted with the figure runtime's own helpers, so a plot has
// the same marks, words, reading, looks and pictures as every other figure.
//
// `plotPage(host, data)` draws one plot into `host`. It reads the runtime (window.BioRouterViz, the style, the look words)
// only when it is called: a report holds this file once in its head, before figure.js has run (generic-plot.md 6.3).
export const plotPage = (host, data) => {
  const V = window.BioRouterViz,
    S = window.__BR_VIZ_STYLE__,
    C = figureCore(S, V.measure),
    kit = plotKit(C, S, window.__BR_VIZ_LOOK_WORDS__),
    L = V.style;
  // The button that hands the values to the chat exists only where the chat can take a draft: a live answer or the side
  // panel. In history, a shared chat, a report or an application the controls still move and the button is not there.
  const asks =
    ['chat', 'panel'].includes(V.style.place) && !window.__BR_VIZ_IN_REPORT__ && !!window.__BR_VIZ_HOST_ASK__;
  let clips = 0;

  const paint = (svg, sc, size) => {
    const cut = (o) => {
      if (!o.clip) return undefined;
      const id = 'plot-clip' + ++clips,
        c = V.el(V.el(svg, 'defs'), 'clipPath', { id });
      V.el(c, 'rect', { x: o.clip[0], y: o.clip[1], width: o.clip[2], height: o.clip[3] });
      return `url(#${id})`;
    };
    const still0 = V.el(svg, 'g', { 'aria-hidden': 'true' });
    let over = null;
    for (const o of sc.ops) {
      const still = o.inset ? (over ??= V.el(svg, 'g', { 'aria-hidden': 'true' })) : still0;
      const st = o.st ?? (o.opacity != null ? { opacity: o.opacity } : undefined);
      if (/NaN|undefined|Infinity/.test(o.d ?? '') || o.box?.some((v) => !Number.isFinite(v))) continue;
      if (o.op === 'line')
        V.el(o.axis ? still : svg, 'path', {
          d: o.d,
          fill: o.fill ?? 'none',
          stroke: o.stroke,
          'stroke-width': o.width,
          'stroke-dasharray': o.dash || null,
          opacity: o.opacity,
          'data-s': o.s,
          'clip-path': cut(o),
          ...(o.round && { 'stroke-linejoin': 'round', 'stroke-linecap': 'round' }),
          ...(o.frame && { 'stroke-linecap': 'square' }),
        });
      else if (o.op === 'bar') {
        const b = o.flush ? [o.box[0] + 0.5, o.box[1], o.box[2] - 0.5, o.box[3]] : o.box,
          n = V.bar(svg, ...b, o.color, { 'data-s': o.s, look: st });
        if (o.m) o.m.el = n;
      } else if (o.op === 'tile') {
        const [a, b, c, d] = o.box,
          body = o.quiet ? { fill: L.fill } : o.flat ? { fill: o.color } : V.body(o.color),
          n = V.el(svg, 'rect', {
            x: a,
            y: b,
            width: Math.max(0.5, c - a),
            height: Math.max(0.5, d - b),
            'data-s': o.s,
            opacity: o.opacity,
            ...body,
            ...(!o.flat && !o.quiet && { 'stroke-width': 0 }),
          });
        if (o.m) {
          o.m.el = n;
          o.m.cell = true;
        }
      } else if (o.op === 'box') {
        const g = V.el(svg, 'g', { 'data-s': o.s, opacity: o.opacity }),
          ink = { stroke: L.ink, 'stroke-width': V.marks.boxLine, fill: 'none' },
          [a, b, c, d] = o.box;
        V.el(g, 'path', { d: o.whiskers, ...ink });
        o.m.el = V.el(g, 'rect', {
          x: a,
          y: b,
          width: c - a,
          height: d - b,
          ...ink,
          fill: o.tint ? V.body(o.color, true).fill : L.ground,
        });
        V.el(g, 'path', { d: o.median, stroke: L.ink, 'stroke-width': o.thin ? 2.25 : V.marks.median });
      } else if (o.op === 'region')
        V.region(V.el(svg, 'g', { 'clip-path': cut(o) }), o.d, o.color, { 'data-s': o.s, look: st });
      else if (o.op === 'field') {
        const g = V.el(svg, 'g', { 'data-s': o.s, 'clip-path': cut(o), opacity: o.opacity }),
          b = V.body(o.color, true);
        V.el(g, 'path', { d: o.d, fill: b.fill, ...(o.see && { 'fill-opacity': 0.7 }) });
        if (o.top || o.edge)
          V.el(g, 'path', {
            d: o.top ?? o.edge,
            fill: 'none',
            stroke: V.lineOf(o.color),
            'stroke-width': 1.5,
            'stroke-linejoin': 'round',
          });
      } else if (o.op === 'wash')
        V.el(svg, 'path', {
          d: o.d,
          fill: o.color,
          opacity: V.marks.band * (o.opacity ?? 1),
          'data-s': o.s,
          'clip-path': cut(o),
        });
      else if (o.op === 'shade')
        V.el(svg, 'rect', {
          x: o.box[0],
          y: o.box[1],
          width: o.box[2] - o.box[0],
          height: o.box[3] - o.box[1],
          fill: o.color,
          opacity: o.opacity,
        });
      else if (o.op === 'points') {
        if (o.marks.length) V.points(svg, o.marks, o.d);
      } else if (o.op === 'names')
        V.nameMarks(svg, o.picks, o.marks, { plot: o.plot, size, rules: o.segments, boxes: o.boxes, most: o.most });
      else if (o.op === 'ends') {
        // Lines that end together are named beside the plot; a line that stops short is named just past its end.
        const by = new Map();
        for (const it of o.items) {
          const k = [...by.keys()].find((v) => Math.abs(v - it.x) < 2) ?? it.x;
          (by.get(k) ?? by.set(k, []).get(k)).push(it);
        }
        for (const [x0, items] of by)
          V.endLabels(svg, items, {
            plot: { ...o.plot, right: x0 < o.plot.right - (o.plot.right - o.plot.left) * 0.08 ? x0 + 4 : o.plot.right },
            size,
          });
      } else if (o.op === 'sizes') {
        const g = V.el(svg, 'g');
        let at = o.x;
        if (o.title) {
          V.write(g, o.title, { x: at, y: o.mid + size * 0.35, 'font-size': size });
          at += V.measure(o.title, size) + 10;
        }
        for (const it of o.items) {
          V.el(g, 'circle', { cx: at + it.r, cy: o.mid, r: it.r, fill: 'none', stroke: o.color, 'stroke-width': 1 });
          at += it.r * 2 + 4;
          V.write(g, it.text, { x: at, y: o.mid + size * 0.35, 'font-size': size });
          at += V.measure(it.text, size) + 12;
        }
      } else if (o.op === 'word') {
        const lines = [o.text].flat(),
          at = {
            fill: o.color,
            'font-size': o.size,
            'text-anchor': o.anchor,
            'font-style': o.italic ? 'italic' : null,
            'data-s': o.s,
            ...(o.tick && { 'data-tick': o.tick }),
          };
        V.write(
          ['tick', 'axis', 'panel', 'letter'].includes(o.role) ? still : svg,
          lines.length > 1 ? lines : lines[0],
          o.turned ? { ...at, transform: `translate(${o.x} ${o.y}) rotate(-90)` } : { ...at, x: o.x, y: o.y }
        );
      } else if (o.op === 'ramp') {
        const g = V.el(svg, 'g'),
          w0 = o.title ? V.measure(o.title, size) + 12 : 0,
          w1 = V.measure(o.lo, size) + 8;
        if (o.title) V.write(g, o.title, { x: o.x, y: size * 0.95 + o.y, 'font-size': size });
        V.write(g, o.lo, { x: o.x + w0, y: size * 0.95 + o.y, 'font-size': size });
        for (let i = 0; i < 40; i++)
          V.el(g, 'rect', {
            x: o.x + w0 + w1 + (o.w * i) / 40,
            y: size * 0.3 + o.y,
            width: o.w / 40 + 0.5,
            height: o.h,
            fill: o.at(i / 39),
          });
        V.write(g, o.hi + o.unit, { x: o.x + w0 + w1 + o.w + 8, y: size * 0.95 + o.y, 'font-size': size });
      }
    }
  };

  // The page's policy runs no eval: the script is put into the page as an inline script, as a custom figure's is.
  // A courtesy, not a guard (the page's policy and sandbox are): these names are undefined in an outer function, so a
  // well-meant request fails at once with a clear error, and the script's own `const top = ...` still declares in its
  // own scope. The script starts on the second line of figure-script.js, as the kit's `where` expects.
  const SHADOW = [
    'fetch',
    'XMLHttpRequest',
    'WebSocket',
    'EventSource',
    'importScripts',
    'open',
    'navigator',
    'location',
    'parent',
    'top',
  ];
  const run = (script, names, values) => {
    let err = null;
    window.__plotArgs = values;
    window.__plotErr = (e) => {
      err = e;
    };
    const s = document.createElement('script');
    s.textContent = `(function(${SHADOW.join(',')}){return function(${names.join(',')}){"use strict";try{\n${script}\n}catch(e){window.__plotErr(e)}}})().apply(null,window.__plotArgs);\n//# sourceURL=figure-script.js`;
    const seen = (ev) => {
      if (ev.filename?.endsWith('figure-script.js')) {
        err = ev.error ?? new SyntaxError(ev.message);
        ev.preventDefault();
      }
    };
    addEventListener('error', seen, true);
    document.body.append(s);
    removeEventListener('error', seen, true);
    s.remove();
    delete window.__plotArgs;
    if (err) throw err;
  };

  // ── Controls: one row under the caption (interact.md 5.3). A move runs the script again with VALUE.
  const CSS = [
    '.fig-controls{display:flex;flex-wrap:wrap;gap:12px 32px;margin:16px 0 0}',
    '.fig-control{display:grid;gap:6px;width:200px;font-size:14px}',
    '.fig-control-head{display:flex;gap:8px;align-items:center}',
    '.fig-control-head>span:first-of-type{color:var(--fig-muted)}',
    '.fig-control-value{color:var(--fig-ink);margin-left:auto}',
    '.fig-control-line{display:flex;gap:8px;align-items:center}',
    '.fig-control input[type=range]{width:100%;margin:0;accent-color:var(--fig-ink);height:28px}',
    '.fig-control select{font:inherit;color:var(--fig-ink);background:transparent;' +
      'border:1px solid color-mix(in srgb,var(--fig-ink) 25%,transparent);border-radius:4px;height:28px;padding:0 6px}',
    '.fig-use,.fig-play{font:500 14px/1 var(--fig-font);color:var(--fig-ink);background:transparent;' +
      'border:1px solid color-mix(in srgb,var(--fig-ink) 25%,transparent);border-radius:4px;height:28px;' +
      'padding:0 10px;cursor:pointer}',
    '.fig-use{align-self:end;margin-left:auto}',
    '.fig-play{flex:none}',
    '@media (max-width:420px){.fig-control{width:100%}}',
  ].join('');
  const controlRow = (fields, values, moved0) => {
    // Use these values: a secondary button at the row's end, its place kept, shown once something moved. It prepares a
    // draft in the chat (biorouter-artifact-draft) and never sends. It names no title: the host already puts the
    // figure's title first, cleaned to one line.
    const use = document.createElement('button');
    use.type = 'button';
    use.className = 'fig-use';
    use.textContent = 'Use these values';
    use.style.visibility = 'hidden';
    use.hidden = !asks;
    use.addEventListener('click', () =>
      V.ask(['Use these values:', ...fields.map((f) => `${f.label}: ${kit.shown(f, values[f.name])}`)].join('\n'))
    );
    const moved = () => {
      use.style.visibility = 'visible';
      moved0();
    };
    const row = document.createElement('div');
    row.className = 'fig-controls';
    row.setAttribute('role', 'group');
    row.setAttribute('aria-label', 'Controls for the figure');
    let timer = null;
    const stop = () => {
      clearInterval(timer);
      timer = null;
    };
    for (const f of fields) {
      const cell = document.createElement('label'),
        top = document.createElement('span'),
        name = document.createElement('span'),
        now = document.createElement('span');
      cell.className = 'fig-control';
      top.className = 'fig-control-head';
      name.textContent = f.label;
      now.className = 'fig-control-value';
      top.append(name, now);
      cell.append(top);
      const say = () => {
        now.textContent = kit.shown(f, values[f.name]);
      };
      if (f.type === 'number' || f.type === 'frames') {
        const input = document.createElement('input');
        input.type = 'range';
        const n =
          f.type === 'frames' ? f.values.length - 1 : f.log || !f.step ? 200 : Math.round((f.max - f.min) / f.step);
        const fromPos = (i) =>
          f.type === 'frames'
            ? f.values[i]
            : f.log
              ? f.min * (f.max / f.min) ** (i / n)
              : f.min + (i * (f.max - f.min)) / n;
        const toPos = (v) =>
          f.type === 'frames'
            ? Math.max(0, f.values.indexOf(v))
            : f.log
              ? Math.round((Math.log(v / f.min) / Math.log(f.max / f.min)) * n)
              : Math.round(((v - f.min) / (f.max - f.min)) * n);
        Object.assign(input, { min: 0, max: n, step: 1, value: toPos(values[f.name]) });
        const set = (i) => {
          let v = fromPos(i);
          if (f.type === 'number' && f.step && !f.log) v = Math.round(v / f.step) * f.step;
          if (f.type === 'number' && f.log) v = +v.toPrecision(2);
          values[f.name] = v;
          say();
          moved();
        };
        input.addEventListener('input', () => set(+input.value));
        input.setAttribute('aria-valuetext', kit.shown(f, values[f.name]));
        if (f.type === 'frames') {
          const play = document.createElement('button');
          play.type = 'button';
          play.className = 'fig-play';
          play.textContent = 'Play';
          play.setAttribute('aria-label', `Play ${f.label}`);
          const go = (i) => {
            input.value = i;
            set(i);
            input.setAttribute('aria-valuetext', kit.shown(f, values[f.name]));
          };
          play.addEventListener('click', () => {
            if (timer) {
              stop();
              play.textContent = 'Play';
              return;
            }
            play.textContent = 'Pause';
            let i = +input.value >= n ? 0 : +input.value;
            go(i);
            timer = setInterval(
              () => {
                i += 1;
                if (i > n) {
                  stop();
                  play.textContent = 'Play';
                  return;
                }
                go(i);
              },
              Math.max(80, f.every ?? 400)
            );
          });
          input.addEventListener('pointerdown', () => {
            if (timer) {
              stop();
              play.textContent = 'Play';
            }
          });
          window.__play = (i) => go(Math.min(n, i));
          const line = document.createElement('span');
          line.className = 'fig-control-line';
          line.append(play, input);
          cell.append(line);
          if (f.autoplay && !matchMedia('(prefers-reduced-motion: reduce)').matches) queueMicrotask(() => play.click());
        } else cell.append(input);
      } else if (f.type === 'choice') {
        const pick = document.createElement('select');
        for (const o of f.options) {
          const op = document.createElement('option');
          op.value = op.textContent = String(o);
          pick.append(op);
        }
        pick.value = String(values[f.name]);
        pick.addEventListener('change', () => {
          values[f.name] = f.options.find((o) => String(o) === pick.value);
          say();
          moved();
        });
        cell.append(pick);
      } else {
        const box = document.createElement('input');
        box.type = 'checkbox';
        box.checked = !!values[f.name];
        box.setAttribute('role', 'switch');
        box.addEventListener('change', () => {
          values[f.name] = box.checked;
          say();
          moved();
        });
        top.prepend(box);
      }
      say();
      row.append(cell);
    }
    row.append(use);
    const cap = host.querySelector(':scope > .fig-caption');
    cap ? cap.after(row) : host.append(row);
    if (!document.getElementById('fig-controls-style')) {
      const st = document.createElement('style');
      st.id = 'fig-controls-style';
      st.textContent = CSS;
      document.head.append(st);
    }
  };

  // ── The figure
  const { height } = data,
    title = data.title,
    script = data.script;
  let plan, fig;
  try {
    plan = kit.settled(data, run, { host: V });
    fig = plan.fig;
  } catch (e) {
    V.fail('This figure could not be drawn.', kit.failure(e, script));
    return;
  }
  const plain = V.useLook('plot.' + (fig.main ?? 'point'), { marks: fig.types }),
    look = plain.on ? plain : undefined;
  if (look) for (const [type, items] of Object.entries(fig.types)) look.use(type, items);
  // One scene for each width and text size, kept until the figure changes (a moved control).
  let kept = new Map();
  const sceneAt = (width, size, view, ends = true) => {
    if (view) return kit.scene(fig, { width, size, L, look, view, ends });
    const k = `${width}|${size}|${ends}`;
    if (!kept.has(k)) kept.set(k, kit.scene(fig, { width, size, L, look, ends }));
    return kept.get(k);
  };
  let first;
  try {
    first = sceneAt(760, 15);
  } catch (e) {
    // Some mistakes show only once there are places (a bracket on a group that is not there).
    V.fail('This figure could not be drawn.', kit.failure(e, script));
    return;
  }
  // The data table lists every table the script read: one table its columns, several a Table column first.
  const tables = [...plan.book.known.values()],
    one = tables.length === 1;
  const columns = one ? tables[0].names : ['Table', ...new Set(tables.flatMap((t) => t.names))],
    rows = one
      ? tables[0].rows.map((r) => columns.map((c) => r[c] ?? null))
      : tables.flatMap((t, i) => t.rows.map((r) => [i + 1, ...columns.slice(1).map((c) => r[c] ?? null)]));
  const flat = first.solo && !fig.mains[0].cat && first.solo.xTicks,
    lines = first.cursor,
    fields = plan.fields;
  window.__scene = null;
  V.figure(host, {
    title: undefined,
    key: first.key.length > 1 || (first.key.length === 1 && fig.groups.length > 1) ? first.key : undefined,
    // Lines are named at their ends where the names fit and touch nothing; at other widths the key names them.
    direct: fig.ends ? (width, size) => sceneAt(width, size).ends : undefined,
    label: title,
    cursor: lines,
    select: flat && !first.solo.warped && !fields.length ? (lines ? 'x' : 'xy') : undefined,
    data: rows.length
      ? { columns, rows: rows.map((r) => r.map((v) => (v && typeof v === 'object' ? JSON.stringify(v) : v))) }
      : undefined,
    height: (w, size) => Math.max(height ?? 0, sceneAt(w, size, null, V.ends()).height),
    order: (a, b) => a.q - b.q,
    draw(svg, { width, size }) {
      const sc = sceneAt(width, size, svg.view, V.ends());
      sc.size = size;
      window.__scene = sc;
      window.__fig = fig;
      window.__kit = kit;
      window.__marks = sc.marks;
      svg.setAttribute('height', Math.max(height ?? 0, sc.height));
      svg.setAttribute('viewBox', `0 0 ${width} ${Math.max(height ?? 0, sc.height)}`);
      if (sc.solo) svg.axes = sc.solo;
      paint(svg, sc, size);
      const told = kit.told(plan, fig, sc);
      window.__said = told.said;
      window.__told = told.text;
      if (told.empty) {
        V.fail('The plot holds no mark.', told.said.join(' '));
        return [];
      }
      if (told.said.length && !svg.view) V.flaw(told.said.join(' '), '');
      return sc.marks;
    },
  });
  if (fields.length)
    controlRow(fields, plan.values, () => {
      try {
        fig = plan.again(plan.values);
        plan.fig = fig;
        kept = new Map();
        if (look) for (const [type, items] of Object.entries(fig.types)) look.use(type, items);
        host.redraw();
      } catch (e) {
        V.flaw(`With ${kit.settings(fields, plan.values)} the script fails: ${e.message}`, '');
      }
    });
};
