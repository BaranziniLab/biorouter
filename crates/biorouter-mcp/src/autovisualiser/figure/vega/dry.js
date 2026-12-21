// The figure worker's vega role (crates/biorouter/src/figure_worker.rs): a Vega-Lite or Vega spec in, compiled,
// parsed in AST mode, run in a headless View (renderer none, expressions run by vega-interpreter, so nothing is
// compiled from a string), and the scenegraph read back as the answer
//   {drawn, receipt, problems, marks, counts, seen}
// Text is measured with the font width table through vega.textMetrics.width, the one hook Vega exports for it.
//
// A plain script that evaluates to a function of the font width table, which returns {start(specText, preview), take()}:
// start begins the figure, the host runs promise jobs and timers until none is left, and take returns the answer as
// JSON text. start runs the figure's first pass itself rather than queueing it: Boa 0.21 panics when a loop limit
// ends a promise job (it cannot make the limit a rejection), so the work that most often reaches the limit (data
// transforms on the first pass) stays out of one, and the limit's own sentence reaches the model. It runs the same in Boa and in Node (scripts/figure-vega-reference.mjs), after shims.js,
// canvas-shim.js, vega, vega-lite and vega-interpreter.
(function (FW) {
  'use strict';
  const g = globalThis;
  const vega = g.vega;
  const vegaLite = g.vegaLite;
  const vegaInterpreter = g.vegaInterpreter;
  // How a receipt opens when nothing was drawn (plot_runner::NOT_DRAWN).
  const NOT_DRAWN = 'This figure could not be drawn.';
  // Boxes kept per mark type, strings kept as seen, and problems kept: the answer stays small.
  const MARKS_UP_TO = 5000;
  const TEXTS_UP_TO = 500;
  const PROBLEMS_UP_TO = 20;
  const PREVIEW_ITEMS_UP_TO = 4000;
  const PREVIEW_SVG_CHARS_UP_TO = 512 * 1024;
  const LABELS_UP_TO = 128;
  const LABEL_PROBES_UP_TO = 100000;
  const PAPER_INKS = new Set(['#2a2520', '#f4f0e6']);
  const clip = (value, most) => {
    const s = String(value);
    return s.length > most ? s.slice(0, most - 1) + '…' : s;
  };
  const round = (v) => Math.round(v * 10) / 10;

  // ---- text, measured with the font width table ----------------------------------------------------------------
  const widthOf = (text, size) => {
    let w = 0;
    for (const c of String(text)) w += FW.widths[c] ?? FW.missing;
    return (w * size) / FW.unitsPerEm;
  };
  g.__br_text_width = widthOf;
  const fontSize = (item) => (item.fontSize != null ? +item.fontSize || 0 : 11);
  // Vega's own measure trims the text and shortens it to item.limit with an ellipsis first. Those helpers are not
  // exported, so the same steps are done here, with the table's widths.
  const shorten = (item, text, size) => {
    let limit = +item.limit;
    const width = (t) => widthOf(t, size);
    if (width(text) < limit) return text;
    const ellipsis = item.ellipsis || '…';
    let lo = 0;
    let hi = text.length;
    let mid;
    limit -= width(ellipsis);
    if (item.dir === 'rtl') {
      while (lo < hi) {
        mid = (lo + hi) >>> 1;
        if (width(text.slice(mid)) > limit) lo = mid + 1;
        else hi = mid;
      }
      return ellipsis + text.slice(lo);
    }
    while (lo < hi) {
      mid = 1 + ((lo + hi) >>> 1);
      if (width(text.slice(0, mid)) < limit) lo = mid;
      else hi = mid - 1;
    }
    return text.slice(0, lo) + ellipsis;
  };
  vega.textMetrics.width = (item, text) => {
    const size = fontSize(item);
    let s = text == null ? '' : String(text).trim();
    if (!(size > 0) || !s) return 0;
    if (item.limit > 0) s = shorten(item, s, size);
    return widthOf(s, size);
  };

  const opaque = (ink) => typeof ink === 'string' && /^#[0-9a-f]{6}$/i.test(ink);

  // Vega-Lite's generated point overlay copies the line's tooltip and clip but drops its literal color.
  function linePointInk(spec, config = spec.config) {
    const { mark, encoding } = spec;
    if (encoding?.color || encoding?.stroke || encoding?.fill || config?.style ||
        config?.point?.color || config?.point?.stroke || config?.point?.fill || config?.line?.stroke) return;
    if (mark?.type === 'line' && mark.point === true && opaque(mark.color) &&
        !mark.style && !mark.fill && !mark.stroke) mark.point = { color: mark.color };
    if (spec.spec) linePointInk(spec.spec, config);
    for (const key of ['layer', 'concat', 'hconcat', 'vconcat']) {
      if (Array.isArray(spec[key])) for (const child of spec[key]) linePointInk(child, config);
    }
  }

  // Give the first and last observations room without separating points,
  // intervals, event rules and ticks that share the same instant.
  function insetTimeScales(spec) {
    const panel = spec.facet ? spec.spec : spec;
    if (!panel || spec.autosize || spec.config?.autosize || spec.config?.scale ||
        spec.resolve?.scale || panel.resolve?.scale) return;
    const layers = panel.layer || [panel];
    if (!Array.isArray(layers)) return;
    const marks = layers.map(({ mark }) => mark?.type || mark);
    if (!marks.some((m) => ['point', 'circle', 'square', 'line'].includes(m)) ||
        marks.some((m) => !['point', 'circle', 'square', 'line', 'rule', 'text', 'tick', 'area'].includes(m))) return;
    const automatic = ({ field, type, scale = {}, aggregate, bin, timeUnit }) =>
      type === 'temporal' && typeof field === 'string' && !aggregate && !bin && !timeUnit &&
      scale && typeof scale === 'object' && Object.keys(scale).every((key) =>
        key === 'type' && ['time', 'utc'].includes(scale.type));
    const channels = panel.layer ? [panel, ...layers] : layers;
    for (const [axis, span] of [['x', panel.width], ['y', panel.height]]) {
      if (!Number.isFinite(span) || span < 48 || channels.some((layer) => layer.encoding?.[axis + '2'])) continue;
      const bindings = channels.map((layer) => layer.encoding?.[axis]).filter(Boolean);
      if (!bindings.length || !bindings.every(automatic)) continue;
      const padding = Math.min(12, span / 8);
      for (const binding of bindings) binding.scale = { ...binding.scale, padding };
      if (axis === 'x' && spec.padding === undefined && spec.config?.padding === undefined) {
        spec.padding = { left: 10, right: 10, top: 5, bottom: 5 };
      }
    }
  }

  // Keep short categories upright only when every label fits its band.
  // For transformed data Vega-Lite chooses its usual axis layout.
  function shortCategories(spec) {
    const rows = spec.data?.values;
    if (!Array.isArray(rows) || !rows.length || rows.length > PREVIEW_ITEMS_UP_TO ||
        !Number.isFinite(spec.width) || spec.transform || spec.autosize || spec.resolve?.scale?.x ||
        !spec.config || spec.config.scale || spec.encoding?.x2) return;
    const layers = spec.layer || [];
    if (!Array.isArray(layers) ||
        layers.some((layer) => !layer.mark || layer.transform || layer.data || layer.encoding?.x2)) return;
    const bindings = [spec, ...layers].map((layer) => layer.encoding?.x).filter(Boolean);
    const x = bindings[0];
    if (!['nominal', 'ordinal'].includes(x?.type) || typeof x.field !== 'string') return;
    if (bindings.some((binding) => binding.type !== x.type || binding.field !== x.field ||
        binding.axis === null || (binding.sort && typeof binding.sort !== 'string') ||
        Object.keys(binding).some((key) => !['field', 'type', 'title', 'axis', 'sort'].includes(key)))) return;
    const axes = bindings.map((binding) => binding.axis);
    for (const [name, style] of Object.entries(spec.config)) {
      if (name.startsWith('axis')) axes.push(style);
    }
    let size = 15;
    for (const axis of axes) {
      if (!axis) continue;
      if (axis.labelAngle != null || axis.values || axis.labelExpr || axis.format ||
          axis.formatType || axis.style || axis.labelFontWeight) return;
      if (axis.labelFontSize != null) {
        if (!Number.isFinite(axis.labelFontSize)) return;
        size = Math.max(size, axis.labelFontSize);
      }
    }
    const labels = new Set();
    let width = 0;
    for (const row of rows) {
      const label = row?.[x.field];
      if (typeof label !== 'string' && typeof label !== 'number') return;
      labels.add(label);
      width = Math.max(width, widthOf(label, size));
      if ((width + 12) * labels.size > spec.width) return;
    }
    for (const binding of bindings) binding.axis = { ...binding.axis, labelAngle: 0 };
  }

  // ---- the scenegraph, read back ---------------------------------------------------------------------------------
  // Marks whose items are the points of one shape: one line is one shape, whatever its points.
  const ONE_SHAPE = new Set(['line', 'area', 'trail']);
  const TITLES = new Set(['axis-title', 'legend-title', 'title-text', 'title-subtitle']);
  const textOf = (item) => {
    const t = item.text;
    return (Array.isArray(t) ? t.join(' ') : t == null ? '' : String(t)).trim();
  };

  // A whole series shares one bounding box, including the empty space between peaks.
  // Trace its strokes with Vega's own curves. A translucent band's interior stays usable.
  function pathObstacles({ mark, ox, oy }, obstacles) {
    const { items, marktype } = mark;
    const first = items[0];
    if (!first || first.opacity === 0) return;
    const area = marktype === 'area';
    const radius = first.stroke && first.strokeOpacity !== 0 ? (first.strokeWidth ?? 1) / 2 : 0;
    if (area && first.fill && (first.opacity ?? 1) * (first.fillOpacity ?? 1) > 0.5) {
      obstacles.push({ box: mark.bounds.clone().translate(ox, oy) });
      return;
    }
    const segment = (x, y, u, v, r) => {
      const box = new vega.Bounds().set(x, y, u, v).expand(r);
      obstacles.push({ box, segment: [x, y, u, v], radius: r });
    };
    if (marktype === 'trail') {
      let last;
      for (const item of items) {
        if (last && item.defined !== false) {
          segment(ox + (last.x || 0), oy + (last.y || 0), ox + (item.x || 0), oy + (item.y || 0),
            radius + Math.max(last.size || 1, item.size || 1) / 2);
        }
        last = item.defined === false ? null : item;
      }
      return;
    }
    if (!area && !radius) return;
    let x, y, startX, startY;
    const curve = vega.pathCurves(first.interpolate || 'linear', first.orient, first.tension)({
      moveTo(u, v) {
        x = startX = u;
        y = startY = v;
      },
      lineTo(u, v) {
        segment(x, y, u, v, radius);
        x = u;
        y = v;
      },
      bezierCurveTo(a, b, c, d, u, v) {
        // Cubics stay inside their control hull.
        obstacles.push({ box: new vega.Bounds().set(x, y, u, v).add(a, b).add(c, d).expand(radius) });
        x = u;
        y = v;
      },
      closePath() { this.lineTo(startX, startY); },
    });
    for (let i = 0; i < items.length; ++i) {
      if (items[i].defined === false) continue;
      const start = i;
      if (area) curve.areaStart();
      curve.lineStart();
      while (i < items.length && items[i].defined !== false) {
        const item = items[i++];
        curve.point(ox + (item.x || 0), oy + (item.y || 0));
      }
      curve.lineEnd();
      if (area) {
        const horizontal = first.orient === 'horizontal';
        curve.lineStart();
        for (let j = i - 1; j >= start; --j) {
          const item = items[j];
          curve.point(ox + (item.x || 0) + (horizontal ? item.width || 0 : 0),
            oy + (item.y || 0) + (horizontal ? 0 : item.height || 0));
        }
        curve.lineEnd();
        curve.areaEnd();
      }
    }
  }

  function hasTextColor(spec, inherited = false) {
    const encoded = inherited || spec.encoding?.color != null || spec.encoding?.fill != null;
    const mark = spec.mark;
    if ((mark?.type || mark) === 'text') {
      return encoded || mark.color != null || mark.fill != null || mark.style != null;
    }
    if (spec.spec && hasTextColor(spec.spec, encoded)) return true;
    return ['layer', 'concat', 'hconcat', 'vconcat'].some((key) =>
      Array.isArray(spec[key]) && spec[key].some((child) => hasTextColor(child, encoded)));
  }

  function contrastOnFill(items, cell) {
    if (typeof cell.fill !== 'string' || (cell.opacity ?? 1) !== 1 || (cell.fillOpacity ?? 1) !== 1) return;
    const bg = vega.expressionFunction('rgb')(cell.fill);
    if (bg.opacity !== 1) return;
    const contrast = vega.expressionFunction('contrast');
    for (const item of items) {
      if (PAPER_INKS.has(item.fill) && contrast(bg, item.fill) < 4.5) {
        item.fill = contrast(bg, '#FFFFFF') >= 4.5 ? '#FFFFFF' : '#000000';
      }
    }
  }

  // When a caption uses its series' color scale, adjust only its ink on
  // light paper. Require a visible data anchor of that same hue and position.
  function contrastSeries(spec, vg, labels, paths, obstacles, backdrop) {
    const contrast = vega.expressionFunction('contrast');
    if (spec.background !== '#ffffff' || !Array.isArray(spec.layer) || spec.view ||
        spec.config?.view?.fill || spec.config?.style || spec.encoding?.fill ||
        !opaque(backdrop) || contrast(spec.background, backdrop) > 1.3) return;
    const fields = new Set();
    for (const layer of spec.layer) {
      const type = layer.mark?.type || layer.mark;
      if (!['line', 'point', 'circle', 'square', 'text', 'rule'].includes(type) || layer.encoding?.fill) return;
      const color = layer.encoding?.color || spec.encoding?.color;
      if (!color || ((type === 'text' || type === 'rule') && color.value != null && !color.condition)) continue;
      if (color.type !== 'nominal' || typeof color.field !== 'string' || color.condition || color.scale === null) return;
      if (type === 'text') {
        if (layer.mark.color || layer.mark.fill || layer.mark.style) return;
      } else if (type !== 'rule') fields.add(color.field);
    }
    if (fields.size !== 1) return;
    const names = new Set();
    for (const mark of vg.marks) {
      const fill = mark.encode?.update?.fill;
      if (mark.type === 'text' && mark.name && fill?.scale && fields.has(fill.field)) names.add(mark.name);
    }
    if (!names.size) return;
    const anchors = new Set();
    for (const { data, mark, ox, oy } of paths) {
      const stroke = mark.items[0].stroke;
      if (!data || mark.marktype !== 'line' || !opaque(stroke)) continue;
      for (const p of mark.items) {
        if (p.defined !== false) anchors.add([ox + p.x, oy + p.y, stroke].join(','));
      }
    }
    for (const { type, item, x, y } of obstacles) {
      if (type !== 'symbol' || item.mark.role !== 'mark') continue;
      const paint = item.fill && item.fill !== 'transparent' ? item.fill : item.stroke;
      if (opaque(paint)) anchors.add([x, y, paint].join(','));
    }
    for (const { items, x, y } of labels.values()) {
      const item = items[0];
      if (items.length !== 1 || !names.has(item.mark.name) || (item.opacity ?? 1) !== 1 ||
          (item.fillOpacity ?? 1) !== 1 || item.stroke || item.blend || !opaque(item.fill) ||
          !anchors.has([x, y, item.fill].join(',')) || contrast(backdrop, item.fill) >= 4.5) continue;
      const color = vega.expressionFunction('rgb')(item.fill);
      for (let step = 1; step <= 12; ++step) {
        const ink = color.darker(step / 5).formatHex();
        if (contrast(backdrop, ink) >= 4.5) { item.fill = ink; break; }
      }
    }
  }

  // Work in one coordinate system across layers, but keep each label in its own panel.
  // Every original label reserves its box until it has a safe replacement. The worker
  // never erases text or moves a data point to make an annotation fit.
  function crowdedAnnotations(view, spec, vg) {
    const obstacles = [], paths = [], labels = new Map(), plots = new Set();
    const cells = new Map();
    const center = (x, y) => Math.round(x) + ',' + Math.round(y);
    const rgb = vega.expressionFunction('rgb');
    const painted = (color) => color && (typeof color !== 'string' || color.length > 128 || rgb(color).opacity > 0);
    const visible = (item) => item && item.opacity !== 0 && (
      (item.fillOpacity !== 0 && painted(item.fill)) ||
      (item.strokeOpacity !== 0 && item.strokeWidth !== 0 && painted(item.stroke)));
    let remaining = PREVIEW_ITEMS_UP_TO;
    let backdrop = spec.background;
    function visit(group, ox, oy, panel) {
      if (group.width > 0 && group.height > 0) {
        const frame = new vega.Bounds().set(ox, oy, ox + group.width, oy + group.height);
        if (!panel || !panel.equals(frame)) panel = frame;
      }
      for (const mark of group.items || []) {
        const type = mark.marktype;
        remaining -= mark.items.length;
        if (remaining < 0) return;
        if (mark.role === 'axis-grid') {
          // Hairline grids are not obstacles. Check text against their darkest possible ink.
          if (backdrop && mark.items.length) {
            const grid = spec.config?.axis?.gridColor;
            backdrop = mark.items.every((i) => i.stroke === grid && (i.strokeWidth ?? 1) <= 1 && !i.blend) ? grid : null;
          }
          continue;
        }
        const data = !mark.role || mark.role === 'mark';
        if (ONE_SHAPE.has(type)) {
          if (visible(mark.items[0])) paths.push({ mark, ox, oy, panel, data });
          continue;
        }
        for (const item of mark.items) {
          if (item.opacity === 0) continue;
          const x = ox + (item.x || 0), y = oy + (item.y || 0);
          if (type === 'group') {
            visit(item, x, y, panel);
            continue;
          }
          if (!item.bounds || item.bounds.empty() || !visible(item)) continue;
          if (data && type !== 'text') plots.add(panel);
          const box = item.bounds.clone().translate(ox, oy);
          if (type === 'text' && data && !item.angle &&
              !item.radius && item.theta == null && panel && panel.contains(x, y)) {
            const text = textOf(item);
            if (!text || !box.width() || !box.height()) continue;
            // A second pass of the same words at the same position can be a halo.
            const key = [x, y, box.x1, box.y1, box.x2, box.y2, clip(text, 200)].join(',');
            if (!labels.has(key)) {
              const label = { box, x, y, panel, items: [] };
              labels.set(key, label);
              obstacles.push(label);
            }
            labels.get(key).items.push(item);
          } else if (type === 'rule') {
            const segment = [x, y, ox + (item.x2 ?? item.x ?? 0), oy + (item.y2 ?? item.y ?? 0)];
            obstacles.push({ box, segment, radius: (item.strokeWidth ?? 1) / 2 });
          } else {
            const obstacle = { box, type, x, y, item };
            if (data && type === 'rect') {
              cells.set(center((box.x1 + box.x2) / 2, (box.y1 + box.y2) / 2), obstacle);
            }
            obstacles.push(obstacle);
          }
        }
      }
    }
    for (const group of view.scenegraph().root.items) visit(group, group.x || 0, group.y || 0);
    if (!labels.size || remaining < 0) return false;
    const themeInk = PAPER_INKS.has(spec.config?.text?.color) && !spec.config.text.fill && !hasTextColor(spec);
    // A matrix can contain many cells. Determine their ink in one linear pass
    // before spending the separate collision budget on movable annotations.
    const queue = [];
    for (const label of labels.values()) {
      const cell = cells.get(center(label.x, label.y));
      if (cell && cell.box.encloses(label.box)) {
        if (themeInk) contrastOnFill(label.items, cell.item);
      } else queue.push(label);
    }
    const initial = queue.length;
    if (initial > LABELS_UP_TO) return true;
    if (!initial) return false;
    for (const path of paths) {
      const before = obstacles.length;
      pathObstacles(path, obstacles);
      if (path.data && obstacles.length > before) plots.add(path.panel);
    }
    let probes = LABEL_PROBES_UP_TO, crowded = false;
    const directions = [[0, -1], [0, 1], [1, 0], [-1, 0], [1, -1], [-1, -1], [1, 1], [-1, 1]];
    for (let i = 0; i < queue.length; ++i) {
      const label = queue[i];
      const { box, x, y, panel } = label;
      const w = box.width(), h = box.height();
      probes -= obstacles.length;
      if (probes < 0) return true;
      const reach = new vega.Bounds().set(x - w - 24, y - h - 24, x + w + 24, y + h + 24).union(box);
      const near = obstacles.filter((o) => o !== label && reach.intersects(o.box));
      // A number printed inside its cell or bar belongs there.
      const cell = near.findLast((o) => o.type === 'rect' && o.box.contains(x, y) &&
        o.box.contains(box.x1 + w / 2, box.y1 + h / 2) &&
        (o.box.encloses(box) || o.box.clone().expand(-1).contains(x, y)));
      if (cell) {
        if (!cell.box.encloses(box)) crowded = true;
        else if (themeInk) contrastOnFill(label.items, cell.item);
        continue;
      }
      const anchored = near.some((o) => o.type === 'symbol' && o.x === x && o.y === y);
      const clear = (candidate, gap, edgeGap = 0) => {
        if (!panel.encloses(candidate)) return false;
        const check = edgeGap ? obstacles : near;
        probes -= check.length;
        if (probes < 0) return false;
        const area = candidate.clone().expand(gap);
        const cx = candidate.x1 + w / 2, cy = candidate.y1 + h / 2;
        for (const o of check) {
          if (o === label) continue;
          if (candidate !== box && anchored && o.type === 'symbol' && (o.x !== x || o.y !== y)) {
            if (edgeGap) {
              const dx = Math.max(candidate.x1 - o.x, 0, o.x - candidate.x2);
              const dy = Math.max(candidate.y1 - o.y, 0, o.y - candidate.y2);
              if (Math.hypot(dx, dy) <= edgeGap + 2) return false;
            } else if (Math.hypot(cx - o.x, cy - o.y) + 0.5 < Math.hypot(cx - x, cy - y)) return false;
          }
          if (!area.intersects(o.box)) continue;
          if (!o.segment || vega.intersectBoxLine(area.clone().expand(o.radius), ...o.segment)) return false;
        }
        return true;
      };
      if (clear(box, 1)) continue;
      // In a text-only panel the glyph itself encodes the observation's coordinates.
      if (!plots.has(panel)) {
        crowded = true;
        continue;
      }
      // Fan neighboring labels outwards, leaving the center free for the middle point.
      let pressure = 0;
      for (const o of near) {
        if (o.items && o.box.intersects(box)) pressure += Math.sign(x - o.x);
      }
      const spread = Math.sign(pressure) * w / 2;
      let best, score = Infinity;
      for (const gap of [8, 12, 18]) {
        for (const [sx, sy] of directions) {
          const dx = x - w / 2 + sx * (w / 2 + gap) - box.x1;
          const dy = y - h / 2 + sy * (h / 2 + gap) - box.y1;
          const cost = Math.hypot(dx - spread, dy) + gap;
          if (cost < score && clear(box.clone().translate(dx, dy), 2)) {
            best = { dx, dy };
            score = cost;
          }
        }
      }
      // If a rule blocks a centered caption, try sliding it above or below its
      // point. The point must still project onto the caption and stay closer
      // to its edge than any other plotted point.
      if (!best && anchored) {
        for (const offset of [-8, -12, -18, 8, 12, 18]) {
          const dy = y + offset - (offset < 0 ? box.y2 : box.y1);
          for (const fraction of [0.375, 0.625, 0.25, 0.75, 0, 1]) {
            const dx = x - fraction * w - box.x1;
            if (clear(box.clone().translate(dx, dy), 2, Math.abs(offset))) {
              best = { dx, dy };
              break;
            }
          }
          if (best || probes < 0) break;
        }
      }
      if (probes < 0) return true;
      if (!best) {
        // A later move can free the missing slot. Retry those labels only once.
        if (i < initial) queue.push(label);
        else crowded = true;
        continue;
      }
      box.translate(best.dx, best.dy);
      for (const item of label.items) {
        item.dx = (item.dx || 0) + best.dx;
        item.dy = (item.dy || 0) + best.dy;
        vega.boundItem(item);
      }
    }
    if (!crowded) contrastSeries(spec, vg, labels, paths, obstacles, backdrop);
    return crowded;
  }

  function readScene(view) {
    // counts: items per mark type and role, every item; marks: the box of each visible item, a text's words last;
    // shapes: what the data marks drew, for the receipt.
    const counts = {};
    const marks = {};
    const shapes = {};
    const texts = new Set();
    const titles = new Set();
    let items = 0;
    const visit = (group, ox, oy) => {
      for (const mark of group.items || []) {
        const role = mark.role || 'mark';
        const key = mark.marktype + (role === 'mark' ? '' : ':' + role);
        counts[key] = (counts[key] || 0) + mark.items.length;
        if (mark.marktype === 'group') {
          for (const it of mark.items) visit(it, ox + (it.x || 0), oy + (it.y || 0));
          continue;
        }
        if (role === 'mark' && mark.items.length) {
          items += mark.items.length;
          shapes[mark.marktype] = (shapes[mark.marktype] || 0) + (ONE_SHAPE.has(mark.marktype) ? 1 : mark.items.length);
        }
        for (const it of mark.items) {
          const b = it.bounds;
          if (it.opacity === 0 || !b || !(b.x2 >= b.x1 && b.y2 >= b.y1)) continue;
          const box = [round(ox + b.x1), round(oy + b.y1), round(ox + b.x2), round(oy + b.y2)];
          if (mark.marktype === 'text') {
            const s = textOf(it);
            if (!s || it.fillOpacity === 0) continue;
            box.push(clip(s, 200));
            if (texts.size < TEXTS_UP_TO) texts.add(clip(s, 200));
            if (TITLES.has(role)) titles.add(clip(s, 200));
          }
          const list = marks[key] || (marks[key] = []);
          if (list.length < MARKS_UP_TO) list.push(box);
        }
      }
    };
    const root = view.scenegraph().root;
    const [ox, oy] = view.origin();
    for (const it of root.items) visit(it, ox + (it.x || 0), oy + (it.y || 0));
    const rb = root.bounds;
    const size = rb && rb.x2 >= rb.x1 ? [Math.round(rb.x2 - rb.x1), Math.round(rb.y2 - rb.y1)] : [0, 0];
    return { counts, marks, shapes, items, size, seen: { texts: [...texts], titles: [...titles] } };
  }

  // ---- the answer -------------------------------------------------------------------------------------------------
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const GUIDES = [['group:axis', 'axis', 'axes'], ['group:legend', 'legend', 'legends'], ['group:title', 'title', 'titles']];
  function answerOf(scene, problems) {
    const error = problems.find((p) => p.level === 'error');
    let receipt;
    if (error) {
      receipt = `${NOT_DRAWN} ${error.kind === 'vega' ? 'Vega reported' : STEPS[error.kind] + ' failed'}: ${error.message}`;
    } else if (!scene.items) {
      receipt = `${NOT_DRAWN} No mark drew anything; check the data and the field names.`;
    } else {
      const drawn = Object.entries(scene.shapes).map(([type, n]) => plural(n, type, type + 's'));
      const guides = GUIDES.filter(([key]) => scene.counts[key]).map(([key, one, many]) => plural(scene.counts[key], one, many));
      receipt = `Drawn in ${scene.size[0]} by ${scene.size[1]} px: ${drawn.join(', ')}${guides.length ? '; ' + guides.join(', ') : ''}.`;
    }
    return {
      drawn: !error && !!scene && scene.items > 0,
      receipt,
      problems,
      marks: scene ? scene.marks : {},
      counts: scene ? scene.counts : {},
      seen: scene ? scene.seen : { texts: [], titles: [] },
    };
  }

  // ---- one figure -------------------------------------------------------------------------------------------------
  const STEPS = {
    read: 'Reading the spec',
    compile: 'Compiling the Vega-Lite spec',
    parse: 'Parsing the Vega spec',
    view: 'Making the view',
    run: 'Running the view',
  };
  // A full Vega spec names Vega's schema; any other spec is Vega-Lite, as vega-embed decides.
  const VEGA_SCHEMA = /\/schema\/vega\/v\d/;
  const someMark = (marks, test) =>
    Array.isArray(marks) && marks.some((m) => test(m) || someMark(m.marks, test));
  // Only the label transform needs a canvas to paint the marks to avoid.
  const usesLabels = (m) => Array.isArray(m.transform) && m.transform.some((t) => t && t.type === 'label');

  async function previewSvg(view, scene) {
    let items = 0;
    for (const key of Object.keys(scene.counts)) {
      // An SVG image renderer may ask its loader to resolve a URL.
      if (key === 'image' || key.startsWith('image:')) return;
      items += scene.counts[key];
    }
    if (items > PREVIEW_ITEMS_UP_TO) return;
    try {
      const svg = await view.toSVG();
      if (typeof svg === 'string' && svg.length <= PREVIEW_SVG_CHARS_UP_TO) return svg;
    } catch {
      // SVG export is optional. Keep the receipt from the original draw.
    }
  }

  async function draw(specText, preview, at) {
    const problems = [];
    const note = (level, kind) => (...said) => {
      if (problems.length < PROBLEMS_UP_TO) {
        problems.push({ level, kind, message: clip(said.map((x) => (x && x.message) || String(x)).join(' '), 300) });
      }
    };
    at.step = 'read';
    const spec = JSON.parse(specText);
    let vg = spec;
    if (!VEGA_SCHEMA.test(String((spec && spec.$schema) || ''))) {
      at.step = 'compile';
      if (preview) {
        insetTimeScales(spec);
        shortCategories(spec);
        linePointInk(spec);
      }
      const logger = { level() { return this; }, error: note('error', 'compile'), warn: note('check', 'compile'), info() {}, debug() {} };
      vg = vegaLite.compile(spec, { logger }).spec;
    }
    at.step = 'parse';
    const runtime = vega.parse(vg, null, { ast: true });
    if (someMark(vg.marks, usesLabels)) g.__br_install_canvas();
    at.step = 'view';
    const logger = vega.logger(vega.Warn);
    logger.error = note('error', 'vega');
    logger.warn = note('check', 'vega');
    const view = new vega.View(runtime, { renderer: 'none', expr: vegaInterpreter.expressionInterpreter, logger });
    at.step = 'run';
    await view.runAsync();
    at.step = 'read';
    if (preview && someMark(vg.marks, (m) => m.type === 'text') && crowdedAnnotations(view, spec, vg)) {
      note('check', 'layout')('Check annotation positions. Enlarge the panel or adjust label offsets if crowded.');
    }
    const scene = readScene(view);
    if (!preview) {
      view.finalize();
      return answerOf(scene, problems);
    }
    const answer = answerOf(scene, problems.slice());
    try {
      if (answer.drawn) {
        const svg = await previewSvg(view, scene);
        if (svg) answer.preview_svg = svg;
      }
      return answer;
    } finally {
      view.finalize();
    }
  }

  // A failure thrown at `step`. An engine's own error (a TypeError, a RangeError) words its message in the engine's
  // own way, so only its name is kept, which reads the same in every engine; Vega's and Vega-Lite's errors are plain
  // Errors in the libraries' own words.
  function failed(step, e) {
    const engine = e !== null && typeof e === 'object' && typeof e.name === 'string' && e.name !== 'Error';
    const message = engine ? `${e.name}` : clip((e && e.message) || e, 300);
    return answerOf(null, [{ level: 'error', kind: step, message }]);
  }

  let result = null;
  function start(specText, preview = false) {
    result = null;
    const at = { step: 'read' };
    draw(specText, preview, at).then(
      (answer) => { result = answer; },
      (e) => { result = failed(at.step, e); },
    );
  }
  function take() {
    return JSON.stringify(result || failed('run', 'The view did not finish running.'));
  }
  return { start, take };
})
