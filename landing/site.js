/* Biorouter website: shared behaviour.
   Header state, the mobile menu, reveal on scroll, copy buttons, the release
   version, and a small helper the artifacts in art/ use to run only while they
   are on screen. No dependencies. */
(function () {
  'use strict';
  // Every page's head sets this class before the first paint, because a layout
  // that changes when it lands moves the page. This line covers a page without it.
  // The head takes the class back at the load event unless the page is marked
  // `site-ready` (below), so a site.js that never runs leaves the scripts-off
  // layout rather than a hidden menu behind a button that does nothing.
  document.documentElement.classList.add('js');

  var reduced = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;

  /* Artifacts register here: BR.art('name', function (root, api) { ... return { start, stop } }).
     Each [data-art="name"] element is mounted once; start/stop follow visibility. */
  var registry = {};
  var BR = window.BR = window.BR || {};
  BR.reduced = reduced;
  BR.art = function (name, mount) { registry[name] = mount; mountAll(); };
  BR.sleep = function (ms) { return new Promise(function (r) { setTimeout(r, ms); }); };

  // Schibsted's tabular figures also widen periods and commas. Keep separators
  // proportional so decimal values and version numbers read as a unit.
  BR.setNumber = function (node, value) {
    node.classList.add('num');
    node.replaceChildren();
    String(value).split(/([.,])/).forEach(function (part) {
      if (part === '.' || part === ',') {
        var separator = document.createElement('span');
        separator.className = 'punctuation';
        separator.textContent = part;
        node.appendChild(separator);
      } else if (part) {
        node.append(part);
      }
    });
  };

  function mountAll() {
    var nodes = document.querySelectorAll('[data-art]');
    for (var i = 0; i < nodes.length; i++) {
      var el = nodes[i];
      var name = el.getAttribute('data-art');
      if (el.__mounted || !registry[name]) continue;
      el.__mounted = true;
      var ctl = registry[name](el, { reduced: reduced }) || {};
      watch(el, ctl);
    }
  }

  function watch(el, ctl) {
    if (!('IntersectionObserver' in window)) { if (ctl.start) ctl.start(); return; }
    var running = false;
    var io = new IntersectionObserver(function (entries) {
      entries.forEach(function (e) {
        var visible = e.isIntersecting && e.intersectionRatio >= 0.2;
        if (visible && !running) { running = true; if (ctl.start) ctl.start(); }
        else if (!visible && running) { running = false; if (ctl.stop) ctl.stop(); }
      });
    }, { threshold: 0.2 });
    io.observe(el);
  }

  function ready(fn) { if (document.readyState !== 'loading') fn(); else document.addEventListener('DOMContentLoaded', fn); }

  ready(function () {
    mountAll();

    // Header hairline once the page scrolls
    var header = document.querySelector('.site-header');
    if (header) {
      var onScroll = function () { header.classList.toggle('scrolled', window.scrollY > 4); };
      onScroll();
      window.addEventListener('scroll', onScroll, { passive: true });
    }

    // Mobile menu
    var btn = document.querySelector('.menu-btn');
    var nav = document.querySelector('.nav');
    if (btn && nav) {
      btn.addEventListener('click', function () {
        var open = btn.getAttribute('aria-expanded') !== 'true';
        btn.setAttribute('aria-expanded', String(open));
        nav.classList.toggle('open', open);
      });
      nav.addEventListener('click', function (e) {
        if (e.target.closest('a')) { btn.setAttribute('aria-expanded', 'false'); nav.classList.remove('open'); }
      });
      document.addEventListener('keydown', function (e) {
        if (e.key === 'Escape' && nav.classList.contains('open')) { btn.setAttribute('aria-expanded', 'false'); nav.classList.remove('open'); btn.focus(); }
      });
    }
    // The menu works now, so the head's load check keeps the `js` layout.
    document.documentElement.classList.add('site-ready');

    // Reveal on scroll. What is on screen now was painted visible and stays so;
    // the rest fades in as it scrolls into view, once .reveals turns the fade on.
    var reveals = document.querySelectorAll('.reveal');
    if (reduced || !('IntersectionObserver' in window)) {
      reveals.forEach(function (el) { el.classList.add('visible'); });
    } else {
      var rio = new IntersectionObserver(function (entries) {
        entries.forEach(function (e) { if (e.isIntersecting) { e.target.classList.add('visible'); rio.unobserve(e.target); } });
      }, { threshold: 0.08, rootMargin: '0px 0px -40px 0px' });
      reveals.forEach(function (el) {
        if (el.getBoundingClientRect().top < window.innerHeight) el.classList.add('visible');
        else rio.observe(el);
      });
      document.documentElement.classList.add('reveals');
    }

    // Copy buttons: <button class="copy-btn" data-copy="#id or literal">
    document.addEventListener('click', function (e) {
      var b = e.target.closest('[data-copy]');
      if (!b) return;
      var src = b.getAttribute('data-copy');
      var text = src.charAt(0) === '#' ? (document.querySelector(src) || {}).textContent || '' : src;
      var done = function () {
        var old = b.getAttribute('data-label') || b.textContent;
        b.setAttribute('data-label', old);
        b.textContent = 'Copied';
        b.setAttribute('data-tl-copied', '');
        clearTimeout(b.copyTimer);
        b.copyTimer = setTimeout(function () {
          b.textContent = old;
          b.removeAttribute('data-tl-copied');
        }, 1600);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(text.trim()).then(done, function () {});
    });

    // Release version: elements with [data-version] show the latest release tag.
    // The HTML carries a current fallback; this only refreshes it.
    // ⚠ Only the two release spellings, `v` and an empty value. BAAM skill and
    // extension cards carry `data-version="<catalog version>"` for their own
    // version chip; a bare `[data-version]` selector rewrote every one of them,
    // chips and all, to the app's release number as soon as the GitHub answer
    // arrived.
    var slots = document.querySelectorAll('[data-version="v"], [data-version=""]');
    if (slots.length) {
      slots.forEach(function (s) { BR.setNumber(s, s.textContent); });
      fetch('https://api.github.com/repos/BaranziniLab/biorouter/releases/latest', { headers: { Accept: 'application/vnd.github+json' } })
        .then(function (r) { return r.ok ? r.json() : null; })
        .then(function (rel) {
          if (!rel || !rel.tag_name) return;
          var v = String(rel.tag_name).replace(/^v/, '');
          slots.forEach(function (s) { BR.setNumber(s, s.getAttribute('data-version') === 'v' ? 'v' + v : v); });
          document.dispatchEvent(new CustomEvent('br:version', { detail: { version: v, release: rel } }));
        })
        .catch(function () {});
    }
  });
})();
