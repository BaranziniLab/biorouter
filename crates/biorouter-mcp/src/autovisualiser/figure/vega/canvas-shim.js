// A small software 2D canvas with only what Vega's label transform needs: it draws the marks the labels must avoid
// into a canvas and reads the pixels back (vega-label's markBitmaps). Coverage only: every painted pixel gets alpha
// 255. Paths are flattened to polygons, a fill is a nonzero scanline fill, a stroke paints each segment as a quad of
// the line width, and text is painted as its box, measured with the font width table (__br_text_width, set by
// dry.js). Plain script: defines globalThis.__br_install_canvas(), which dry.js calls for a spec that uses the label
// transform, so no other spec meets a `document`.
(function () {
  'use strict';
  const g = globalThis;
  function Context2D(canvas) {
    const W = canvas.width, H = canvas.height;
    const data = new Uint8ClampedArray(W * H * 4);
    let m = [1, 0, 0, 1, 0, 0];
    let subpaths = [], cur = null, start = null;
    const stack = [];
    const ctx = {
      canvas, globalAlpha: 1, fillStyle: '#000', strokeStyle: '#000', lineWidth: 1, lineCap: 'butt',
      lineJoin: 'miter', miterLimit: 10, font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic',
      globalCompositeOperation: 'source-over', lineDashOffset: 0, shadowBlur: 0, shadowColor: 'transparent',
    };
    const map = (x, y) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    const scaleOf = () => Math.sqrt(Math.abs(m[0] * m[3] - m[1] * m[2])) || 1;
    const add = (x, y) => {
      const p = map(x, y);
      if (!cur) { cur = [p]; subpaths.push(cur); start = p; } else cur.push(p);
    };
    ctx.save = () => stack.push({ m: m.slice(), s: { ...ctx } });
    ctx.restore = () => {
      const s = stack.pop();
      if (!s) return;
      m = s.m;
      for (const k of ['globalAlpha', 'fillStyle', 'strokeStyle', 'lineWidth', 'lineCap', 'lineJoin', 'font', 'textAlign', 'textBaseline']) ctx[k] = s.s[k];
    };
    ctx.setTransform = (a, b, c, d, e, f) => { m = typeof a === 'object' ? [a.a, a.b, a.c, a.d, a.e, a.f] : [a, b, c, d, e, f]; };
    ctx.resetTransform = () => { m = [1, 0, 0, 1, 0, 0]; };
    ctx.transform = (a, b, c, d, e, f) => {
      m = [m[0] * a + m[2] * b, m[1] * a + m[3] * b, m[0] * c + m[2] * d, m[1] * c + m[3] * d, m[0] * e + m[2] * f + m[4], m[1] * e + m[3] * f + m[5]];
    };
    ctx.translate = (x, y) => ctx.transform(1, 0, 0, 1, x, y);
    ctx.scale = (x, y) => ctx.transform(x, 0, 0, y, 0, 0);
    ctx.rotate = (a) => ctx.transform(Math.cos(a), Math.sin(a), -Math.sin(a), Math.cos(a), 0, 0);
    ctx.beginPath = () => { subpaths = []; cur = null; };
    ctx.moveTo = (x, y) => { cur = null; add(x, y); };
    ctx.lineTo = (x, y) => add(x, y);
    ctx.closePath = () => { if (cur && start) { cur.push(start); cur.closed = true; cur = null; } };
    ctx.rect = (x, y, w, h) => { ctx.moveTo(x, y); add(x + w, y); add(x + w, y + h); add(x, y + h); ctx.closePath(); };
    ctx.arc = (cx, cy, r, a0, a1, ccw) => {
      let sweep = a1 - a0;
      const T = 2 * Math.PI;
      if (!ccw && sweep < 0) sweep = (sweep % T) + T;
      if (ccw && sweep > 0) sweep = (sweep % T) - T;
      if (Math.abs(a1 - a0) >= T) sweep = ccw ? -T : T;
      const n = Math.max(8, Math.min(64, Math.ceil((Math.abs(sweep) * r * scaleOf()) / 2)));
      for (let i = 0; i <= n; i++) { const a = a0 + (sweep * i) / n; add(cx + r * Math.cos(a), cy + r * Math.sin(a)); }
    };
    ctx.ellipse = (cx, cy, rx, ry, rot, a0, a1, ccw) => {
      ctx.save(); ctx.translate(cx, cy); ctx.rotate(rot || 0); ctx.scale(rx, ry); ctx.arc(0, 0, 1, a0, a1, ccw); ctx.restore();
    };
    ctx.arcTo = (x1, y1) => add(x1, y1);
    const last = () => {
      const p = cur && cur[cur.length - 1];
      if (!p) return [0, 0];
      const det = m[0] * m[3] - m[1] * m[2];
      const x = p[0] - m[4], y = p[1] - m[5];
      return [(m[3] * x - m[2] * y) / det, (-m[1] * x + m[0] * y) / det];
    };
    ctx.bezierCurveTo = (x1, y1, x2, y2, x, y) => {
      const [x0, y0] = last();
      for (let i = 1; i <= 12; i++) {
        const t = i / 12, u = 1 - t;
        add(u * u * u * x0 + 3 * u * u * t * x1 + 3 * u * t * t * x2 + t * t * t * x, u * u * u * y0 + 3 * u * u * t * y1 + 3 * u * t * t * y2 + t * t * t * y);
      }
    };
    ctx.quadraticCurveTo = (x1, y1, x, y) => {
      const [x0, y0] = last();
      for (let i = 1; i <= 8; i++) { const t = i / 8, u = 1 - t; add(u * u * x0 + 2 * u * t * x1 + t * t * x, u * u * y0 + 2 * u * t * y1 + t * t * y); }
    };
    // A fill paints the pixels whose centers it covers. A stroke paints every pixel it touches, with spans read near
    // the top, middle and bottom of each row and widened to whole pixels: a browser antialiases a thin line, which
    // leaves some alpha on each pixel the line crosses, and the label transform counts any alpha. (Measured against
    // Chrome's canvas on one labelled scatter with a trend line: 31 of 31 labels where Chrome put them when avoiding
    // the points, 28 of 29 when also avoiding the line.)
    const paintPolys = (polys, touch = false) => {
      let y0 = Infinity, y1 = -Infinity;
      const edges = [];
      for (const pts of polys) for (let i = 0; i < pts.length; i++) {
        const a = pts[i], b = pts[(i + 1) % pts.length];
        if (a[1] === b[1]) continue;
        edges.push(a[1] < b[1] ? [a[0], a[1], b[0], b[1], 1] : [b[0], b[1], a[0], a[1], -1]);
        y0 = Math.min(y0, a[1], b[1]); y1 = Math.max(y1, a[1], b[1]);
      }
      const ya = Math.max(0, Math.floor(y0)), yb = Math.min(H - 1, Math.ceil(y1));
      const rows = touch ? [0.02, 0.5, 0.98] : [0.5];
      for (let y = ya; y <= yb; y++) {
        for (const dy of rows) {
          const yc = y + dy, xs = [];
          for (const e of edges) if (yc >= e[1] && yc < e[3]) xs.push([e[0] + ((yc - e[1]) * (e[2] - e[0])) / (e[3] - e[1]), e[4]]);
          xs.sort((p, q) => p[0] - q[0]);
          let wind = 0;
          for (let k = 0; k < xs.length - 1; k++) {
            wind += xs[k][1];
            if (wind === 0) continue;
            const xa = Math.max(0, touch ? Math.floor(xs[k][0]) : Math.round(xs[k][0]));
            const xb = Math.min(W - 1, (touch ? Math.ceil(xs[k + 1][0]) : Math.round(xs[k + 1][0])) - 1);
            for (let x = xa; x <= xb; x++) data[(y * W + x) * 4 + 3] = 255;
          }
        }
      }
    };
    ctx.fill = () => { if (ctx.globalAlpha > 0) paintPolys(subpaths.filter((p) => p.length > 2)); };
    ctx.stroke = () => {
      if (!(ctx.globalAlpha > 0)) return;
      const hw = Math.max(0.5, (ctx.lineWidth * scaleOf()) / 2);
      for (const pts of subpaths) for (let i = 1; i < pts.length; i++) {
        const a = pts[i - 1], b = pts[i], dx = b[0] - a[0], dy = b[1] - a[1], len = Math.hypot(dx, dy) || 1;
        const nx = (-dy / len) * hw, ny = (dx / len) * hw;
        paintPolys([[[a[0] + nx, a[1] + ny], [b[0] + nx, b[1] + ny], [b[0] - nx, b[1] - ny], [a[0] - nx, a[1] - ny]]], true);
      }
    };
    ctx.fillRect = (x, y, w, h) => { const keep = subpaths; ctx.beginPath(); ctx.rect(x, y, w, h); ctx.fill(); subpaths = keep; };
    ctx.strokeRect = ctx.fillRect;
    ctx.clearRect = () => {};
    ctx.clip = () => {};
    ctx.setLineDash = () => {};
    ctx.getLineDash = () => [];
    ctx.isPointInPath = () => false;
    ctx.isPointInStroke = () => false;
    ctx.createLinearGradient = ctx.createRadialGradient = () => ({ addColorStop() {} });
    ctx.createPattern = () => null;
    const sizeOf = () => Number((/([\d.]+)px/.exec(ctx.font) || [0, 10])[1]);
    ctx.measureText = (s) => ({ width: g.__br_text_width(s, sizeOf()) });
    ctx.fillText = (s, x, y) => {
      const size = sizeOf(), w = ctx.measureText(s).width;
      const left = ctx.textAlign === 'center' ? x - w / 2 : ctx.textAlign === 'right' || ctx.textAlign === 'end' ? x - w : x;
      const top = ctx.textBaseline === 'top' ? y : ctx.textBaseline === 'middle' ? y - size / 2 : ctx.textBaseline === 'bottom' ? y - size : y - 0.8 * size;
      ctx.fillRect(left, top, w, size);
    };
    ctx.strokeText = ctx.fillText;
    ctx.drawImage = () => {};
    ctx.getImageData = (x, y, w, h) => ({ width: w, height: h, data: x === 0 && y === 0 && w === W && h === H ? data : new Uint8ClampedArray(w * h * 4) });
    return ctx;
  }
  const canvas = (w, h) => {
    const c = { width: w, height: h, style: {} };
    let ctx = null;
    c.getContext = (kind) => (kind === '2d' ? (ctx = ctx || Context2D(c)) : null);
    return c;
  };
  // A page with nothing on it but canvases: a selector finds nothing, as on an empty page.
  g.__br_install_canvas = () => {
    g.document = {
      createElement: (tag) => (tag === 'canvas' ? canvas(300, 150) : null),
      querySelector: () => null,
      querySelectorAll: () => [],
    };
  };
})();
