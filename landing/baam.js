/* BAAM marketplace page behaviour.

   The static rows in baam.html are both the no-JS view and the input of
   landing/scripts/build-registry.mjs, which generates registry.json and the
   app's compiled-in privacy set from them. This script renders the extension
   shelf from registry.json over those rows (all or nothing), filters the three
   shelves, and opens a row in place.

   Pinned by landing/scripts/baam-privacy-facet.test.mjs and
   baam-search.test.mjs. Filtering is synchronous on the input event, cards are
   hidden with inline display:none, and the privacy facet matches the card's own
   data-privacy, never its prose.

   Credits come from credits.json (landing/scripts/lib/credits.mjs builds it
   beside registry.json, keyed by the same ids): the line under each rendered
   extension card and the "Provenance and credits" row of an opened panel.
   Every credit value reaches the page as text (textContent, or an href that
   starts with http: or https:), never through innerHTML. Pinned by
   landing/scripts/baam-credits.browser.test.mjs. */

  function escapeHtml(value) {
    return String(value == null ? '' : value).replace(/[&<>"']/g, ch => ({
      '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
    }[ch]));
  }

  /* ─────────────────────────────────────────────────────────────
     Tabs / shelves
     ───────────────────────────────────────────────────────────── */
  const baamTables = window.BR?.tables;
  const SHELVES = ['extensions', 'skills', 'workflows'];
  let activeShelf = 'extensions';
  const PLACEHOLDER = {
    extensions: 'Search extensions',
    skills: 'Search skills',
    workflows: 'Search workflows'
  };

  function setShelf(name, updateHash) {
    if (!SHELVES.includes(name)) name = 'extensions';
    activeShelf = name;
    document.querySelectorAll('.shelf').forEach(s => { s.hidden = (s.dataset.shelf !== name); });
    document.querySelectorAll('.baam-tab').forEach(t => {
      const on = t.dataset.shelf === name;
      t.classList.toggle('active', on);
      t.setAttribute('aria-selected', on ? 'true' : 'false');
      t.tabIndex = on ? 0 : -1;
    });
    const si = document.getElementById('baam-search');
    if (si) si.placeholder = PLACEHOLDER[name];
    if (updateHash) { try { history.replaceState(null, '', '#' + name); } catch (e) {} }
    runFilter();
  }

  function shelfFromHash() {
    const h = (location.hash || '').replace('#', '').toLowerCase();
    if (h.indexOf('extension') === 0) return 'extensions';
    if (h.indexOf('skill') === 0) return 'skills';
    if (h.indexOf('workflow') === 0) return 'workflows';
    return null;
  }

  /* A search for the id or name of an item that moved or retired says where
     it went, from the Moved and retired list (#baam-moved). The replacement's
     card also carries the old name, so the search itself lands on it. */
  function squash(s) { return String(s || '').toLowerCase().replace(/[^a-z0-9]/g, ''); }
  function movedNote(q) {
    const el = document.getElementById('baam-moved-note');
    if (!el) return;
    const k = squash(q);
    const moved = document.getElementById('baam-moved');
    let hit = null;
    let shown = 0;
    moved.querySelectorAll('li[data-moved-id]').forEach(li => {
      const exact = k.length >= 4 && (squash(li.dataset.movedId) === k || squash(li.dataset.movedName) === k);
      if (exact && !hit) hit = li;
      li.hidden = !exact && li.dataset.movedKind + 's' !== activeShelf;
      if (!li.hidden) shown++;
    });
    moved.hidden = !shown;
    moved.querySelector('.moved-label').textContent = 'Moved and retired ' + activeShelf;
    moved.querySelector('.n').textContent = String(shown);
    if (!hit) { el.hidden = true; el.textContent = ''; return; }
    const name = hit.dataset.movedName || hit.dataset.movedId;
    const toName = hit.dataset.movedToName || '';
    el.textContent = toName ? name + ' is now part of ' + toName + '.' : name + ' is retired. See Moved and retired, below.';
    el.hidden = false;
  }

  function runFilter() {
    const q = (document.getElementById('baam-search').value || '').toLowerCase().trim();
    movedNote(q);
    if (activeShelf === 'extensions') filterExtensions(q);
    else if (activeShelf === 'skills') filterSkills(q);
    else filterWorkflows(q);
    // Rows a filter just revealed are measured now that they have a width.
    clampAll();
  }

  /* ── Text search (shared by all three shelves) ─────────────────
     The matcher is landing/marketplace-search.js, a port of the app's own
     crates/biorouter/src/catalog_search.rs. Facet chips still match against
     `searchHaystack`: they are exact values or curated substrings a chip
     authored, not prose a person typed. */

  /* The searched text of one card, weighted. Deliberately NOT `textContent`:
     that sweeps in the download button, the licence chip, the org line and an
     open row's detail panel, and none of those is a searched field in the
     canonical matcher. */
  function cardFields(card) {
    var W = window.MarketplaceSearch.Weight;
    var fields = [];
    var push = function (el, weight) { if (el) fields.push([el.textContent, weight]); };
    // The catalog's own ID and manifest name, at Name weight: the two fields
    // `catalog_search.rs` searches and this page renders nowhere. Read from the
    // attribute rather than derived from the download filename, because
    // `spokeagent-0.4.1.brxt` is exactly why `data-registry-id` exists.
    if (card.dataset.registryId) fields.push([card.dataset.registryId, W.Name]);
    if (card.dataset.extensionName) fields.push([card.dataset.extensionName, W.Name]);
    push(card.querySelector('h3'), W.Name);
    // ⚠ The `.skill-type` line, but only its SLUG. The line is
    // "User-invocable · /scientific-research", or "5 skills · auto-applied".
    // The slug is the skill's registry id, which the app searches at Name
    // weight; everything else in it is the invocation MODE, which is a facet
    // (measured: searching the mode made `invocable` show 62 of 132 skills and
    // `auto` 74, against 0 and 4 in the app).
    var typeLine = card.querySelector('.skill-type');
    if (typeLine) {
      String(typeLine.textContent).split('·').forEach(function (part) {
        var text = part.trim();
        if (text.charAt(0) === '/') fields.push([text, W.Name]);
      });
    }
    push(card.querySelector('.ext-desc, .skill-desc, .wf-desc'), W.Prose);
    // The organization, WITHOUT the version. "BaranziniLab · UCSF · v0.2.0"
    // splits into `v0`, `2`, `0`, so a bare `2` or `0` (which is what
    // "Apache-2.0" tokenises to) matched almost every card through its version.
    var org = card.querySelector('.ext-org');
    var version = '';
    if (org) {
      var orgText = String(org.textContent);
      var tail = /[·|]\s*(v[\d.]+(?:\+[0-9A-Za-z.-]+)?)\s*$/.exec(orgText);
      if (tail) version = tail[1];
      fields.push([orgText.replace(/[·|]\s*v[\d.]+(?:\+[0-9A-Za-z.-]+)?\s*$/, ''), W.Label]);
    }
    // ⚠ Not `data-tags` as it stands. That blob is
    // `name + organization + version + description + tags`, so it carries the
    // licence and the version, and both were measured matching almost
    // everything. Both are dropped by the card's OWN value, never by a pattern:
    // blanking "anything shaped like a version" reads a bare number such as
    // `13485` (ISO 13485, a skill keyword) as a version.
    var licenceWords = wordsOf(card.dataset.license);
    var versionWords = wordsOf(version);
    if (card.dataset.tags) {
      fields.push([
        String(card.dataset.tags).replace(/[^\s,]+/g, function (t) {
          if (saysOnly(t, licenceWords)) return '';
          return saysOnly(t, versionWords) ? '' : t;
        }),
        W.Label,
      ]);
    }
    // The visible chips, minus the two badges that answer facets rather than
    // words, and minus the licence chip, identified by the card's own
    // data-license so a new licence needs no edit.
    card.querySelectorAll('.ext-tags .tag, .skill-tags .tag, .wf-tags .tag').forEach(function (chip) {
      if (chip.hasAttribute('data-privacy-badge') || chip.hasAttribute('data-affiliation-badge')) return;
      if (saysOnly(chip.textContent, licenceWords)) return;
      fields.push([chip.textContent, W.Label]);
    });
    return fields;
  }

  /* The cards `q` matches, as a Set. An empty query matches everything. The
     shelves are NOT reordered by rank: DOM order is editorial. */
  function searchMatches(q, cards, noise) {
    return window.MarketplaceSearch.matching(q, noise, cards, cardFields);
  }

  /* ── Chip helpers (shared by both chip bars) ───────────────── */
  function onChipClick(bar, btn) {
    if (!btn.dataset.facet) {
      bar.querySelectorAll('.fchip').forEach(c => { c.classList.remove('active'); c.setAttribute('aria-pressed', 'false'); });
      btn.classList.add('active');
      btn.setAttribute('aria-pressed', 'true');
    } else {
      btn.classList.toggle('active');
      btn.setAttribute('aria-pressed', btn.classList.contains('active') ? 'true' : 'false');
      const allBtn = bar.querySelector('.fchip[data-facet=""]');
      const anyActive = bar.querySelector('.fchip.active:not([data-facet=""])');
      if (allBtn) { allBtn.classList.toggle('active', !anyActive); allBtn.setAttribute('aria-pressed', anyActive ? 'false' : 'true'); }
    }
    runFilter();
  }
  function activeChips(bar) {
    const map = {};
    if (!bar) return map;
    bar.querySelectorAll('.fchip.active').forEach(c => {
      if (!c.dataset.facet) return;
      (map[c.dataset.facet] = map[c.dataset.facet] || []).push(c.dataset.match);
    });
    return map;
  }

  /* ─────────────────────────────────────────────────────────────
     Extensions: rendered client-side from registry.json
     ───────────────────────────────────────────────────────────── */
  const FEATURED_EXT_IDS = ['cdw', 'ucsfomop', 'spoke'];
  // Registry ids can carry a version suffix (e.g. "spoke-0.5.1"), so match on the base slug.
  const featIndex = id => {
    id = (id || '').toLowerCase();
    for (let i = 0; i < FEATURED_EXT_IDS.length; i++) {
      const b = FEATURED_EXT_IDS[i];
      if (id === b || id.indexOf(b + '-') === 0) return i;
    }
    return -1;
  };
  const isAdapterExt = ext => /BRXT/i.test(ext.organization || '');
  let adaptersManualOpen = false;

  // An entry may omit `privacy` (an un-annotated card is public by
  // construction, and the generator resolves it that way), but an entry that
  // STATES a tier must state one of the two that exist. Absent and unreadable
  // are different things: calling an unreadable tier "public" is a reassurance
  // nobody computed. See readableTiers().
  const tierOf = (extension) => {
    if (!('privacy' in extension) || extension.privacy === undefined || extension.privacy === null) {
      return 'public';
    }
    return extension.privacy === 'private' || extension.privacy === 'public' ? extension.privacy : null;
  };

  // registry.json is fetched at runtime from a server this page cannot re-run
  // the generator against, so the generator's refusals do not protect the
  // renderer. One unreadable tier discards the whole payload, and the fallback
  // is the authored static rows, which carry their own badges.
  function readableTiers(extensions) {
    const bad = extensions.filter(e => tierOf(e) === null);
    if (bad.length === 0) return true;
    console.warn(
      'baam: keeping the static extension shelf. ' + bad.length +
      ' registry entr' + (bad.length === 1 ? 'y states a tier that is neither' : 'ies state a tier that is neither') +
      ' "private" nor "public": ' + bad.map(e => e.id + '=' + JSON.stringify(e.privacy)).join(', ')
    );
    return false;
  }

  // The affiliation a registry entry DECLARES, as a list. Absent means
  // unconstrained; readableAffiliations() has already refused anything present
  // and unusable.
  const affiliationOf = (extension) =>
    Array.isArray(extension.affiliation) ? extension.affiliation : [];

  // The badge label: the display name out of the registry's `institutions`
  // map, never the raw id. The " data" keeps it from reading as the ordinary
  // "UCSF" org tag.
  const institutionBadgeLabel = (institutions, id) => institutions[id] + ' data';

  // The affiliation half of readableTiers(). The generator hard-fails on an
  // empty affiliation, on one naming an institution the map does not declare,
  // and on one on a public card; rendering must not paper over any of them.
  function readableAffiliations(extensions, institutions) {
    const names = institutions && typeof institutions === 'object' ? institutions : {};
    const bad = [];
    extensions.forEach(e => {
      const declared = e.affiliation;
      if (declared === undefined || declared === null || !('affiliation' in e)) return;
      if (!Array.isArray(declared) || declared.length === 0) {
        bad.push(e.id + ': affiliation is ' + JSON.stringify(declared) +
          '; absent means unconstrained, so an empty one would render a constraint nobody declared');
        return;
      }
      if (tierOf(e) !== 'private') {
        bad.push(e.id + ': affiliation on a public extension; affiliation asks under whose ' +
          'agreements, which only arises once the data is private');
        return;
      }
      declared.forEach(id => {
        if (typeof names[id] !== 'string' || names[id].length === 0) {
          bad.push(e.id + ': affiliation names ' + JSON.stringify(id) +
            ', which the registry\'s institutions map does not name');
        }
      });
    });
    if (bad.length === 0) return true;
    console.warn(
      'baam: keeping the static extension shelf. ' + bad.length +
      ' registry affiliation' + (bad.length === 1 ? '' : 's') + ' cannot be rendered: ' + bad.join('; ')
    );
    return false;
  }

  /* ── Plain marks: a listing with no icon of its own ──
     The app draws such an item with its kind's plain mark, in a neutral tile
     (PLAIN in ui/desktop/src/components/icons/PackageIcon.tsx: the Puzzle, the
     Skill and the Pipeline of ENTITY_ICONS, here at two thirds of their 24
     unit size). So does this page: a card's picture is never chosen by the
     item's id, name, keywords or category. These are PLAIN_MARKS in
     scripts/write-icons.mjs, which draws them into baam.html's static tiles;
     icon-check.test.mjs holds the two equal. */
  const PLAIN_MARKS = {
    extension: '<svg class="glyph" viewBox="0 0 16 16"><path d="M10.26 2.927a.667 .667 0 0 0 1.12-.316 1.667 1.667 0 1 1 2.009 2.01 .667 .667 0 0 0-.316 1.12l1.122 1.121a1.609 1.609 0 0 1 0 2.276L13.073 10.26a.667 .667 0 0 1-1.12-.316 1.667 1.667 0 1 0-2.009 2.01 .667 .667 0 0 1 .316 1.12l-1.122 1.121a1.609 1.609 0 0 1-2.276 0L5.74 13.073a.667 .667 0 0 0-1.12 .316 1.667 1.667 0 1 1-2.009-2.01 .667 .667 0 0 0 .316-1.12l-1.122-1.121a1.609 1.609 0 0 1 0-2.276L2.927 5.74a.667 .667 0 0 1 1.12 .316 1.667 1.667 0 1 0 2.009-2.01 .667 .667 0 0 1-.316-1.12l1.122-1.121a1.609 1.609 0 0 1 2.276 0z"/></svg>',
    skill: '<svg class="glyph" viewBox="0 0 16 16"><rect x="2.333" y="2.333" width="11.333" height="11.333" rx="2.667"/><path d="M8.5 4.667 6 8.333h4L7.5 11.333"/></svg>',
    workflow: '<svg class="glyph" viewBox="0 0 16 16"><rect x="1.5" y="1.5" width="5" height="5" rx="1.167"/><rect x="9.5" y="1.5" width="5" height="5" rx="1.167"/><rect x="9.5" y="9.5" width="5" height="5" rx="1.167"/><path d="M6.5 4h3M12 6.5v3"/></svg>'
  };
  function detailsFor(id) { return (window.BAAM_DETAILS || {})[id] || null; }

  /* ── Item icons: each listing's own drawing ──
     Every skill, extension and workflow carries its own icon.svg, drawn by its
     maker (docs/extensions/package-icons.md). scripts/write-icons.mjs checks
     the mirror in catalog/icons/ and writes icons.json, keyed
     "<kind>:<registry id>", and draws the same icons into baam.html's static
     tiles with their colours as data-pi and data-pi-accents. Here a tile is
     drawn from icons.json, else coloured from those attributes, else left
     with its kind's plain mark (PLAIN_MARKS above). A rendered extension
     card first takes the tile its static card carried (harvestTiles), so a
     missing icons.json never trades a maker's icon for the plain mark. An
     entry is drawn only after the renderer's two checks
     (WIRE_PATH and WIRE_COLOR in scripts/lib/icon-check.mjs), with
     createElementNS and setAttribute: no icon text ever reaches innerHTML. */
  const ICONS_VERSION = 1;
  const ICON_PATH = /^[MLCQAZ0-9 .\-]{1,2000}$/;
  const ICON_COLOR = /^#[0-9a-f]{6}$/;
  const ICON_MARKS = 10;
  const ICON_ACCENTS = 2;
  const SVG_NS = 'http://www.w3.org/2000/svg';
  let ICONS = null;
  let iconsReady = Promise.resolve(null);

  /* An icon as icons.json gives it, or null when any part fails a check. */
  function readIconEntry(value) {
    if (!isRecord(value) || Object.keys(value).some(k => k !== 'color' && k !== 'accents' && k !== 'marks')) return null;
    const accents = value.accents === undefined ? [] : value.accents;
    if (typeof value.color !== 'string' || !ICON_COLOR.test(value.color)) return null;
    if (!Array.isArray(accents) || accents.length > ICON_ACCENTS) return null;
    if (!accents.every(a => typeof a === 'string' && ICON_COLOR.test(a))) return null;
    const marks = value.marks;
    if (!Array.isArray(marks) || marks.length < 1 || marks.length > ICON_MARKS) return null;
    for (const m of marks) {
      if (!isRecord(m) || Object.keys(m).some(k => k !== 'd' && k !== 'stroke' && k !== 'fill')) return null;
      if (typeof m.d !== 'string' || !ICON_PATH.test(m.d)) return null;
      if (m.stroke !== undefined && m.stroke !== 0) return null;
      if (m.fill !== undefined && !(m.fill === 0 || (Number.isInteger(m.fill) && m.fill >= 1 && m.fill <= accents.length))) return null;
      if (m.stroke === undefined && m.fill === undefined) return null;
    }
    return { color: value.color, accents, marks };
  }

  function loadIcons() {
    let request;
    try {
      request = fetch('icons.json', { cache: 'no-store' });
    } catch (e) {
      return Promise.resolve(null);
    }
    return request
      .then(res => (res.ok ? res.json() : null))
      .then(data => (isRecord(data) && data.version === ICONS_VERSION && isRecord(data.icons) ? data.icons : null))
      .catch(() => null)
      .then(icons => {
        ICONS = icons;
        if (icons) paintTiles(document);
        return icons;
      });
  }

  function iconFor(key) {
    if (!ICONS || !key || !Object.prototype.hasOwnProperty.call(ICONS, key)) return null;
    return readIconEntry(ICONS[key]);
  }

  /* The key icons.json files a card under: its kind and its registry id. */
  function iconKeyOf(card) {
    if (card.classList.contains('ext-card')) {
      const id = extIdOf(card);
      return id ? 'extension:' + id : '';
    }
    if (card.classList.contains('skill-card')) {
      const id = skillIdOf(card);
      return id ? 'skill:' + id : '';
    }
    if (card.classList.contains('wf-card')) {
      const a = card.querySelector('.skill-dl-btn[download]');
      const name = a ? fileOf(a.getAttribute('download')) : '';
      return /\.ya?ml$/i.test(name) ? 'workflow:' + name.replace(/\.ya?ml$/i, '') : '';
    }
    return '';
  }

  /* The tile's colour mixes (baam.css) read these three. */
  function setIconColours(tile, color, accents) {
    tile.style.setProperty('--pi', color);
    for (let i = 1; i <= ICON_ACCENTS; i++) {
      if (accents[i - 1]) tile.style.setProperty('--pi-a' + i, accents[i - 1]);
      else tile.style.removeProperty('--pi-a' + i);
    }
    tile.classList.add('pi');
  }

  function drawIcon(tile, icon) {
    const svg = document.createElementNS(SVG_NS, 'svg');
    svg.setAttribute('viewBox', '0 0 16 16');
    svg.setAttribute('aria-hidden', 'true');
    icon.marks.forEach(m => {
      const path = document.createElementNS(SVG_NS, 'path');
      const cls = [];
      if (m.fill !== undefined) cls.push('pi-f' + m.fill);
      if (m.stroke === undefined) cls.push('pi-n');
      if (cls.length) path.setAttribute('class', cls.join(' '));
      path.setAttribute('d', m.d);
      svg.appendChild(path);
    });
    tile.replaceChildren(svg);
    tile.setAttribute('aria-hidden', 'true');
    setIconColours(tile, icon.color, icon.accents);
  }

  /* The colours write-icons.mjs put on a static tile, or null. */
  function staticColours(tile) {
    const color = tile.getAttribute('data-pi');
    if (!color || !ICON_COLOR.test(color)) return null;
    const accents = (tile.getAttribute('data-pi-accents') || '').split(' ').filter(Boolean);
    if (accents.length > ICON_ACCENTS || !accents.every(a => ICON_COLOR.test(a))) return null;
    return { color, accents };
  }

  function paintTiles(scope) {
    (scope || document).querySelectorAll('.ext-card, .skill-card, .wf-card').forEach(card => {
      const tile = card.querySelector('.icon-tile');
      if (!tile) return;
      const icon = iconFor(iconKeyOf(card));
      if (icon) {
        drawIcon(tile, icon);
        return;
      }
      const own = staticColours(tile);
      if (own) setIconColours(tile, own.color, own.accents);
    });
  }

  /* The static extension cards' tiles that write-icons.mjs drew from the
     mirror, by registry id, read before the static grid is emptied. */
  const harvestedTiles = new Map();
  function harvestTiles() {
    document.querySelectorAll('#extensions-grid .ext-card').forEach(card => {
      const tile = card.querySelector('.icon-tile[data-pi]');
      const id = extIdOf(card);
      if (id && tile) harvestedTiles.set(id, tile);
    });
  }
  /* Each rendered extension card in `scope` gets a copy of its static tile, as
     nodes (never as text); paintTiles then draws over it what icons.json holds. */
  function restoreTiles(scope) {
    scope.querySelectorAll('.ext-card').forEach(card => {
      const tile = card.querySelector('.icon-tile');
      const kept = harvestedTiles.get(extIdOf(card));
      if (tile && kept) tile.replaceWith(kept.cloneNode(true));
    });
  }
  function toggleButton(name) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'row-toggle';
    b.setAttribute('aria-expanded', 'false');
    b.setAttribute('aria-label', 'Details for ' + name);
    if (baamTables) baamTables.more(b, 'Details');
    else b.textContent = 'Details';
    return b;
  }

  function extCardHtml(extension, featured, institutions) {
    const privacy = tierOf(extension);
    const privacyLabel = privacy === 'private' ? 'Private' : 'Public';
    // BOTH states are labelled: an unbadged row would read as "not yet
    // reviewed" rather than "public". `data-privacy-badge` marks this chip as
    // the tier's picture rather than a subject tag; the registry generator
    // skips it by that attribute, never by the class.
    const privacyBadge = `<span class="tag ${privacy}" data-privacy-badge>${privacyLabel}</span>`;
    // The institution badge, one chip per declared affiliation, immediately
    // after the tier it qualifies. Position is load-bearing: `trimTagRows`
    // drops chips from the END. A row with no `data-affiliation` renders
    // NOTHING here; absent means unconstrained.
    const affiliation = affiliationOf(extension);
    const affiliationBadges = affiliation.map(id =>
      `<span class="tag affiliation" data-affiliation-badge="${escapeHtml(id)}">` +
      `${escapeHtml(institutionBadgeLabel(institutions, id))}</span>`
    ).join('');
    // The institution badge and a "UCSF" subject tag say the same word; the
    // badge is the one derived from a declaration, so the tag gives way.
    const affiliationWords = {};
    affiliation.forEach(id => {
      affiliationWords[String(id).toLowerCase()] = 1;
      affiliationWords[String(institutions[id]).toLowerCase()] = 1;
    });
    // .ext-tags is exactly one row. The badge takes a slot, so only TWO real
    // tags follow it, and each institution badge takes one of those two.
    const rawTags = (extension.tags || []).filter(
      t => !/^apache/i.test(t) && !affiliationWords[t.toLowerCase()]
    );
    const budget = Math.max(0, 2 - affiliation.length);
    const tags = privacyBadge + affiliationBadges + rawTags.slice(0, budget).map(tag => {
      const low = tag.toLowerCase();
      const cls = low === 'ucsf' ? 'tag ucsf' : low === 'mcp' ? 'tag mcp' : 'tag';
      return `<span class="${cls}">${escapeHtml(tag)}</span>`;
    }).join('');
    const name = escapeHtml(extension.name);
    const org = escapeHtml([extension.organization, extension.version].filter(Boolean).join(' · '));
    const description = escapeHtml(extension.description);
    const filename = escapeHtml(extension.filename || 'download.brxt');
    const github = escapeHtml(extension.github || '#');
    const download = escapeHtml(extension.download || '#');
    const license = escapeHtml(extension.license || 'Apache-2.0');
    const orgStr = extension.organization || '';
    const orgToken = /BRXT/i.test(orgStr) ? 'brxt' : /UCSF/i.test(orgStr) ? 'ucsf' : '';
    const keywords = escapeHtml([extension.name, extension.organization, extension.version, extension.description, ...(extension.tags || [])].join(' '));
    const extName = escapeHtml(extension.extension_name || '');
    // The catalog's own id, which `cardFields` searches at Name weight.
    const registryId = escapeHtml(extension.id || '');
    const featCls = featured ? ' is-feat' : '';
    // ABSENT, not empty, when there is no affiliation: `data-affiliation=""`
    // is the one spelling the generator refuses outright.
    const affAttr = affiliation.length
      ? ` data-affiliation="${escapeHtml(affiliation.join(' '))}"`
      : '';
    return `<div class="ext-card${featCls}" data-registry-id="${registryId}" data-tags="${keywords}" data-license="${license}" data-org="${orgToken}" data-privacy="${privacy}" data-extension-name="${extName}"${affAttr}>
      <div class="ext-card-header">
        <div class="icon-tile" aria-hidden="true">${PLAIN_MARKS.extension}</div>
        <div class="ext-meta"><h3>${name}</h3><div class="ext-org">${org}</div></div>
        <a href="${github}" target="_blank" rel="noopener" class="ext-gh-link" title="${name} on GitHub" aria-label="${name} on GitHub"></a>
      </div>
      <p class="ext-desc">${description}</p>
      <div class="ext-footer">
        <div class="ext-tags">${tags}</div>
        <a href="${download}" class="brxt-chip" title="Download ${filename}" aria-label="Download ${filename}">.brxt</a>
      </div>
    </div>`;
  }

  function buildExtChips(extensions) {
    const bar = document.getElementById('ext-chips');
    if (!bar) return;
    const N = extensions.length;
    const freq = {};
    extensions.forEach(e => (e.tags || []).forEach(t => {
      const low = t.toLowerCase();
      if (low === 'mcp' || low === 'ucsf' || /^apache/i.test(t)) return;
      freq[t] = (freq[t] || 0) + 1;
    }));
    const tags = Object.keys(freq)
      .filter(t => freq[t] >= 2 && freq[t] <= N * 0.8)
      .sort((a, b) => freq[b] - freq[a] || a.localeCompare(b))
      .slice(0, 8);
    let html = '<button class="fchip active" type="button" aria-pressed="true" data-facet="" data-match="">All</button>';
    html += '<span class="chip-sep" aria-hidden="true"></span>';
    html += '<button class="fchip" type="button" aria-pressed="false" data-facet="privacy" data-match="private">Private</button>';
    html += '<button class="fchip" type="button" aria-pressed="false" data-facet="privacy" data-match="public">Public</button>';
    html += '<span class="chip-sep" aria-hidden="true"></span>';
    html += '<button class="fchip" type="button" aria-pressed="false" data-facet="org" data-match="ucsf">UCSF</button>';
    html += '<button class="fchip" type="button" aria-pressed="false" data-facet="org" data-match="brxt">Integrations</button>';
    if (tags.length) {
      html += '<span class="chip-sep" aria-hidden="true"></span>';
      html += tags.map(t => `<button class="fchip" type="button" aria-pressed="false" data-facet="tag" data-match="${escapeHtml(t.toLowerCase())}">${escapeHtml(t)}</button>`).join('');
    }
    bar.innerHTML = html;
    bar.querySelectorAll('.fchip').forEach(btn => btn.addEventListener('click', () => onChipClick(bar, btn)));
  }

  // `.ext-tags` is ONE row with `overflow: hidden`, so a chip that wraps is
  // deleted from view. Measure after layout and drop the chips that did not
  // fit, from the end, keeping the privacy badge (index 0) always. Re-run
  // whenever the row's width can change.
  function trimTagRows() {
    document.querySelectorAll('#extensions-section .ext-tags').forEach(row => {
      const chips = row.querySelectorAll('span');
      // `hidden` is a UA rule and loses to `.tag { display: inline-flex }`.
      chips.forEach(c => { c.style.display = ''; });
      for (let i = chips.length - 1; i > 0; i--) {
        if (row.scrollHeight <= row.clientHeight) break;
        chips[i].style.display = 'none';
      }
    });
  }

  function renderExtensions(extensions, institutions) {
    // The static cards' credit lines, read before the static grid is emptied:
    // the line a rendered card shows when credits.json has none for it.
    harvestCredits();
    // And their tiles: the icon a rendered card shows when icons.json has none for it.
    harvestTiles();
    // A visitor may be reading a static panel while the two feeds load.
    const expanded = new Set([...document.querySelectorAll('#extensions-grid .ext-card.open')].map(extIdOf));
    const focused = document.activeElement.closest('#extensions-grid .ext-card');
    const focusId = focused && extIdOf(focused);
    const featured = [], primary = [], adapters = [];
    extensions.forEach(e => {
      if (featIndex(e.id) !== -1) featured.push(e);
      else if (isAdapterExt(e)) adapters.push(e);
      else primary.push(e);
    });
    featured.sort((a, b) => featIndex(a.id) - featIndex(b.id));

    document.getElementById('ext-featured').innerHTML = featured.map(e => extCardHtml(e, true, institutions)).join('');
    document.getElementById('ext-featured-wrap').hidden = featured.length === 0;
    document.getElementById('ext-primary').innerHTML = primary.map(e => extCardHtml(e, false, institutions)).join('');
    const primaryWrap = document.getElementById('ext-primary-wrap');
    if (primaryWrap) primaryWrap.hidden = primary.length === 0;

    const adaptWrap = document.getElementById('ext-adapters-wrap');
    document.getElementById('ext-adapters').innerHTML = adapters.map(e => extCardHtml(e, false, institutions)).join('');
    adaptWrap.hidden = adapters.length === 0;
    if (adapters.length === 0) adaptWrap.dataset.empty = '1';
    document.getElementById('count-adapters').textContent = String(adapters.length);

    const staticGrid = document.getElementById('extensions-grid');
    if (staticGrid) staticGrid.innerHTML = '';
    fillCardCredits(document.getElementById('extensions-section'));
    restoreTiles(document.getElementById('extensions-section'));
    paintTiles(document.getElementById('extensions-section'));

    buildExtChips(extensions);
    updateCounts();
    if (adapters.length) {
      adaptersManualOpen = adapters.length <= 6 || adapters.some(e => expanded.has(e.id) || e.id === focusId);
      const names = adapters.map(e => e.name);
      const caption = el('p', 'adapter-names', new Intl.ListFormat('en-GB').format(names) + '.');
      document.getElementById('ext-adapters-toggle').before(caption);
      applyAdapterVisibility(false);
    }
    const shelf = document.getElementById('extensions-section');
    initRows(shelf);
    shelf.querySelectorAll('.ext-card').forEach(card => {
      const id = extIdOf(card);
      if (expanded.has(id)) setOpen(card, true);
      if (id === focusId) card.querySelector('.row-toggle').focus({ preventScroll: true });
    });
    trimTagRows();
  }

  function applyAdapterVisibility(filtering) {
    const wrap = document.getElementById('ext-adapters-wrap');
    const grid = document.getElementById('ext-adapters');
    const btn = document.getElementById('ext-adapters-toggle');
    if (!wrap || !grid || !btn || wrap.dataset.empty === '1') return;
    if (grid.querySelectorAll('.ext-card').length === 0) return;
    if (filtering) {
      grid.hidden = false;
      btn.hidden = true;
    } else {
      grid.hidden = !adaptersManualOpen;
      btn.hidden = false;
      btn.classList.toggle('open', adaptersManualOpen);
      btn.setAttribute('aria-expanded', adaptersManualOpen ? 'true' : 'false');
      btn.querySelector('.lbl').textContent = adaptersManualOpen
        ? 'Show fewer'
        : ('Show all ' + grid.querySelectorAll('.ext-card').length + ' integrations');
    }
  }

  /* ── What a card is searched BY ─────────────────────────────
     The licence is not part of it. Every card in this catalog is Apache-2.0,
     so it separates nothing, and it reached the haystack three ways:
     `data-license`, an `Apache-2.0` chip, and on a skill the `apache` keyword
     in `data-tags`. Measured on 2026-09-12, `apache`, `Apache-2.0` and `pac`
     each returned every card. The same rule lives in
     crates/biorouter/src/catalog_search.rs (`names_only_the_license`) and
     ui/desktop/src/components/baam/search.ts; this is the third copy. By
     WORDS and not by equality, because the chip says `Apache-2.0` while the
     keyword says `apache`. */
  const WORD_BREAK = /[^\p{Alphabetic}\p{N}]+/u;

  function wordsOf(text) {
    return String(text == null ? '' : text).toLowerCase().split(WORD_BREAK).filter(Boolean);
  }

  /* Does `label` say nothing that `words` does not? An empty label says
     nothing at all, which is not the same as saying only these words, so it
     is kept. */
  function saysOnly(label, words) {
    const labelWords = wordsOf(label);
    return labelWords.length > 0 && labelWords.every(w => words.indexOf(w) !== -1);
  }

  function searchHaystack(card) {
    const licenseWords = wordsOf(card.dataset.license);
    // The row's own text, without the detail panel an open row carries: the
    // tag facets answer from what a row says, not from how far a visitor has
    // opened it. Nor the credit line: a facet answers exactly as it did before
    // the line existed (who made a row is not a subject it is filed under).
    let text = '';
    card.childNodes.forEach(n => {
      if (n.nodeType === 1 && (n.classList.contains('row-detail') || n.classList.contains('item-credit'))) return;
      text += ' ' + n.textContent;
    });
    // A chip is part of the text, so a licence chip is removed from that
    // string rather than skipped while assembling one.
    if (licenseWords.length) {
      card.querySelectorAll('.tag').forEach(chip => {
        const label = chip.textContent;
        if (label && saysOnly(label, licenseWords)) text = text.split(label).join(' ');
      });
    }
    // Separators are preserved and only a licence token is blanked, so a phrase
    // spanning two keywords still matches as it did.
    const tags = String(card.dataset.tags || '')
      .replace(/[^\s,]+/g, t => (saysOnly(t, licenseWords) ? '' : t));
    return (text + ' ' + tags).toLowerCase();
  }

  function anyShown(sel) {
    return Array.prototype.some.call(document.querySelectorAll(sel), c => c.style.display !== 'none');
  }

  function filterExtensions(q) {
    const bar = document.getElementById('ext-chips');
    const active = activeChips(bar);
    const facets = Object.keys(active);
    const filtering = !!q || facets.length > 0;
    applyAdapterVisibility(filtering);

    const cards = document.querySelectorAll('#extensions-section .ext-card');
    const hits = searchMatches(q, cards, window.MarketplaceSearch.EXTENSION_NOISE);
    let visible = 0;
    cards.forEach(c => {
      const hay = searchHaystack(c);
      let show = (!q || hits.has(c));
      if (show) {
        for (let i = 0; i < facets.length; i++) {
          const f = facets[i], vals = active[f];
          // `org` and `privacy` are exact-value facets: they match the card's
          // own dataset entry, not a substring of its prose. A privacy
          // substring match would make every card mentioning "private" answer
          // the Private chip.
          const ok = (f === 'org' || f === 'privacy') ? vals.indexOf(c.dataset[f] || '') !== -1 : vals.some(v => hay.indexOf(v) !== -1);
          if (!ok) { show = false; break; }
        }
      }
      c.style.display = show ? '' : 'none';
      if (show) visible++;
    });

    const featWrap = document.getElementById('ext-featured-wrap');
    if (featWrap && featWrap.dataset.empty !== '1' && document.querySelector('#ext-featured .ext-card')) {
      featWrap.hidden = !anyShown('#ext-featured .ext-card');
    }
    const primaryWrap = document.getElementById('ext-primary-wrap');
    if (primaryWrap && document.querySelector('#ext-primary .ext-card')) {
      primaryWrap.hidden = !anyShown('#ext-primary .ext-card');
    }
    const adaptHead = document.getElementById('ext-adapters-head');
    if (adaptHead) adaptHead.hidden = filtering && !anyShown('#ext-adapters .ext-card');
    const nr = document.getElementById('extensions-no-results');
    if (nr) nr.style.display = (visible === 0) ? '' : 'none';
    // The note says something only while a filter narrows the shelf; in the
    // browse state the tab already carries the total.
    setCount('ext-total-count', filtering ? (visible + ' of ' + cards.length + ' extensions') : '');
    // A row inside a hidden container measures zero and cannot be trimmed, so
    // re-run once every card's final display is set.
    trimTagRows();
  }

  async function loadRegistryExtensions() {
    try {
      const res = await fetch('registry.json', { cache: 'no-store' });
      if (!res.ok) throw new Error('registry fetch failed');
      const registry = await res.json();
      if (!Array.isArray(registry.extensions) || registry.extensions.length === 0) return;
      // Validated BEFORE anything is written to the DOM: renderExtensions()
      // empties the static grid as its last step, so a half-applied render has
      // already destroyed the fallback it would need to fall back to.
      if (!readableTiers(registry.extensions)) return;
      if (!readableAffiliations(registry.extensions, registry.institutions)) return;
      // The card lines come from credits.json, fetched beside the registry.
      // creditsReady never rejects: a missing or unreadable file resolves to
      // null, the line harvested from the static card stands in, and the shelf
      // renders all the same.
      await creditsReady;
      // So is icons.json, which never rejects either: each card is drawn with
      // its own icon at once, rather than with a fallback that then changes.
      await iconsReady;
      renderExtensions(registry.extensions, registry.institutions || {});
      if (activeShelf === 'extensions') runFilter();
    } catch (e) { /* keep the static no-JS fallback rows */ }
  }

  /* ─────────────────────────────────────────────────────────────
     Skills: static HTML, filtered and progressively disclosed
     ───────────────────────────────────────────────────────────── */
  const featuredRows = new WeakMap();
  const SKILL_PREVIEW = 8;

  function initFeaturedSkills() {
    const featured = document.getElementById('skills-featured');
    const rows = new Map();
    document.querySelectorAll('#skills-section .skill-grid .skill-card').forEach(card => {
      rows.set(card.querySelector('.skill-dl-btn').href, card);
    });
    const cards = featured.querySelectorAll('.skill-card');
    let matches = 0;
    cards.forEach(card => {
      const file = card.querySelector('.skill-dl-btn');
      const row = rows.get(file.href);
      if (!row) return;
      matches++;
      featuredRows.set(card, row);
      file.hidden = true;
      const grid = row.closest('.skill-grid');
      const group = grid.previousElementSibling.querySelector('h2').textContent.trim();
      const label = 'Find it in ' + group;
      const jump = el('a', 'tl-feat-jump', label);
      jump.href = '#skills';
      jump.setAttribute('aria-label', label + ', ' + nameOf(card));
      baamTables?.link(jump, { action: true });
      file.after(jump);
    });
    if (matches === cards.length) {
      featured.querySelector('.group-head p').append('. Each is also listed in its group below.');
    } else if (matches) {
      featured.querySelector('.group-head p').append('. Follow a group link to find its download.');
    }
  }

  function jumpToSkill(row) {
    const grid = row.closest('.skill-grid');
    if (grid.classList.contains('collapsed') && !row.getClientRects().length) {
      document.querySelector('.show-all-btn[data-target="' + grid.id + '"]').click();
    }
    const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
    row.scrollIntoView({ block: 'center', behavior: reduce ? 'instant' : 'smooth' });
    row.querySelector('.skill-dl-btn').focus({ preventScroll: true });
    if (!reduce) {
      row.classList.remove('tl-flash');
      void row.offsetWidth;
      row.classList.add('tl-flash');
      row.addEventListener('animationend', () => row.classList.remove('tl-flash'), { once: true });
    }
  }

  function initSkills() {
    initFeaturedSkills();
    document.querySelectorAll('#skills-section .skill-card').forEach(card => {
      const type = card.querySelector('.skill-type');
      const tt = type.textContent.toLowerCase();
      const pack = /^(\d+)\s+skills?\b/.exec(tt);
      if (pack && Number(pack[1]) > 1) {
        card.dataset.packSize = pack[1];
        const rest = type.textContent.slice(pack[0].length);
        type.replaceChildren(el('span', 'pack-size', '1 zip · ' + pack[1] + ' skills inside'), rest);
      }
      card._type = tt.indexOf('auto-applied') !== -1 ? 'auto' : 'user';
      let cat = card.dataset.cat;
      if (!cat) { const g = card.closest('[data-cat]'); cat = g ? g.dataset.cat : ''; }
      card._cat = cat || '';
      // The catalog version (data-version), as a small chip after the type
      // line. A sibling of .skill-type, not inside it: the type line is a
      // searched field and the version is not.
      const ver = card.dataset.version;
      const meta = card.querySelector('.skill-meta');
      if (ver && meta && !meta.querySelector('.skill-ver')) {
        const chip = document.createElement('span');
        chip.className = 'skill-ver';
        if (window.BR?.setNumber) window.BR.setNumber(chip, 'v' + ver);
        else chip.textContent = 'v' + ver;
        meta.appendChild(chip);
      }
    });
    document.querySelectorAll('#skills-section .show-all-btn').forEach(btn => {
      btn.setAttribute('aria-expanded', 'false');
      btn.setAttribute('aria-controls', btn.dataset.target);
      btn.addEventListener('click', () => {
        const grid = document.getElementById(btn.dataset.target);
        if (!grid) return;
        const nowCollapsed = grid.classList.toggle('collapsed');
        btn.classList.toggle('open', !nowCollapsed);
        btn.setAttribute('aria-expanded', nowCollapsed ? 'false' : 'true');
        btn.querySelector('.lbl').textContent = nowCollapsed
          ? ('Show all ' + grid.querySelectorAll('.skill-card').length)
          : 'Show fewer';
        clampAll();
      });
    });
    const bar = document.getElementById('skill-chips');
    if (bar) bar.querySelectorAll('.fchip').forEach(btn => btn.addEventListener('click', () => onChipClick(bar, btn)));
  }

  function filterSkills(q) {
    const bar = document.getElementById('skill-chips');
    const active = activeChips(bar);
    const facets = Object.keys(active);
    const filtering = !!q || facets.length > 0;

    const cards = document.querySelectorAll('#skills-section .skill-card');
    const hits = searchMatches(q, cards, window.MarketplaceSearch.SKILL_NOISE);
    let total = 0, visible = 0;
    cards.forEach(c => {
      if (featuredRows.has(c)) {
        c.style.display = filtering ? 'none' : '';
        return;
      }
      total++;
      let show = (!q || hits.has(c));
      if (show) {
        for (let i = 0; i < facets.length; i++) {
          const f = facets[i], vals = active[f];
          let ok = true;
          if (f === 'category') ok = vals.indexOf(c._cat) !== -1;
          else if (f === 'type') ok = vals.indexOf(c._type) !== -1;
          if (!ok) { show = false; break; }
        }
      }
      c.style.display = show ? '' : 'none';
      if (show) visible++;
    });

    // Group heads and collapse behaviour. A filtered group un-collapses, so
    // every row it kept is displayed.
    document.querySelectorAll('#skills-section .subsection-title').forEach(title => {
      let grid = title.nextElementSibling;
      while (grid && !(grid.classList && grid.classList.contains('skill-grid'))) grid = grid.nextElementSibling;
      if (!grid) return;
      // The group's own Show all button, by the grid it names. A sibling walk
      // ran on past a group that has none (Developer) and took the next
      // group's: it folded the Developer grid to eight rows that no button
      // could show again.
      const btn = grid.id
        ? document.querySelector('#skills-section .show-all-btn[data-target="' + grid.id + '"]')
        : null;
      const anyVisible = Array.prototype.some.call(grid.querySelectorAll('.skill-card'), c => c.style.display !== 'none');
      title.style.display = anyVisible ? '' : 'none';
      grid.style.display = anyVisible ? '' : 'none';
      if (btn) btn.style.display = anyVisible ? '' : 'none';
      const size = grid.querySelectorAll('.skill-card').length;
      if (filtering || size <= SKILL_PREVIEW) {
        grid.classList.remove('collapsed');
        if (btn) btn.hidden = true;
      } else if (btn) {
        btn.hidden = false;
        btn.classList.remove('open');
        btn.setAttribute('aria-expanded', 'false');
        grid.classList.add('collapsed');
        btn.querySelector('.lbl').textContent = 'Show all ' + size;
      }
    });

    // An unmatched Featured card keeps its own actions and counts as a listed skill.
    document.getElementById('skills-featured').hidden = !anyShown('#skills-featured .skill-card');
    const nr = document.getElementById('skills-no-results');
    if (nr) nr.style.display = visible ? 'none' : '';
    setCount('skills-total-count', filtering ? (visible + ' of ' + total + ' skills') : '');
  }

  /* ── Workflows: static HTML ─────────────────────────────────── */
  function filterWorkflows(q) {
    const cards = document.querySelectorAll('#workflows-section .wf-card');
    const hits = searchMatches(q, cards, window.MarketplaceSearch.WORKFLOW_NOISE);
    let visible = 0;
    cards.forEach(c => {
      const show = !q || hits.has(c);
      c.style.display = show ? '' : 'none';
      if (show) visible++;
    });
    const nr = document.getElementById('workflows-no-results');
    if (nr) nr.style.display = (q && visible === 0) ? '' : 'none';
  }

  /* ─────────────────────────────────────────────────────────────
     Opening a row in place
     ───────────────────────────────────────────────────────────── */
  const ROW = '.ext-card, .skill-card, .wf-card';

  function fileOf(href) { return String(href || '').split('?')[0].split('/').pop(); }
  function slugOf(href) { return fileOf(href).replace(/\.(brxt|zip)$/i, ''); }
  function nameOf(card) { const h = card.querySelector('h3'); return h ? h.textContent.trim() : ''; }

  // The registry id, the way build-registry.mjs derives it: the declared
  // data-registry-id, else the download file name without its extension.
  function extIdOf(card) {
    if (card.dataset.registryId) return card.dataset.registryId.trim();
    const dl = card.querySelector('.brxt-chip');
    return dl ? slugOf(dl.getAttribute('href')) : '';
  }

  // `key` names the row for code (data-row): the credits row is placed before
  // the row named "install". Labels and keys are constants of this file.
  function row(label, html, key) {
    const attr = key ? ` data-row="${key}"` : '';
    return `<div class="detail-row"${attr}><dt>${label}</dt><dd>${html}</dd></div>`;
  }
  function list(items, cls) {
    return `<ul class="${cls}">${items.map(t => `<li>${escapeHtml(t)}</li>`).join('')}</ul>`;
  }

  // The one place the page says how a secret is entered. It shows only on a
  // row whose requirements name a secret (a key, token, password or
  // passcode), and the requirements text itself never repeats it.
  const SECRET_NOTE = '<p class="fine">Biorouter asks for these values in its own dialog when you install it, and keeps the secret ones in your system\'s credential store. Never paste a secret into a chat.</p>';
  function needsSecret(d) {
    return !!(d && d.needs && /secret|PASSWORD|PASSCODE|_KEY\b|TOKEN/.test(d.needs));
  }

  // "Comes with the A skill.", "the A and B skills.", "the A, B and C skills.":
  // the page's own lists put no comma before "and".
  function skillsLine(skills) {
    const names = skills.map(s => `<code>${escapeHtml(s)}</code>`);
    const last = names.pop();
    const list = names.length ? names.join(', ') + ' and ' + last : last;
    return `Comes with the ${list} ${names.length ? 'skills' : 'skill'}.`;
  }

  function extDetailHtml(card) {
    const id = extIdOf(card);
    const d = detailsFor(id);
    const name = escapeHtml(nameOf(card));
    const dl = card.querySelector('.brxt-chip');
    const href = dl ? dl.getAttribute('href') : '';
    const file = escapeHtml(fileOf(href));
    const gh = card.querySelector('.ext-gh-link');
    const rows = [];
    if (d && d.what) rows.push(row('What it does', `<p>${escapeHtml(d.what)}</p>`));
    if (card.dataset.privacy === 'private') {
      // A local model always qualifies (privacy/affiliation.rs compatible()),
      // so the refusal is named by tier, never as "hosted outside UCSF".
      rows.push(row('Privacy', '<p>Private. Public models cannot use it. When it answers in a chat, that chat becomes private and stays private, and public models are refused there from then on.</p>'));
    }
    if (d && d.asks && d.asks.length) rows.push(row('Try asking', list(d.asks, 'asks')));
    if (d && d.tools && d.tools.length) {
      let html = `<p class="tools">${d.tools.map(t => `<code>${escapeHtml(t)}</code>`).join('')}</p>`;
      if (d.toolsNote) html += `<p class="fine">${escapeHtml(d.toolsNote)}</p>`;
      if (d.skills && d.skills.length) html += `<p class="fine">${skillsLine(d.skills)}</p>`;
      rows.push(row('Main tools', html));
    }
    if (d && d.needs) rows.push(row('Requirements', `<p>${escapeHtml(d.needs)}</p>`));
    if (d && d.sources && d.sources.length) rows.push(row('Data sources', list(d.sources, 'src')));
    rows.push(row('Install', `<ul class="how">
      <li><span class="k">In the app</span><span>In Extensions, open ${name} under Marketplace and choose Install. If there’s no Marketplace section, choose Add → Browse marketplace, then Add beside the extension. Review the details and choose Install extension.</span></li>
      <li><span class="k">From a file</span><span>Download <a href="${escapeHtml(href)}">${file}</a>. In Extensions, open Add or Add extension, choose Install from file (.brxt) and drop in the file.</span></li>
      <li><span class="k">At a terminal</span><div class="install-command"><code>biorouter extension install ./${file}</code></div></li>
    </ul>${needsSecret(d) ? SECRET_NOTE : ''}`, 'install'));
    const links = [];
    if (gh) links.push(`<a class="text-link" href="${escapeHtml(gh.getAttribute('href'))}" target="_blank" rel="noopener">Source on GitHub</a>`);
    ((d && d.links) || []).forEach(l => links.push(`<a class="text-link" href="${escapeHtml(l.href)}" target="_blank" rel="noopener">${escapeHtml(l.label)}</a>`));
    return `<dl class="detail-list">${rows.join('')}</dl>` + (links.length ? `<p class="detail-links">${links.join('')}</p>` : '');
  }

  // The pack size comes from the original type line, before the download label is added.
  function skillTypeHtml(card) {
    const line = card.querySelector('.skill-type');
    const parts = String(line ? line.textContent : '').split('·').map(t => t.trim());
    const slug = parts.find(t => t.charAt(0) === '/');
    if (card.dataset.packSize) return `<p>A package of ${escapeHtml(card.dataset.packSize)} skills. The agent loads each one on its own when a task needs it.</p>`;
    if (/^user-invocable$/i.test(parts[0] || '') && slug) {
      return `<p>User-invocable: you start it by name. Type <code>${escapeHtml(slug)}</code> in the chat box and pick it from the list. The agent can also load it when a task needs it.</p>`;
    }
    if (/^auto-applied$/i.test(parts[0] || '')) return '<p>Auto-applied. The agent loads it on its own when a task needs it, so you do not need to name it.</p>';
    return '';
  }

  function skillDetailHtml(card) {
    const name = escapeHtml(nameOf(card));
    const dl = card.querySelector('.skill-dl-btn');
    const href = dl ? dl.getAttribute('href') : '';
    const file = escapeHtml(fileOf(href));
    const type = skillTypeHtml(card);
    return `<dl class="detail-list">${type ? row('How it runs', type) : ''}${row('Install', `<ul class="how">
      <li><span class="k">In the app</span><span>In Skills, open ${name} under Marketplace and choose Install. If there’s no Marketplace section, choose Add → Browse marketplace, tick the item and choose the install button showing the skill count.</span></li>
      <li><span class="k">From a file</span><span>Download <a href="${escapeHtml(href)}">${file}</a>. In Skills, open Add or Add skill, choose From a repository or .zip… and drop in the file.</span></li>
    </ul>`, 'install')}</dl>`;
  }

  function setOpen(card, open) {
    const btn = card.querySelector(':scope > .row-toggle');
    let panel = card.querySelector(':scope > .row-detail');
    if (open && !panel) {
      panel = document.createElement('div');
      panel.className = 'row-detail';
      panel.id = 'detail-' + Math.random().toString(36).slice(2, 9);
      panel.innerHTML = card.classList.contains('skill-card') ? skillDetailHtml(card) : extDetailHtml(card);
      insertCreditsRow(card, panel);
      card.appendChild(panel);
      panel.querySelectorAll('.detail-links .text-link').forEach(a => baamTables?.link(a));
      panel.querySelectorAll('.how a').forEach(a => baamTables?.fileLink(a));
      const command = panel.querySelector('.install-command');
      if (command) baamTables?.well(command, {
        self: true,
        copy: command.textContent,
        ariaLabel: 'Copy the install command for ' + fileOf(card.querySelector('.brxt-chip').href),
      });
      baamTables?.links(panel);
    }
    if (panel) {
      panel.hidden = !open;
      if (btn) btn.setAttribute('aria-controls', panel.id);
    }
    card.classList.toggle('open', open);
    if (btn) btn.setAttribute('aria-expanded', open ? 'true' : 'false');
    if (!open) card.querySelectorAll(':scope > .ext-desc, :scope > .skill-desc, :scope > .wf-desc').forEach(clampDesc);
  }

  function initRows(scope) {
    scope.querySelectorAll(ROW).forEach(card => {
      if (featuredRows.has(card)) return;
      const name = nameOf(card);
      card.appendChild(toggleButton(name));
      const box = card.querySelector('.brxt-chip, .skill-dl-btn');
      const file = box.download || fileOf(box.href);
      const ext = baamTables ? baamTables.extOf(file) : file.slice(file.lastIndexOf('.'));
      const label = ('Download ' + ext).trim();
      box.setAttribute('aria-label', [label, file, name].join(', '));
      baamTables?.download(box, { label });
      const repo = card.querySelector('.ext-gh-link');
      if (repo) {
        repo.setAttribute('aria-label', name + ' on GitHub');
        baamTables?.link(repo, { label: 'GitHub', action: true });
      }
    });
    baamTables?.links(scope);
  }

  function onRowClick(e) {
    const card = e.target.closest(ROW);
    if (!card || !card.closest('#main')) return;
    const jump = e.target.closest('.tl-feat-jump');
    if (jump) {
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
    } else if (!e.target.closest('.row-toggle')) {
      // Links, buttons, the open panel and a text selection keep their own meaning.
      if (e.target.closest('a, button, input, .row-detail')) return;
      const sel = window.getSelection && window.getSelection();
      if (sel && String(sel).trim() && card.contains(sel.anchorNode)) return;
    }
    const twin = featuredRows.get(card);
    if (twin) jumpToSkill(twin);
    else setOpen(card, !card.classList.contains('open'));
  }

  /* ── Two lines of description on a closed row ────────────────
     The text is split, never cut: the paragraph's textContent stays exactly
     the description, which is what the search and the facets read, and an
     open row shows the rest. A CSS line clamp looks the same but leaves the
     hidden lines laid out under the paragraph, on top of the tag row. */
  const CLAMP_LINES = 2;
  const CLAMP_SEL = '#extensions-section .ext-desc, #workflows-section .wf-desc, #skills-section .skill-desc';

  function clampDesc(p) {
    const card = p.closest(ROW);
    // An open row shows everything; it is measured again when it closes.
    if (!card || card.classList.contains('open')) return;
    const width = p.clientWidth;
    if (!width) return; // not laid out: a hidden shelf, group or row
    const text = p.textContent;
    const key = width + '|' + text;
    if (p._clampKey === key) return;
    p._clampKey = key;
    // Only a plain text paragraph, or one this function split before.
    for (const child of p.children) {
      if (!child.classList.contains('d-lead') && !child.classList.contains('d-rest')) return;
    }
    p.classList.remove('clamped');
    p.textContent = text;
    const node = p.firstChild;
    if (!node) return;
    const lineHeight = parseFloat(getComputedStyle(p).lineHeight) || 23;
    const box = () => p.getBoundingClientRect().height;
    if (box() <= lineHeight * CLAMP_LINES + 1) return;
    // The last character that still ends on line two.
    const bottom = p.getBoundingClientRect().top + lineHeight * CLAMP_LINES + 1;
    const range = document.createRange();
    const fits = k => {
      range.setStart(node, 0);
      range.setEnd(node, k);
      const rects = range.getClientRects();
      return rects.length === 0 || rects[rects.length - 1].bottom <= bottom;
    };
    let lo = 0, hi = text.length;
    while (hi - lo > 1) { const mid = (lo + hi) >> 1; if (fits(mid)) lo = mid; else hi = mid; }
    // Split at a space, backing off a word at a time until the ellipsis fits.
    const lead = document.createElement('span');
    const rest = document.createElement('span');
    lead.className = 'd-lead';
    rest.className = 'd-rest';
    let cut = text.lastIndexOf(' ', lo);
    for (let tries = 0; tries < 8 && cut > 0; tries++) {
      // The ellipsis follows a word, never a comma or a full stop.
      let end = cut;
      while (end > 0 && /[\s,;:.]/.test(text.charAt(end - 1))) end--;
      if (end === 0) break;
      lead.textContent = text.slice(0, end);
      rest.textContent = text.slice(end);
      if (!lead.parentNode) { p.replaceChildren(lead, rest); p.classList.add('clamped'); }
      if (box() <= lineHeight * CLAMP_LINES + 1) return;
      cut = text.lastIndexOf(' ', cut - 1);
    }
    // Nothing fitted: show the whole text rather than a broken one.
    p.classList.remove('clamped');
    p.textContent = text;
  }

  function clampAll() {
    document.querySelectorAll(CLAMP_SEL).forEach(clampDesc);
  }

  /* ── Provenance and credits ─────────────────────────────────
     credits.json is version 1 of the contract in
     landing/scripts/lib/credits.mjs: { version, curated_by, extensions: { id:
     Entry }, skills: { id: Entry } }, every Entry carrying its card `line`,
     its `summary` sentence, its sources, ideas, data and services, people,
     earlier versions and two links. It is fetched at runtime from a server
     this page cannot re-run the generator against, so every value is treated
     as untrusted text: it reaches the page through textContent and
     createTextNode only, and a link is drawn only for a URL that starts with
     http: or https:. Nothing here writes innerHTML.

     The static cards carry their lines in the HTML (write-credits.mjs writes
     them), so the no-JS view, the static fallback shelf and the skills shelf
     need nothing from this file. A rendered extension card gets its line
     from credits.json, else from the static card it replaced. */
  const CREDITS_VERSION = 1;
  /* The same two constants as credits.mjs's PANEL_ROW_LABEL and PANEL_SOURCES_SHOWN. */
  const CREDITS_LABEL = 'Provenance and credits';
  const CREDITS_SHOWN = 3;
  let CREDITS = null;
  let creditsReady = Promise.resolve(null);
  const harvestedCredits = Object.create(null);

  const isRecord = x => !!x && typeof x === 'object' && !Array.isArray(x);
  const textOf = x => (typeof x === 'string' && x.trim() ? x.trim() : '');
  const records = x => (Array.isArray(x) ? x.filter(isRecord) : []);
  const strings = x => (Array.isArray(x) ? x.map(textOf).filter(Boolean) : []);
  // A value with its trailing spaces and full stops trimmed, for a sentence
  // that goes on after it.
  const trimEnd = x => textOf(x).replace(/[\s.]+$/, '');
  // Only a link the browser will treat as a web page: never javascript:,
  // data: or anything else a record could name.
  const webUrl = x => (typeof x === 'string' && /^https?:\/\//i.test(x) && URL.canParse(x) ? x : null);

  function loadCredits() {
    let request;
    try {
      request = fetch('credits.json', { cache: 'no-store' });
    } catch (e) {
      return Promise.resolve(null);
    }
    return request
      .then(res => (res.ok ? res.json() : null))
      .then(data => (isRecord(data) && data.version === CREDITS_VERSION && isRecord(data.extensions) && isRecord(data.skills) ? data : null))
      .catch(() => null)
      .then(data => {
        CREDITS = data;
        // A panel opened before the file arrived showed the card's line; it
        // now shows the whole row.
        if (data) refreshCreditRows();
        return data;
      });
  }

  function creditEntry(kind, id) {
    const map = CREDITS && CREDITS[kind];
    if (!isRecord(map) || !id || !Object.prototype.hasOwnProperty.call(map, id)) return null;
    return isRecord(map[id]) ? map[id] : null;
  }

  function skillIdOf(card) {
    const dl = card.querySelector('.skill-dl-btn');
    return dl ? slugOf(dl.getAttribute('href')) : '';
  }

  function harvestCredits() {
    document.querySelectorAll('#extensions-grid .ext-card').forEach(card => {
      const line = card.querySelector(':scope > .item-credit');
      const id = extIdOf(card);
      if (id && line && textOf(line.textContent)) harvestedCredits[id] = textOf(line.textContent);
    });
  }

  /* One p.item-credit, the next element after the description, on every
     extension card in `scope` that has none: the credits.json line, else the
     line the static card carried, else nothing. */
  function fillCardCredits(scope) {
    (scope || document).querySelectorAll('.ext-card').forEach(card => {
      if (card.querySelector(':scope > .item-credit')) return;
      const desc = card.querySelector(':scope > .ext-desc');
      const id = extIdOf(card);
      const entry = creditEntry('extensions', id);
      const line = (entry && textOf(entry.line)) || harvestedCredits[id] || '';
      if (!desc || !line) return;
      const p = document.createElement('p');
      p.className = 'item-credit';
      p.textContent = line;
      desc.after(p);
    });
  }

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text != null) node.textContent = text;
    return node;
  }

  // The name of a source, idea or data entry: a link when it has a web URL.
  function nameNode(name, url) {
    const href = webUrl(url);
    if (!href) return document.createTextNode(name);
    const a = el('a', 'credit-src');
    a.appendChild(el('span', 'credit-name', name));
    a.setAttribute('href', href);
    a.setAttribute('target', '_blank');
    a.setAttribute('rel', 'noopener');
    return a;
  }

  // `rest` closed with one full stop, or none when the name already ends one.
  function closed(name, rest) {
    const r = rest.replace(/[\s.]+$/, '');
    return r + (/\.$/.test(r || name) ? '' : '.');
  }

  function itemLi(before, name, url, rest) {
    const li = el('li');
    if (before) li.appendChild(document.createTextNode(before));
    li.appendChild(nameNode(name, url));
    if (rest) li.appendChild(document.createTextNode(rest));
    return li;
  }

  function sourceLi(s) {
    const name = textOf(s.name) || 'An unnamed source';
    let rest = '';
    if (textOf(s.pin)) rest += ', ' + textOf(s.pin);
    if (textOf(s.licence)) rest += ', ' + textOf(s.licence);
    if (trimEnd(s.what)) rest += ': ' + trimEnd(s.what);
    if (textOf(s.credit)) rest += '. Credit: ' + textOf(s.credit);
    const people = strings(s.people);
    if (people.length) rest += ' (' + people.join(', ') + ')';
    return itemLi('', name, s.url, closed(name, rest));
  }

  function ideaLi(i, before) {
    const name = textOf(i.name) || 'An unnamed source';
    let rest = '';
    if (textOf(i.credit) && textOf(i.credit) !== name) rest += ' (' + textOf(i.credit) + ')';
    if (trimEnd(i.what)) rest += ': ' + trimEnd(i.what);
    return itemLi(before || '', name, i.url, closed(name, rest));
  }

  function dataLi(d) {
    const name = textOf(d.name) || 'An unnamed source';
    let rest = '';
    if (textOf(d.credit)) rest += ', ' + textOf(d.credit);
    if (trimEnd(d.terms)) rest += '. Terms: ' + trimEnd(d.terms);
    rest = closed(name, rest);
    if (trimEnd(d.cite)) rest += ' Cite: ' + trimEnd(d.cite) + '.';
    return itemLi('', name, d.url, rest);
  }

  const EARLIER_WORDS = {
    'in-house': 'made by the Baranzini Lab',
    'ideas-derived': 'written by the Baranzini Lab, with ideas from other work',
    'adapted': 'adapted from outside work',
    'third-party': 'outside work packaged for Biorouter'
  };
  function earlierLi(x) {
    if (x.kind === 'idea') return ideaLi(x, 'Ideas from ');
    const word = EARLIER_WORDS[x.origin] || 'recorded without an origin';
    let text = 'Version ' + (textOf(x.version) || 'unknown') + ': ' + word;
    if (textOf(x.licence)) text += ' (' + textOf(x.licence) + ')';
    return el('li', null, text + '.');
  }

  // Count destinations before folding so one page shared across the two parts
  // stays a single link. Keep the original source names in their own sentences.
  function creditDestinations(items) {
    const destinations = new Map();
    for (const li of items) {
      const link = li.querySelector('a.credit-src');
      if (!link) continue;
      const href = link.getAttribute('href');
      if (!destinations.has(href)) destinations.set(href, []);
      destinations.get(href).push(link);
    }
    const shared = [];
    for (const [href, links] of destinations) {
      if (links.length === 1) {
        if (baamTables) links[0].appendChild(baamTables.arrow(!baamTables.isThisSite(links[0])));
        continue;
      }
      const url = new URL(href);
      const label = (url.hostname.replace(/^www\./, '') + url.pathname).replace(/\/$/, '');
      const page = webLink(label, href);
      page.classList.add('credit-shared-link');
      const p = el('p', 'fine credit-shared', 'One page covers all ' + links.length + '. ');
      p.appendChild(page);
      shared.push(p);
      for (const link of links) link.replaceWith(link.firstElementChild);
    }
    return shared;
  }

  // A list that shows its first few items and folds the rest into "Show all N".
  function foldedList(items, noun) {
    const shared = creditDestinations(items);
    const frag = document.createDocumentFragment();
    const ul = el('ul', 'credit-list');
    items.slice(0, CREDITS_SHOWN).forEach(li => ul.appendChild(li));
    frag.appendChild(ul);
    if (items.length > CREDITS_SHOWN) {
      const more = el('details', 'credit-more');
      more.appendChild(el('summary', null, 'Show all ' + items.length + ' ' + noun));
      const rest = el('ul', 'credit-list');
      items.slice(CREDITS_SHOWN).forEach(li => rest.appendChild(li));
      more.appendChild(rest);
      frag.appendChild(more);
    }
    frag.append(...shared);
    return frag;
  }

  function collapsed(label, items) {
    const more = el('details', 'credit-more');
    more.appendChild(el('summary', null, label + ' (' + items.length + ')'));
    const ul = el('ul', 'credit-list');
    items.forEach(li => ul.appendChild(li));
    more.append(ul, ...creditDestinations(items));
    return more;
  }

  function webLink(label, url) {
    const href = webUrl(url);
    if (!href) return null;
    const a = el('a', 'text-link', label);
    a.setAttribute('href', href);
    a.setAttribute('target', '_blank');
    a.setAttribute('rel', 'noopener');
    baamTables?.link(a);
    return a;
  }

  function licenceLink(value) {
    const href = webUrl(value);
    if (!href) return null;
    const url = new URL(href);
    const file = url.pathname.split('/').pop();
    const kind = /^NOTICE/i.test(file) ? 'Licence notice' : /^LICEN[CS]E/i.test(file) ? 'Licence text' : 'Licence';
    return webLink(/(^|\.)github\.com$/.test(url.hostname) ? kind + ' on GitHub' : kind, href);
  }

  function curatorText() {
    if (CREDITS && textOf(CREDITS.curated_by)) return textOf(CREDITS.curated_by);
    const shelf = document.querySelector('.shelf-curator');
    return shelf ? textOf(shelf.textContent) : '';
  }

  function fillEntry(dd, entry) {
    const origin = entry.origin;
    const sources = records(entry.sources);
    const ideas = records(entry.ideas);
    if (textOf(entry.summary)) dd.appendChild(el('p', 'credit-summary', textOf(entry.summary)));
    // The main list is what the origin rests on: the copied or packaged
    // sources, or for an ideas-derived item its ideas. The other list follows
    // under its own label.
    const ownWork = origin === 'in-house' || origin === 'ideas-derived';
    const main = origin === 'ideas-derived' ? ideas : origin === 'in-house' ? [] : sources;
    if (main.length) {
      dd.appendChild(foldedList(main.map(origin === 'ideas-derived' ? (i => ideaLi(i)) : sourceLi), origin === 'ideas-derived' ? 'ideas' : 'sources'));
    }
    if (ownWork && sources.length) {
      dd.appendChild(el('p', 'fine credit-k', 'Builds on'));
      dd.appendChild(foldedList(sources.map(sourceLi), 'sources'));
    } else if (!ownWork && ideas.length) {
      dd.appendChild(el('p', 'fine credit-k', 'Ideas from'));
      dd.appendChild(foldedList(ideas.map(i => ideaLi(i)), 'ideas'));
    }
    const written = strings(entry.written_for_biorouter);
    if (written.length) dd.appendChild(el('p', 'fine credit-written', 'Written for Biorouter: ' + written.join(', ') + '.'));
    const data = records(entry.data_and_services);
    if (data.length) dd.appendChild(collapsed('Data and services', data.map(dataLi)));
    const earlier = records(entry.earlier);
    if (earlier.length) dd.appendChild(collapsed('Earlier versions', earlier.map(earlierLi)));
    const people = records(entry.people)
      .filter(p => textOf(p.name))
      .map(p => textOf(p.name) + (textOf(p.affiliation) ? ', ' + textOf(p.affiliation) : '') + (textOf(p.role) ? ' (' + textOf(p.role) + ')' : ''));
    if (people.length) dd.appendChild(el('p', 'fine credit-people', closed('', 'People: ' + people.join('; '))));
    const curator = curatorText();
    if (curator) dd.appendChild(el('p', 'fine credit-curator', curator));
    const links = [licenceLink(entry.licence_files), webLink('Full record', entry.record)].filter(Boolean);
    if (links.length) {
      const p = el('p', 'credit-links');
      links.forEach(a => p.appendChild(a));
      dd.appendChild(p);
    }
  }

  // Before credits.json arrives, or when it cannot be read: the card's own
  // line and the curator line.
  function fillFallback(dd, card) {
    const line = card.querySelector(':scope > .item-credit');
    if (line && textOf(line.textContent)) dd.appendChild(el('p', null, textOf(line.textContent)));
    const curator = curatorText();
    if (curator) dd.appendChild(el('p', 'fine credit-curator', curator));
  }

  /* The panel's "Provenance and credits" row, built from DOM nodes only. */
  function creditsRowNode(kind, id, card) {
    const dd = el('dd');
    const entry = creditEntry(kind, id);
    if (entry) fillEntry(dd, entry);
    else fillFallback(dd, card);
    if (!dd.firstChild) return null;
    const rowNode = el('div', 'detail-row');
    rowNode.setAttribute('data-row', 'credits');
    rowNode.appendChild(el('dt', null, CREDITS_LABEL));
    rowNode.appendChild(dd);
    baamTables?.links(rowNode);
    return rowNode;
  }

  /* The credits row in `panel`, before its Install row (or last), written
     afresh when the panel already has one. Extension and skill rows only. */
  function insertCreditsRow(card, panel) {
    const kind = card.classList.contains('skill-card') ? 'skills' : card.classList.contains('ext-card') ? 'extensions' : null;
    const list = panel && panel.querySelector('.detail-list');
    if (!kind || !list) return;
    const node = creditsRowNode(kind, kind === 'skills' ? skillIdOf(card) : extIdOf(card), card);
    const old = list.querySelector(':scope > .detail-row[data-row="credits"]');
    if (old) {
      if (node) old.replaceWith(node);
      else old.remove();
      return;
    }
    if (!node) return;
    list.insertBefore(node, list.querySelector(':scope > .detail-row[data-row="install"]'));
  }

  function refreshCreditRows() {
    document.querySelectorAll('.ext-card > .row-detail, .skill-card > .row-detail').forEach(panel => {
      insertCreditsRow(panel.parentElement, panel);
    });
  }

  /* ── Counts driven from actual rendered cards ──────────────── */
  function setText(id, txt) { const el = document.getElementById(id); if (el) el.textContent = txt; }
  // A shelf's quiet count note, hidden while it has nothing to say.
  function setCount(id, txt) {
    const el = document.getElementById(id);
    if (!el) return;
    el.textContent = txt;
    if (el.parentElement) el.parentElement.hidden = !txt;
  }
  function updateCounts() {
    const extTotal = document.querySelectorAll('#ext-featured .ext-card, #ext-primary .ext-card, #ext-adapters .ext-card').length
      || document.querySelectorAll('#extensions-grid .ext-card').length;
    const core = document.querySelectorAll('#core-skill-grid .skill-card').length;
    const dev = document.querySelectorAll('#dev-skill-grid .skill-card').length;
    const bio = document.querySelectorAll('#bio-skill-grid .skill-card');
    const inside = [...bio].reduce((count, card) => count + Number(card.dataset.packSize || 1), 0);
    const skillTotal = [...document.querySelectorAll('#skills-section .skill-card')].filter(c => !featuredRows.has(c)).length;
    const wfTotal = document.querySelectorAll('#workflows-section .wf-card').length;
    setText('tab-count-extensions', extTotal);
    setText('tab-count-skills', skillTotal);
    setText('tab-count-workflows', wfTotal);
    setText('count-core', core + ' skills');
    setText('count-dev', dev + ' skills');
    setText('count-bio', bio.length + (bio.length === 1 ? ' download, ' : ' downloads, ') + inside + (inside === 1 ? ' skill inside' : ' skills inside'));
    document.querySelector('#count-bio + .sub-note').hidden = true;
  }

  /* ── Init ──────────────────────────────────────────────────── */
  (function init() {
    // Started first, so they are in flight beside registry.json.
    creditsReady = loadCredits();
    iconsReady = loadIcons();
    initSkills();
    // The static tiles' own colours, before icons.json answers.
    paintTiles(document);
    document.querySelectorAll('.show-more-btn, .show-all-btn').forEach(btn => baamTables?.more(btn));
    document.querySelectorAll('.sub-link, .no-results a, .wf-card .detail-links a').forEach(a => baamTables?.link(a));
    initRows(document.getElementById('main'));
    document.addEventListener('click', onRowClick);
    document.querySelector('.contrib a[href="#extensions-section"]').addEventListener('click', e => {
      // Reveal the target before the browser tries to scroll to its fragment.
      if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) setShelf('extensions', false);
    });
    document.querySelectorAll('.baam-tab').forEach(t => t.addEventListener('click', () => setShelf(t.dataset.shelf, true)));
    // Arrow keys move between the shelf tabs, as a tablist should.
    const tablist = document.querySelector('.baam-tabs');
    if (tablist) tablist.addEventListener('keydown', e => {
      const tabs = [...tablist.querySelectorAll('.baam-tab')];
      const i = tabs.indexOf(document.activeElement);
      if (i === -1) return;
      let next = -1;
      if (e.key === 'ArrowRight') next = (i + 1) % tabs.length;
      else if (e.key === 'ArrowLeft') next = (i - 1 + tabs.length) % tabs.length;
      else if (e.key === 'Home') next = 0;
      else if (e.key === 'End') next = tabs.length - 1;
      if (next === -1) return;
      e.preventDefault();
      tabs[next].focus();
      setShelf(tabs[next].dataset.shelf, true);
    });
    const tgl = document.getElementById('ext-adapters-toggle');
    if (tgl) tgl.addEventListener('click', () => { adaptersManualOpen = !adaptersManualOpen; applyAdapterVisibility(false); trimTagRows(); clampAll(); });
    window.addEventListener('hashchange', () => { const s = shelfFromHash(); if (s) setShelf(s, false); });
    window.addEventListener('resize', trimTagRows);
    let clampFrame = 0;
    window.addEventListener('resize', () => {
      cancelAnimationFrame(clampFrame);
      clampFrame = requestAnimationFrame(clampAll);
    });
    updateCounts();
    setShelf(shelfFromHash() || 'extensions', false);
    document.fonts?.ready.then(() => {
      document.querySelectorAll(CLAMP_SEL).forEach(p => { delete p._clampKey; });
      trimTagRows();
      clampAll();
    });
    loadRegistryExtensions();
  })();
