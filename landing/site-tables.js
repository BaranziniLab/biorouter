/* Shared file, link and command controls. Page renderers call these when they create a row. */
(function () {
  'use strict';

  const BR = window.BR = window.BR || {};
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  };
  function fileOf(a) {
    return a ? a.pathname.split('/').pop() : '';
  }
  function extOf(name) {
    return name.includes('.') ? name.slice(name.lastIndexOf('.')) : '';
  }
  function download(a, { label = 'Download ' + extOf(fileOf(a)), size = '', solid = false, lg = false } = {}) {
    a.classList.add('tl-dl');
    a.classList.toggle('tl-dl--solid', solid);
    a.classList.toggle('tl-dl--lg', lg);
    let words = a.querySelector('.tl-dl-label');
    let amount = a.querySelector('.tl-dl-size');
    if (!words) {
      words = el('span', 'tl-dl-label');
      a.replaceChildren(words);
    }
    if (!amount) {
      amount = el('span', 'tl-dl-size');
      a.append(amount);
    }
    words.textContent = label;
    amount.textContent = size;
    return { link: a, label: words, size: amount };
  }
  function fileLink(a) {
    a.classList.add('tl-file-link');
    return a;
  }

  const anotherSite = ' (opens another site)';
  const anotherTab = ' (opens in a new tab)';
  function isThisSite(target) {
    const url = target instanceof HTMLAnchorElement ? target : new URL(target, location.href);
    return !/^https?:$/.test(url.protocol) || url.host === location.host ||
      url.hostname.replace(/^www\./, '') === 'biorouter.ucsf.edu';
  }
  const arrowFor = (target) => isThisSite(target) ? '→' : '↗';
  function glyph(text, cls = '') {
    const node = el('span', ('tl-arrow ' + cls).trim(), text);
    node.setAttribute('aria-hidden', 'true');
    return node;
  }
  function visibleWords(a) {
    const copy = a.cloneNode(true);
    copy.querySelectorAll('[aria-hidden="true"], .sr-only, svg').forEach(n => n.remove());
    return copy.textContent.replace(/\s+/g, ' ').trim();
  }
  function offsiteHint(a, offsite) {
    const name = a.getAttribute('aria-label') || visibleWords(a);
    const base = name.replace(anotherTab, '').replace(anotherSite, '');
    const label = base + (offsite ? anotherSite : '') + (a.target === '_blank' ? anotherTab : '');
    if (label && label !== name) a.setAttribute('aria-label', label);
  }
  function link(a, { label = visibleWords(a), arrow = arrowFor(a), action = false, wrap = false } = {}) {
    a.classList.add('tl-link');
    a.classList.toggle('tl-link--action', action);
    a.classList.toggle('tl-link--wrap', wrap);
    a.replaceChildren(el('span', 'tl-link-label', label), glyph(arrow));
    offsiteHint(a, arrow === '↗');
    return a;
  }
  function annotatedArrow(a, chrome) {
    const last = a.lastChild;
    if (!last) return;
    const arrow = glyph('↗', chrome ? 'tl-chrome-arrow' : '');
    if (a.matches('.btn, .slack-link')) {
      a.append(arrow);
      return;
    }
    // Keep the mark with the last word when footer and documentation links wrap.
    const tail = el('span', chrome ? 'tl-chrome-tail' : 'tl-offsite-tail');
    if (last.nodeType === Node.TEXT_NODE) {
      last.textContent = last.textContent.replace(/\s*↗\s*$/, '').trimEnd();
      const index = last.textContent.search(/\S+$/);
      if (index > 0) last.splitText(index);
    }
    tail.append(a.lastChild, arrow);
    a.append(tail);
  }
  function links(root = document) {
    function annotate(a) {
      if (a.closest('figure') && !a.closest('figcaption')) return;
      if (root === document && a.closest('.doc-page')) return;
      const external = !isThisSite(a);
      const chrome = a.matches('.site-header a, .site-footer a, .community a.btn');
      const inline = a.matches('.dl-meta a, .dl-note a, .doc-page a:not(.btn)');
      if (external && (chrome || inline) && !a.querySelector('.tl-arrow')) {
        if (inline) a.classList.add('tl-offsite');
        annotatedArrow(a, chrome);
      }
      const marked = external && Array.from(a.querySelectorAll('.tl-arrow, [aria-hidden="true"]'))
        .some(node => node.textContent.trim() === '↗');
      if (marked || a.target === '_blank') offsiteHint(a, marked);
    }
    if (root.matches?.('a[href]')) annotate(root);
    root.querySelectorAll('a[href]').forEach(annotate);
  }
  function more(btn, label) {
    btn.classList.add('tl-more');
    if (label && !btn.querySelector('.tl-more-label')) btn.prepend(el('span', 'tl-more-label', label));
    if (!btn.querySelector('svg')) btn.classList.add('tl-more--glyph');
    return btn;
  }

  // Hidden docs pages, fonts and release refreshes can change overflow without a window resize.
  const measurements = new WeakMap();
  const resize = window.ResizeObserver && new ResizeObserver(entries => {
    for (const entry of entries) measurements.get(entry.target)?.();
  });
  function scrollRegion(scroller, label, { edges = false } = {}) {
    if (measurements.has(scroller)) return;
    function fade() {
      const left = scroller.scrollLeft;
      const right = scroller.scrollWidth - scroller.clientWidth - left;
      const sides = [left > 1 && 'start', right > 1 && 'end'].filter(Boolean);
      if (sides.length && scroller.hasAttribute('tabindex')) scroller.dataset.tlScroll = sides.join(' ');
      else delete scroller.dataset.tlScroll;
    }
    function measure() {
      const over = scroller.scrollWidth > scroller.clientWidth + 1 &&
        /^(auto|scroll)$/.test(getComputedStyle(scroller).overflowX);
      if (over) {
        scroller.setAttribute('role', 'region');
        scroller.tabIndex = 0;
        scroller.setAttribute('aria-label', label(scroller));
      } else {
        for (const attr of ['role', 'aria-label', 'tabindex']) scroller.removeAttribute(attr);
      }
      if (edges) fade();
    }
    measurements.set(scroller, measure);
    resize?.observe(scroller);
    if (edges) scroller.addEventListener('scroll', fade, { passive: true });
    measure();
  }
  function remeasure() {
    document.querySelectorAll('.doc-table-scroll, .tl-cmd > pre, .tl-cmd > code')
      .forEach(s => measurements.get(s)?.());
  }
  document.fonts?.addEventListener('loadingdone', remeasure);
  if (!resize) window.addEventListener('resize', remeasure);
  let nextCommand = 0;
  function well(target, { self = false, block = false, copy = false, ariaLabel = 'Copy the command', regionLabel } = {}) {
    let box = self ? target : target.closest('.tl-cmd');
    if (!box) {
      box = el('div');
      target.before(box);
      box.append(target);
    }
    box.classList.add('tl-cmd');
    if (block) box.classList.add('tl-cmd--block');
    const scroller = box.querySelector(':scope > pre, :scope > code');
    let button = box.querySelector('[data-copy]');
    if (copy && !button) {
      button = el('button', 'copy-btn', 'Copy');
      button.type = 'button';
      button.setAttribute('aria-label', ariaLabel);
      if (copy === true) {
        const source = scroller.querySelector('code') || scroller;
        if (!source.id) source.id = 'copy-command-' + ++nextCommand;
        button.dataset.copy = '#' + source.id;
      } else button.dataset.copy = copy;
      box.append(button);
    }
    if (scroller) scrollRegion(scroller, () => {
      const description = regionLabel || (button?.getAttribute('aria-label') || ariaLabel).replace(/^Copy /, '');
      return description + ', scrolls sideways';
    }, { edges: true });
    return box;
  }

  BR.tables = { download, fileLink, fileOf, extOf, arrowFor, isThisSite, link, links, newTab: links,
    offsiteHint, more, well, scrollRegion, remeasure };
  links();
})();
