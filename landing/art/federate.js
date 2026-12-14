/* Principle 02: Share the method, not the data.
   Three sites, each with its own records and its own model. A workflow file
   (instructions, parameters, extensions; never records) is written at UCSF,
   run there, then copied to Site B and to Site C. Each site runs it in its own
   private session, fed only by its own records. Nothing flows back.
   Source: docs/workflows/creating-and-sharing-workflows.md ("Each recipient
   gets their own private session ... No data is shared between users"). */
(function () {
  'use strict';
  if (!window.BR || !BR.art) return;

  // Every model here is one of Biorouter's private providers (Versa API Azure is
  // Institutional; Llama Server and Ollama are Local), so every chip wears the padlock.
  var SITES = [
    { label: 'UCSF', model: 'Versa API Azure' },
    { label: 'Site B', model: 'Llama Server' },
    { label: 'Site C', model: 'Ollama' }
  ];
  var SVGNS = 'http://www.w3.org/2000/svg';

  // The BR mark: the brand's own file, not letters set in the page.
  var MARK = '<img class="fed-mark" src="icon-transparent.svg" alt="" width="26" height="26">';

  var RECORDS = '<svg class="fed-db" viewBox="0 0 18 22" aria-hidden="true">' +
    '<path d="M1.5 4.5v13c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3v-13"/>' +
    '<ellipse cx="9" cy="4.5" rx="7.5" ry="3"/>' +
    '<path d="M1.5 11c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3"/></svg>';

  // A finished run: the result stays here.
  var CHECK = '<svg class="fed-check" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 6 9 17l-5-5"/></svg>';

  function el(tag, cls, html) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (html != null) n.innerHTML = html;
    return n;
  }

  function card() {
    return el('div', 'fed-card',
      '<p class="fed-file">cohort-study.yaml</p>' +
      '<p class="fed-key"><span>instructions:</span><i style="width:100%"></i></p>' +
      '<p class="fed-key"><span>parameters:</span><i style="width:70%"></i></p>' +
      '<p class="fed-key"><span>extensions:</span><i style="width:86%"></i></p>');
  }

  // ---- Easing -------------------------------------------------------------------------------
  // cubic-bezier(x1, y1, x2, y2) as a function of progress, solved by bisection.
  function bezier(x1, y1, x2, y2) {
    var cx = 3 * x1, bx = 3 * (x2 - x1) - cx, ax = 1 - cx - bx;
    var cy = 3 * y1, by = 3 * (y2 - y1) - cy, ay = 1 - cy - by;
    function x(s) { return ((ax * s + bx) * s + cx) * s; }
    function y(s) { return ((ay * s + by) * s + cy) * s; }
    return function (p) {
      if (p <= 0) return 0;
      if (p >= 1) return 1;
      var lo = 0, hi = 1, s = p;
      for (var i = 0; i < 40; i++) {
        s = (lo + hi) / 2;
        if (x(s) < p) lo = s; else hi = s;
      }
      return y((lo + hi) / 2);
    };
  }
  var EASE = bezier(0.24, 1, 0.4, 1);   // the site's --ease: fades, the route draw, fills
  function ramp(t, t0, d, E) { var p = (t - t0) / d; return E(p < 0 ? 0 : p > 1 ? 1 : p); }
  function smooth(a, b, x) { var p = (x - a) / (b - a); p = p < 0 ? 0 : p > 1 ? 1 : p; return p * p * (3 - 2 * p); }

  // ---- Timeline (ms; one loop) ------------------------------------------------------------
  var LOOP = 13500;
  var CARD0 = 300;                      // UCSF's card appears (the file is written there)
  var FADE_MS = 525;                    // every card's entrance, UCSF's and both copies: --dur-slow
                                        // on --ease. A copy is fully opaque 525ms after launch
  var EDGE_MS = 200;                    // the coral edge lights over the last 200ms before landing,
                                        // 175ms after the copy is fully opaque
  var RUNS = [                          // each site's private session, fed by its own records
    { run: 700, feed: 850, bar: 1100, barDur: 900, done: 2000 },
    { run: 3700, feed: 3850, bar: 4100, barDur: 1500, done: 5600 },
    { run: 7300, feed: 7450, bar: 7700, barDur: 1500, done: 9200 }
  ];
  var HOPS = [                          // the route draws up to the copy's place, then it fades in there
    { draw: 2250, launch: 2550, land: 3450 },
    { draw: 5850, launch: 6150, land: 7050 }
  ];
  var END = 10000;                      // closing line; the path the file took turns coral
  var LEAVE = 12900;                    // everything that happened fades; the panels stay
  var STILL = 12000;                    // the reduced-motion frame

  BR.art('federate', function (root, opts) {
    root.classList.add('art-federate');
    var reduced = !!(opts && opts.reduced);

    var wrap = el('div', 'fed');
    wrap.setAttribute('aria-hidden', 'true');
    var sitesEl = el('div', 'fed-sites');
    var routes = document.createElementNS(SVGNS, 'svg');
    routes.setAttribute('class', 'fed-routes');

    var sites = SITES.map(function (s) {
      var site = el('div', 'fed-site');
      site.appendChild(el('p', 'fed-head', MARK + '<span>' + s.label + '</span>'));
      site.appendChild(el('p', 'fed-model', '<span class="fed-mname">' + s.model + '</span><span class="fed-lock"></span>'));
      var c = card();
      site.appendChild(c);
      var run = el('div', 'fed-run', '<span class="privacy is-private">Private session</span><span class="fed-bar"><i></i></span>' + CHECK);
      site.appendChild(run);
      var link = el('div', 'fed-link', '<i></i>');
      site.appendChild(link);
      site.appendChild(el('p', 'fed-rec', RECORDS + '<span>Patient records</span><span class="fed-lock"></span>'));
      sitesEl.appendChild(site);
      return {
        site: site, card: c, run: run, link: link,
        bar: run.querySelector('.fed-bar i'), check: run.querySelector('.fed-check'), fill: link.querySelector('i')
      };
    });

    // One route per hop: a quiet dashed shaft and a solid head that remain, and a
    // coral line (shaft and head in one path) that draws while the file travels.
    function svgPath(cls) {
      var p = document.createElementNS(SVGNS, 'path');
      p.setAttribute('class', cls);
      return p;
    }
    var hops = [0, 1].map(function () {
      var g = document.createElementNS(SVGNS, 'g');
      var rest = svgPath('fed-route-rest'), head = svgPath('fed-route-head'), live = svgPath('fed-route-live');
      live.setAttribute('pathLength', '1');
      g.appendChild(rest); g.appendChild(head); g.appendChild(live);
      routes.appendChild(g);
      return { g: g, rest: rest, head: head, live: live };
    });

    var end = el('p', 'fed-end', 'The workflow travels. The records stay.');
    wrap.appendChild(sitesEl);
    wrap.appendChild(routes);
    wrap.appendChild(end);
    root.appendChild(wrap);

    // Position of an element's layout box inside the root, ignoring transforms.
    function box(n) {
      var x = 0, y = 0, p = n;
      while (p && p !== root) { x += p.offsetLeft; y += p.offsetTop; p = p.offsetParent; }
      return { x: x, y: y, w: n.offsetWidth, h: n.offsetHeight };
    }
    // Matches the container query in federate.css: one grid column means the sites are stacked.
    function stacked() { return getComputedStyle(sitesEl).gridTemplateColumns.trim().split(/\s+/).length === 1; }

    function layoutRoutes() {
      var w = root.clientWidth, h = root.clientHeight;
      routes.setAttribute('viewBox', '0 0 ' + w + ' ' + h);
      routes.setAttribute('width', w);
      routes.setAttribute('height', h);
      var col = stacked();
      hops.forEach(function (hop, i) {
        var a = box(sites[i].card), b = box(sites[i + 1].card), shaft, head;
        if (col) {
          var x = Math.round(a.x + a.w / 2) + 0.5, y1 = a.y + a.h + 5, y2 = b.y - 5;
          shaft = 'M' + x + ' ' + y1 + 'V' + y2;
          head = 'M' + (x - 3.5) + ' ' + (y2 - 4) + 'L' + x + ' ' + y2 + 'L' + (x + 3.5) + ' ' + (y2 - 4);
        } else {
          var y = Math.round(a.y + a.h / 2) + 0.5, x1 = a.x + a.w + 5, x2 = b.x - 5;
          shaft = 'M' + x1 + ' ' + y + 'H' + x2;
          head = 'M' + (x2 - 4) + ' ' + (y - 3.5) + 'L' + x2 + ' ' + y + 'L' + (x2 - 4) + ' ' + (y + 3.5);
        }
        // The dashes belong to the shaft only; the head stays a whole chevron.
        hop.rest.setAttribute('d', shaft);
        hop.head.setAttribute('d', head);
        // Grow the open chevron around its tip so the route stops 5px short at either size.
        hop.head.style.transformOrigin = (col ? x : x2) + 'px ' + (col ? y2 : y) + 'px';
        hop.live.setAttribute('d', shaft + head);
      });
    }

    function setOp(n, v) {
      v = Math.round(v * 1000) / 1000;
      if (n.__fop === v) return;
      n.__fop = v;
      n.style.opacity = String(v);
    }
    function setCls(n, cls, on) {
      if (n.classList.contains(cls) !== on) n.classList.toggle(cls, on);
    }
    function setScale(n, axis, v) {
      v = Math.round(v * 1000) / 1000;
      if (n.__fsc === v) return;
      n.__fsc = v;
      n.style.transform = 'scale' + axis + '(' + v + ')';
    }
    function setDash(n, v) {
      v = Math.round(v * 1000) / 1000;
      if (n.__fdo === v) return;
      n.__fdo = v;
      n.style.strokeDashoffset = String(v);
    }
    // The copy's coral edge, 0 to 1: a colour on its own 1px border (transparent at 0).
    function setEdge(n, a) {
      a = Math.round(a * 1000) / 1000;
      if (n.__fed === a) return;
      n.__fed = a;
      n.style.borderColor = a <= 0 ? '' : a >= 1 ? 'var(--coral)' :
        'color-mix(in srgb, var(--coral) ' + (a * 100).toFixed(1) + '%, transparent)';
    }

    function render(t) {
      var F = 1 - ramp(t, LEAVE, 525, EASE);

      // The file is written at UCSF. It never moves.
      setOp(sites[0].card, ramp(t, CARD0, FADE_MS, EASE) * F);

      HOPS.forEach(function (h, i) {
        var c = sites[i + 1].card, hop = hops[i];
        // The copy exists only at its resting place in its destination panel: hidden until
        // launch, then it fades in there as a whole, the way UCSF's file appeared. It is never
        // clipped, moved or cut, so every glyph is whole in every frame.
        setOp(c, ramp(t, h.launch, FADE_MS, EASE) * F);
        // Coral edge: lights only once the copy is fully opaque, just before it lands, then
        // settles with the route. No coral ever outlines a half-faded card.
        var edge = t < h.land ? smooth(h.land - EDGE_MS, h.land, t) : 1 - ramp(t, h.land, 525, EASE);
        setEdge(c, edge * F);

        // The route: draws (head last) up to the copy's place before it appears, never
        // retracts, holds while the copy fades in 5px past its tip, and at landing cross-fades
        // in place to its dashed rest.
        var live = t < h.draw ? 0 : t < h.land ? ramp(t, h.draw, 175, EASE) : 1 - ramp(t, h.land, 525, EASE);
        setOp(hop.live, live);
        setDash(hop.live, 1 - ramp(t, h.draw, 300, EASE));
        var rest = ramp(t, h.land, 525, EASE) * F;
        setOp(hop.rest, rest);
        setOp(hop.head, rest);
        setCls(hop.g, 'is-travelled', t >= END);
      });

      RUNS.forEach(function (r, i) {
        var s = sites[i], done = t >= r.done;
        setOp(s.run, ramp(t, r.run, 175, EASE) * F);
        setOp(s.link, ramp(t, r.run, 300, EASE) * F);
        setScale(s.fill, 'Y', ramp(t, r.feed, 420, EASE));
        setScale(s.bar, 'X', ramp(t, r.bar, r.barDur, EASE));
        setCls(s.run, 'is-done', done);
        setCls(s.link, 'is-done', done);
        setOp(s.check, ramp(t, r.done, 300, EASE) * F);
      });

      setOp(end, ramp(t, END, 525, EASE) * F);
    }

    var startTime = null, raf = 0;

    function elapsed(now) {
      if (reduced) return STILL;
      return startTime === null ? 0 : Math.max(0, now - startTime) % LOOP;
    }

    function frame(now) {
      render(elapsed(now));
      raf = requestAnimationFrame(frame);
    }

    function measure() {
      layoutRoutes();
      render(elapsed(performance.now()));
    }

    measure();
    if ('ResizeObserver' in window) {
      var ro = new ResizeObserver(measure);
      ro.observe(root);
      ro.observe(sitesEl);
      sites.forEach(function (s) { ro.observe(s.card); });
    } else {
      window.addEventListener('resize', measure);
    }
    if (document.fonts) document.fonts.ready.then(measure);

    if (reduced) return {};
    return {
      start: function () {
        if (startTime !== null) return;
        measure();
        startTime = performance.now();
        raf = requestAnimationFrame(frame);
      },
      stop: function () {
        cancelAnimationFrame(raf);
        startTime = null;
        render(0);
      }
    };
  });
})();
