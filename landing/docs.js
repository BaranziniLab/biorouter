/* Run after the page index is built so search never matches Copy or a screen reader hint. */
(function () {
  'use strict';
  const controls = window.BR?.tables;
  if (!controls) return;

  const text = node => node.textContent.replace(/\s+/g, ' ').trim();
  function headingOf(node) {
    for (let el = node; el && !el.matches('.doc-page'); el = el.parentElement) {
      for (let prev = el.previousElementSibling; prev; prev = prev.previousElementSibling) {
        if (prev.matches('h2, h3')) return text(prev);
      }
    }
    return text(node.closest('.doc-page').querySelector('h1'));
  }

  function tableLayout(table) {
    const wrapper = table.closest('.doc-table-scroll');
    const heads = Array.from(table.tHead.rows[0].cells);
    const stack = heads.length >= 3;
    const labels = heads.map(th => {
      th.scope = 'col';
      th.setAttribute('role', 'columnheader');
      const hidden = !!th.querySelector('.sr-only');
      if (hidden) th.classList.add('tl-head-shown');
      return hidden ? '' : text(th);
    });

    // Explicit roles preserve the native semantics when mobile rows become grids.
    table.classList.add('tl-table', stack ? 'tl-stack' : 'tl-pair');
    wrapper.classList.add('tl-bleed');
    table.setAttribute('role', 'table');
    for (const group of table.querySelectorAll('thead, tbody')) group.setAttribute('role', 'rowgroup');
    for (const row of table.rows) {
      row.setAttribute('role', 'row');
      if (row.parentElement === table.tHead) continue;
      const first = row.cells[0];
      const title = document.createElement('th');
      for (const attr of first.attributes) title.setAttribute(attr.name, attr.value);
      title.append(...first.childNodes);
      title.scope = 'row';
      first.replaceWith(title);
      Array.from(row.cells).forEach((cell, index) => {
        cell.setAttribute('role', index === 0 ? 'rowheader' : 'cell');
        if (index && /^(Runs|Refused)\./.test(text(cell))) {
          const mark = document.createElement('span');
          mark.className = 'tl-status';
          mark.setAttribute('aria-hidden', 'true');
          mark.dataset.state = text(cell).startsWith('Runs.') ? 'ok' : 'no';
          cell.prepend(mark);
        }
        if (stack) {
          cell.dataset.label = labels[index] || '';
          const content = document.createElement('span');
          content.className = 'tl-cell';
          content.append(...cell.childNodes);
          cell.append(content);
        }
      });
    }
    for (const code of table.querySelectorAll('tbody code')) {
      if (text(code).length > 24) code.classList.add('tl-code-long');
    }
    if (wrapper.previousElementSibling?.matches('.doc-table-scroll') && !table.caption) {
      const caption = table.createCaption();
      caption.className = 'tl-caption';
      caption.textContent = labels.filter(Boolean).map((word, i) =>
        i ? word.replace(/^(A|An|The) /, prefix => prefix.toLowerCase()) : word
      ).join(' vs. ');
      wrapper.classList.add('tl-captioned');
    }
    const name = headingOf(wrapper) + ': ' + heads.map(text).join(', ');
    controls.scrollRegion(wrapper, () => name);
  }

  function copyLabel(source) {
    const lines = source.split('\n').map(line => line.trim()).filter(line => line && line[0] !== '#');
    const commands = lines.filter((line, i) => !i || !lines[i - 1].endsWith('\\'));
    if (commands.length && commands.every(line => /^(biorouter|sudo|\.{0,2}\/|~\/)/.test(line))) {
      return commands.length === 1 ? 'Copy the command' : 'Copy the commands';
    }
    return /^[\w-]+:(\s|$)/.test(lines[0] || '') ? 'Copy the YAML' : 'Copy the text';
  }

  // A long continuation may take the full width below Copy when the first lines fit.
  function fitCorner(well) {
    if (!well.clientWidth) return;
    const pre = well.querySelector('pre');
    const button = well.querySelector('.copy-btn');
    const style = getComputedStyle(well);
    const code = getComputedStyle(pre);
    const inner = well.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    const column = inner - button.offsetWidth - parseFloat(style.columnGap);
    const buttonBottom = button.offsetHeight + (window.innerWidth > 640 ? 7 : 4);
    const firstTop = parseFloat(style.paddingTop) + parseFloat(code.paddingTop);
    const beside = Math.ceil((buttonBottom - 2 - firstTop) / parseFloat(code.lineHeight));
    const range = document.createRange();
    const walker = document.createTreeWalker(pre, NodeFilter.SHOW_TEXT);
    const widths = [];
    let node;
    range.setStart(pre, 0);
    while ((node = walker.nextNode())) {
      for (const match of node.data.matchAll(/\n/g)) {
        range.setEnd(node, match.index);
        widths.push(range.getBoundingClientRect().width);
        range.setStart(node, match.index + 1);
      }
    }
    range.setEnd(pre, pre.childNodes.length);
    widths.push(range.getBoundingClientRect().width);
    // Reserve the extra width of “Copied” so success feedback cannot obscure the command.
    const fits = widths.slice(0, beside).every(width => width <= column - 12);
    well.classList.toggle('tl-cmd--corner', fits && Math.max(...widths) > column + 0.5);
  }
  const corners = window.ResizeObserver && new ResizeObserver(entries => entries.forEach(e => fitCorner(e.target)));

  function prepareCommands(page) {
    const seen = new Map();
    for (const pre of page.querySelectorAll('pre')) {
      const source = pre.textContent.trim();
      const label = copyLabel(source);
      const base = headingOf(pre) + ': ' + label.slice(5);
      const count = (seen.get(base) || 0) + 1;
      seen.set(base, count);
      const regionLabel = count === 1 ? base : base + ' ' + count;
      const box = controls.well(pre, { block: true, copy: true, ariaLabel: label, regionLabel });
      if (source.includes('\n')) {
        corners?.observe(box);
      } else {
        box.classList.add('tl-cmd--one');
        const code = pre.querySelector('code') || pre;
        if (code.children.length) continue;
        const words = code.textContent.split(/(\s+)/).map(word => {
          if (!word.trim()) return word;
          const span = document.createElement('span');
          span.className = 'tl-word';
          span.textContent = word;
          return span;
        });
        code.replaceChildren(...words);
      }
    }
  }

  for (const page of document.querySelectorAll('.doc-page')) {
    page.querySelectorAll('.doc-table-scroll table').forEach(tableLayout);
    prepareCommands(page);
    controls.links(page);
  }
  function refresh() {
    document.querySelectorAll('.doc-page.active .tl-cmd--block:not(.tl-cmd--one)').forEach(fitCorner);
    controls.remeasure();
  }
  document.fonts?.addEventListener('loadingdone', refresh);
  window.addEventListener('hashchange', refresh);
  if (!corners) window.addEventListener('resize', refresh);
  refresh();
})();
