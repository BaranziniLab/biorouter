/* Hero artifact: one interface, every model.
   The person opens the composer's model chip, picks a model, types and sends.
   A coral pulse carries the turn from the composer through Biorouter to the
   chosen row of the app's provider catalogue, and the reply streams back into
   the chat. Three turns in ONE chat, each on a model the person picked:
   Public (Claude Code), Institutional (Versa API Azure), Local (Llama Server).
   Public comes first because a chat that has run a turn on a private model
   stays private: in the third turn the picker shows Claude Code as
   unavailable, as the app's model picker does. The loop then starts a new chat
   (the transcript clears and the composer asks its open question again)
   before any public turn runs.
   Groups, names and tiers follow crates/biorouter/src/providers/factory.rs,
   providerOrdering.ts and SwitchModelModal.tsx. */
(function () {
  'use strict';
  if (!window.BR || !BR.art) return;

  var NS = 'http://www.w3.org/2000/svg';
  var UP = '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>';
  var PLUS = '<path d="M5 12h14"/><path d="M12 5v14"/>';
  var FOLDER = '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>';
  var MIC = '<path d="M12 19v3"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><rect x="9" y="2" width="6" height="13" rx="3"/>';
  function svgIcon(body, cls) {
    return '<svg' + (cls ? ' class="' + cls + '"' : '') + ' viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">' + body + '</svg>';
  }
  var BTN = 32, CARD_PAD = 8, ROW_GAP = 4, FIELD_PAD_L = 4, FOOT_H = 24;
  var CARD_CHROME = 2 + 2 * CARD_PAD + 3 * BTN + 3 * ROW_GAP; // border, padding, +, mic, Send
  var CARD_ONE = 2 + 2 * CARD_PAD + BTN;                       // the card with one line of text
  // The open model menu: its bottom 4px above the card's top edge (the card it opens over
  // is the empty one, one line tall).
  var MENU_GAP = 4;

  /* The catalogue, in the app's order. 28 providers ship (23 built in plus 5
     bundled declarative ones); nine are named here, so 19 more are Public.
     "Your subscription" shortens the app's "AI agents · your subscription",
     which does not fit a half column. In the narrow layout "UCSF" moves
     beside its group (`aside`, so its sublabel is wide only) and the two
     Public sublabels stay, one above each line of rows. */
  var GROUPS = [
    { key: 'local', label: 'Local', cols: [
      { rows: [
        { id: 'llama', name: 'Llama Server', note: 'Gemma, Qwen', lock: true },
        { id: 'ollama', name: 'Ollama', lock: true }
      ] }
    ] },
    { key: 'inst', label: 'Institutional', aside: 'UCSF', cols: [
      { sub: 'UCSF', wideOnly: true, rows: [
        { id: 'azure', name: 'Versa API Azure', lock: true },
        { id: 'bedrock', name: 'Versa API Bedrock', lock: true }
      ] }
    ] },
    { key: 'public', label: 'Public', cols: [
      { sub: 'Your subscription', rows: [
        { id: 'claude', name: 'Claude Code' },
        { id: 'codex', name: 'Codex' }
      ] },
      { sub: 'API providers', rows: [
        { name: 'Anthropic' },
        { name: 'OpenAI' },
        { name: 'Google Gemini' },
        { name: '+ 19 more', more: true }
      ] }
    ] }
  ];

  var TURNS = [
    { model: 'Claude Code', lock: false, row: 'claude',
      prompt: 'Summarize these 40 abstracts',
      reply: 'Three themes recur: treatment response, imaging markers and disability.' },
    { model: 'Versa API Azure', lock: true, row: 'azure',
      prompt: 'Find relapses in these notes',
      reply: 'Two admissions for relapse. Each was treated with steroids and improved.' },
    { model: 'Llama Server', lock: true, row: 'llama',
      prompt: 'Draft a methods section',
      reply: 'We enrolled 212 participants at two sites and drew blood at baseline.' }
  ];
  // The chip's menu: the models this chat uses, in the catalogue's order.
  var PICK = [
    { row: 'llama', name: 'Llama Server', lock: true },
    { row: 'azure', name: 'Versa API Azure', lock: true },
    { row: 'claude', name: 'Claude Code' }
  ];
  var ORDER = PICK.map(function (p) { return p.row; });
  // A new chat opens on the default model. It has no tier until a turn runs,
  // so the person may move it to a public model before the first message.
  var NEW_CHAT = { model: 'Llama Server', lock: true, row: 'llama' };
  var STILL = 1; // the reduced-motion picture: the institutional turn, one public turn above it

  function el(tag, cls, html) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (html != null) e.innerHTML = html;
    return e;
  }
  function clamp(v, a, b) { return Math.max(a, Math.min(b, v)); }
  function easeInOut(p) { return 0.5 - 0.5 * Math.cos(Math.PI * p); }
  function easeOut(p) { return 1 - Math.pow(1 - p, 3); }
  // A turn is private once any earlier turn in the chat ran on a private model.
  function chatIsPrivate(ti) { for (var i = 0; i < ti; i++) if (TURNS[i].lock) return true; return false; }

  // The bare BR master shares its proportions with the rail mark.
  var MARK = '<svg class="hub-logo" viewBox="0 0 512 512" aria-hidden="true">' +
    '<path fill="var(--mark-b)" transform="matrix(0.34976646 0 0 -0.34976646 23.0786 323.1714)" d="M223.9993896484375 -5.5999755859375V125.1993408203125H393.59991455078125Q438.20013427734375 125.1993408203125 460.7002868652344 148.69949340820312Q483.200439453125 172.19964599609375 483.200439453125 215.39984130859375Q483.200439453125 258.800048828125 460.80029296875 281.7001953125Q438.400146484375 304.600341796875 393.59991455078125 304.600341796875H223.9993896484375V405.3997802734375H385.99981689453125Q461.5997314453125 405.3997802734375 521.0996398925781 387.1997985839844Q580.5995483398438 368.99981689453125 614.6994934082031 327.4998474121094Q648.7994384765625 285.9998779296875 648.7994384765625 216.39990234375V202.39990234375Q648.7994384765625 136.7999267578125 618.7994995117188 90.29995727539062Q588.799560546875 43.79998779296875 530.1996459960938 19.100006103515625Q471.5997314453125 -5.5999755859375 385.99981689453125 -5.5999755859375ZM80.400390625 -5.5999755859375V735.5999755859375H243.9993896484375V-5.5999755859375ZM223.9993896484375 330.6002197265625V431.399658203125H366.59991455078125Q411.8001708984375 431.399658203125 432.50030517578125 454.49981689453125Q453.200439453125 477.5999755859375 453.200439453125 517.6001586914062Q453.200439453125 558.600341796875 432.50030517578125 581.7005004882812Q411.8001708984375 604.8006591796875 366.59991455078125 604.8006591796875H223.9993896484375V735.5999755859375H356.7998046875Q483.19970703125 735.5999755859375 550.9995727539062 682.7000122070312Q618.7994384765625 629.800048828125 618.7994384765625 531.60009765625V516.8001098632812Q618.7994384765625 448.20013427734375 584.3995056152344 407.10015869140625Q549.9995727539062 366.00018310546875 490.899658203125 348.3002014160156Q431.79974365234375 330.6002197265625 356.7998046875 330.6002197265625Z"/>' +
    '<path fill="var(--mark-r)" transform="matrix(0.27474534 0 0 -0.27474534 260.7854 325.1301)" d="M74 0V736H260V0ZM514 0 309 310H511L728 0ZM213 224V367H388Q421 367 445.0 380.0Q469 393 482.5 417.0Q496 441 496 473Q496 506 482.5 530.0Q469 554 445.0 567.0Q421 580 388 580H213V736H377Q472 736 541.0 707.5Q610 679 647.0 623.5Q684 568 684 486V470Q684 388 646.5 333.5Q609 279 540.5 251.5Q472 224 377 224Z"/>' +
    '<rect x="51.2" y="376.979" width="214.362" height="58.897" fill="var(--mark-b)"/>' +
    '<rect x="265.562" y="376.979" width="195.238" height="58.897" fill="var(--mark-r)"/>' +
    '</svg>';

  BR.art('hub', function (root, opts) {
    var reduced = !!(opts && opts.reduced);

    /* ── Build ─────────────────────────────────────────────────── */
    var hub = el('div', 'hub');
    hub.setAttribute('aria-hidden', 'true');

    var svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('class', 'hub-lines');
    function mkPath(cls) { var p = document.createElementNS(NS, 'path'); if (cls) p.setAttribute('class', cls); svg.appendChild(p); return p; }
    var linkPath = mkPath();
    var spokePaths = GROUPS.map(function () { return mkPath(); });
    var trunkPath = mkPath();
    var stubPaths = GROUPS.map(function () { return mkPath(); });
    var spinePaths = GROUPS.map(function () { return mkPath(); });
    var routePath = mkPath('hub-route');
    var pulsePath = mkPath('hub-pulse');
    hub.appendChild(svg);

    // The chat: a transcript that scrolls, and the composer card.
    var log = el('div', 'hub-log');
    var stack = el('div', 'hub-stack');
    log.appendChild(stack);
    // The card: one row, + then the text then the mic then Send. The text grows upward and
    // the controls keep to its last line.
    var card = el('div', 'hub-card');
    var controls = el('div', 'hub-controls');
    var field = el('div', 'hub-field');
    // The placeholder follows composer/copy.ts: the open question in an empty
    // chat, "Ask a follow-up" once it has messages.
    var PH_EMPTY = 'Ask Biorouter anything…', PH_FOLLOW = 'Ask a follow-up';
    var ph = el('span', 'hub-ph', PH_EMPTY);
    var text = el('span', 'hub-text');
    var typed = el('span', 'hub-typed');
    var caret = el('span', 'hub-caret');
    text.appendChild(typed); text.appendChild(caret);
    field.appendChild(ph); field.appendChild(text);
    var send = el('span', 'hub-btn hub-send', svgIcon(UP));

    // The chip's menu, opening above the chip as the app's does.
    var pick = el('div', 'hub-pick');
    var prows = {};
    PICK.forEach(function (p) {
      var r = el('div', 'hub-prow');
      r.appendChild(el('span', 'label', p.name));
      if (p.lock) r.appendChild(el('span', 'hub-lock'));
      else r.appendChild(el('span', 'note', 'Unavailable'));
      pick.appendChild(r);
      prows[p.row] = r;
    });

    controls.appendChild(el('span', 'hub-btn hub-plus', svgIcon(PLUS)));
    controls.appendChild(field);
    controls.appendChild(el('span', 'hub-btn hub-mic', svgIcon(MIC)));
    controls.appendChild(send);
    card.appendChild(controls);

    // The footer line under the card: the working folder on the left, the model chip (with
    // its padlock) on the right. A turn's route leaves the card at the row's height.
    var foot = el('div', 'hub-foot');
    var folder = el('span', 'hub-item hub-folder', svgIcon(FOLDER, 'hub-fi') + '<span>Desktop</span>');
    var chip = el('span', 'hub-item hub-chip');
    var chipModel = el('span', 'model');
    var chipName = el('span', 'name');
    var chipLock = el('span', 'hub-lock');
    chipModel.appendChild(chipName); chipModel.appendChild(chipLock);
    chip.appendChild(chipModel);
    foot.appendChild(folder); foot.appendChild(chip);

    var mark = el('div', 'hub-mark', MARK);

    var cat = el('div', 'hub-cat');
    var rows = {}, groupEls = [], dotEls = [];
    GROUPS.forEach(function (g) {
      var ge = el('div', 'hub-group' + (g.cols.length > 1 ? ' two' : ''));
      var gh = el('div', 'hub-gh');
      var dot = el('i', 'dot ' + g.key);
      gh.appendChild(dot);
      gh.appendChild(el('span', null, g.label));
      if (g.aside) gh.appendChild(el('span', 'aside', g.aside));
      ge.appendChild(gh);
      var cols = el('div', 'hub-cols');
      g.cols.forEach(function (c) {
        var ce = el('div', 'hub-col');
        if (c.sub) ce.appendChild(el('div', 'hub-sl' + (c.wideOnly ? ' wo' : ''), c.sub));
        var items = el('div', 'hub-items');
        c.rows.forEach(function (r) {
          var re = el('div', 'hub-row' + (r.more ? ' more' : ''));
          re.appendChild(el('span', 'label', r.name));
          if (r.note) re.appendChild(el('span', 'note', r.note));
          if (r.lock) re.appendChild(el('span', 'hub-lock'));
          items.appendChild(re);
          if (r.id) rows[r.id] = re;
        });
        ce.appendChild(items);
        cols.appendChild(ce);
      });
      ge.appendChild(cols);
      cat.appendChild(ge);
      groupEls.push(ge); dotEls.push(dot);
    });

    var measure = el('div', 'hub-measure');
    var probe = el('span', 'hub-probe');
    measure.appendChild(probe);

    hub.appendChild(log); hub.appendChild(card); hub.appendChild(pick); hub.appendChild(foot);
    hub.appendChild(mark); hub.appendChild(cat); hub.appendChild(measure);
    root.appendChild(hub);

    function makeTurn(t, shown) {
      var turn = el('div', 'hub-turn');
      turn.appendChild(el('div', 'hub-user', t.prompt));
      var p = el('p', 'hub-reply');
      t.reply.split(' ').forEach(function (w, i, a) {
        var s = el('span', 'w' + (shown ? ' on' : ''), w);
        p.appendChild(s);
        if (i < a.length - 1) p.appendChild(document.createTextNode(' '));
      });
      turn.appendChild(p);
      return turn;
    }

    /* ── Layout ───────────────────────────────────────────────── */
    var geo = null;
    function box(e) {
      var r = e.getBoundingClientRect(), R = root.getBoundingClientRect();
      return { x: r.left - R.left - root.clientLeft, y: r.top - R.top - root.clientTop, w: r.width, h: r.height };
    }
    function place(e, x, y, w, h) {
      e.style.left = Math.round(x) + 'px'; e.style.top = Math.round(y) + 'px';
      if (w != null) e.style.width = Math.round(w) + 'px';
      if (h != null) e.style.height = Math.round(h) + 'px';
    }
    function f(n) { return Math.round(n * 10) / 10; }
    // The card is anchored by its bottom edge (it grows upward while a long prompt types);
    // the footer line sits under it. Reads the layout's chatX, chatW, cardY and cardH.
    var chatX = 0, chatW = 0, cardY = 0, cardH = 0;
    function placeCard() {
      var h = root.clientHeight;
      place(card, chatX, cardY, chatW);
      card.style.top = 'auto';
      card.style.bottom = Math.round(h - cardY - cardH) + 'px';
      place(foot, chatX, cardY + cardH, chatW, FOOT_H);
    }
    function textW(s, size) { probe.style.fontSize = size + 'px'; probe.textContent = s; return probe.getBoundingClientRect().width; }

    // A message leaves the view whole: a bubble or a reply whose top has
    // passed the transcript's top edge fades out as one block, so no half
    // paragraph is ever left at the top. `dy` is how far the stack still sits
    // below its resting place while a scroll runs; units are judged where
    // they will come to rest, so they fade before the scroll moves them.
    // Returns how many units newly left, so the scroll can wait for them.
    function clipLog(dy) {
      var L = log.getBoundingClientRect(), R = root.getBoundingClientRect();
      var edge = Math.max(L.top - 1, R.top + 2);
      var units = stack.querySelectorAll('.hub-user, .hub-reply');
      var left = 0;
      for (var i = 0; i < units.length; i++) {
        var r = units[i].getBoundingClientRect();
        var gone = r.top - (dy || 0) < edge;
        if (gone && !units[i].classList.contains('gone')) left++;
        units[i].classList.toggle('gone', gone);
      }
      return left;
    }

    function layout() {
      var w = root.clientWidth, h = root.clientHeight;
      if (!w || !h) return;
      // Side by side needs room for the composer, the mark, the catalogue and
      // the connectors between them; below that everything stacks.
      var narrow = w < 670 || (w < 760 && h > w * 0.7);
      hub.classList.toggle('narrow', narrow);
      hub.classList.remove('tight');
      hub.style.setProperty('--hub-row', (narrow ? 24 : h >= 440 ? 28 : h >= 390 ? 26 : 24) + 'px');
      hub.style.setProperty('--hub-gap', (narrow ? 10 : h >= 440 ? 20 : h >= 390 ? 14 : 10) + 'px');

      var pad, markS, markX, markY, catX, catW, G, tm;
      var longest = 0;
      TURNS.forEach(function (t) { longest = Math.max(longest, textW(t.prompt, 14)); });

      // Reserve enough room for the longest prompt before the conversation starts.
      function linesFor(cw) {
        var fw = cw - CARD_CHROME - FIELD_PAD_L;
        if (longest + 3 <= fw) return 1;
        probe.style.whiteSpace = 'normal'; probe.style.width = fw + 'px'; probe.style.lineHeight = '20px';
        var n = 1;
        TURNS.forEach(function (t) { probe.textContent = t.prompt; n = Math.max(n, Math.round(probe.getBoundingClientRect().height / 20)); });
        probe.style.whiteSpace = ''; probe.style.width = ''; probe.style.lineHeight = '';
        return n;
      }
      // The card's tallest state: the room the layout keeps for it. The card itself is
      // anchored by its bottom edge and grows upward with what is typed, as the app's does.
      function sizeCard(width) {
        return 2 + 2 * CARD_PAD + Math.max(BTN, linesFor(width) * 20 + 12);
      }
      // The composer's row: its centre in the card, from the card's bottom edge.
      var rowUp = 1 + CARD_PAD + BTN / 2;
      // The chip's widest state (the loop changes its model).
      function chipMaxW() {
        var name = chipName.textContent, hidden = chipLock.hidden, mx = 0;
        TURNS.concat([NEW_CHAT]).forEach(function (t) {
          chipName.textContent = t.model; chipLock.hidden = !t.lock;
          mx = Math.max(mx, chip.getBoundingClientRect().width);
        });
        chipName.textContent = name; chipLock.hidden = hidden;
        return Math.ceil(mx);
      }
      // Heights at this width: the tallest turn (`one`), and the tallest turn
      // together with the whole reply before it (`two`), so the chat can show
      // the previous answer above the current exchange when there is room.
      function turnMetrics(width) {
        var th = [], rh = [];
        TURNS.forEach(function (t) {
          var tt = makeTurn(t, true);
          tt.style.width = width + 'px';
          measure.appendChild(tt);
          th.push(tt.getBoundingClientRect().height);
          rh.push(tt.querySelector('.hub-reply').getBoundingClientRect().height);
          measure.removeChild(tt);
        });
        var one = 0, two = 0;
        for (var i = 0; i < th.length; i++) {
          one = Math.max(one, th[i]);
          if (i) two = Math.max(two, th[i] + 14 + rh[i - 1]);
        }
        return { one: Math.ceil(one), two: Math.ceil(two) };
      }
      // The menu is as wide as its widest state (Claude Code unavailable).
      var wasOff = prows.claude.classList.contains('off');
      pick.style.width = '';
      prows.claude.classList.add('off');
      var pb = pick.getBoundingClientRect();
      prows.claude.classList.toggle('off', wasOff);
      var pickW = Math.ceil(pb.width), pickH = Math.ceil(pb.height);
      function placePick() {
        // Right edge on the chip's (the footer holds it at the card's right, whatever the
        // model's name), bottom 4px above the card's top edge. The menu opens while the
        // field is empty, so over the one-line card.
        var kb = box(chip);
        var px = Math.max(chatX + 6, kb.x + kb.w - pickW), pw = pickW;
        place(pick, px, cardY + cardH - CARD_ONE - MENU_GAP - pickH, pw);
      }
      // The transcript ends far enough above the card that the open menu
      // keeps a clear 14px from the last line of the chat.
      function gapFor(ch) { return Math.max(14, pickH + MENU_GAP + CARD_ONE + 14 - ch); }
      // The transcript's box runs on down to just above the card, and the
      // gap below its last line is padding, so a message that was just sent
      // rises out of the composer instead of being cut by an unseen edge.
      var EDGE = 8;
      function setTail(G) { hub.style.setProperty('--hub-tail', Math.max(0, Math.round(G) - EDGE) + 'px'); }

      if (!narrow) {
        pad = clamp(Math.round(w * 0.04), 24, 44);
        markS = w >= 900 ? 72 : w >= 700 ? 64 : 56;
        catW = clamp(Math.round(w * 0.3), 262, 316);
        chatW = clamp(Math.round(w * 0.31), 228, 300);
        // widen the composer to hold a prompt on one line when there is room,
        // letting the catalogue give up to 22px for it
        var oneLine = Math.ceil(longest) + 3 + FIELD_PAD_L + CARD_CHROME;
        if (oneLine > chatW) {
          var room = w - 2 * pad - markS - 80;
          var give = clamp(oneLine - (room - catW), 0, 22);
          catW -= give;
          chatW = Math.min(330, Math.max(chatW, Math.min(oneLine, room - catW)));
        }
        var rem = w - 2 * pad - catW - chatW - markS;
        chatX = pad;
        markX = pad + chatW + rem * 0.42;
        catX = w - pad - catW;
        cardH = sizeCard(chatW);
        G = gapFor(cardH);
        tm = turnMetrics(chatW);
        // The composer sits a little below the middle; it moves lower, as far
        // as the chip allows, when that lets the whole previous reply show.
        var half = cardH / 2;
        var cy = Math.round(h * 0.52);
        var cyMax = Math.round(h - pad - FOOT_H - half);
        var cyTwo = Math.round(pad + tm.two + 4 + G + half);
        var cyOne = Math.round(pad + tm.one + 14 + G + half);
        cy = Math.min(Math.max(cy, cyTwo <= cyMax ? cyTwo : cyOne), cyMax);
        cardY = cy - half;
        placeCard();
        setTail(G);
        place(log, chatX, pad, chatW, cardY - EDGE - pad);
        hub.style.setProperty('--hub-fade', '26px');
        // The mark sits level with the composer's row, so the route leaves the
        // card where Send is.
        markY = cardY + cardH - rowUp - markS / 2;
        place(mark, markX, markY, markS, markS);
        cat.style.width = catW + 'px';
        var catH = cat.getBoundingClientRect().height;
        place(cat, catX, Math.max(12, (h - catH) / 2));
      } else {
        pad = w < 320 ? 14 : 18;
        // one centred column; on a wide phone frame it stops at a readable width
        chatW = Math.min(w - 2 * pad, 440);
        chatX = (w - chatW) / 2;
        cardH = sizeCard(chatW);
        G = gapFor(cardH);
        tm = turnMetrics(chatW);
        // the catalogue shares the composer's left edge: its dots sit under
        // the chip's name, and the trunk runs in the gutter left of them
        catX = chatX + 8;
        catW = chatW - 8;
        cat.style.width = catW + 'px';
        var catH2, g1, g2, padB, L;
        var fixed = function () { return pad + G + cardH + FOOT_H + g1 + markS + g2 + catH2 + padB; };
        // The transcript holds the current exchange below its top fade, or
        // also the reply before it when there is room. Small frames tighten
        // the rows and gaps, step by step, before anything is cut.
        var needOne = tm.one + 14, needTwo = tm.two + 4;
        var steps = [
          { tight: false, row: 24, gap: 10, markS: 48, g1: 12, g2: 26, padB: 18 },
          { tight: false, row: 24, gap: 10, markS: 48, g1: 8, g2: 20, padB: 14 },
          { tight: true, row: 22, gap: 6, markS: 44, g1: 10, g2: 22, padB: 16 },
          { tight: true, row: 22, gap: 6, markS: 40, g1: 6, g2: 16, padB: 12 }
        ];
        var Ls = steps.map(function (s) {
          hub.classList.toggle('tight', s.tight);
          hub.style.setProperty('--hub-row', s.row + 'px');
          hub.style.setProperty('--hub-gap', s.gap + 'px');
          catH2 = cat.getBoundingClientRect().height;
          markS = s.markS; g1 = s.g1; g2 = s.g2; padB = s.padB;
          return { s: s, cat: catH2, L: h - fixed() };
        });
        // The previous reply is worth slimmer gaps, not slimmer rows.
        var pickStep = null;
        for (var si = 0; si < 2 && !pickStep; si++) if (Ls[si].L >= needTwo) pickStep = Ls[si];
        for (si = 0; si < Ls.length && !pickStep; si++) if (Ls[si].L >= needOne) pickStep = Ls[si];
        pickStep = pickStep || Ls[Ls.length - 1];
        var s = pickStep.s;
        hub.classList.toggle('tight', s.tight);
        hub.style.setProperty('--hub-row', s.row + 'px');
        hub.style.setProperty('--hub-gap', s.gap + 'px');
        catH2 = pickStep.cat; markS = s.markS; g1 = s.g1; g2 = s.g2; padB = s.padB;
        L = pickStep.L;
        var two = L >= needTwo;
        var need = two ? needTwo : Math.min(needOne, Math.max(tm.one, L));
        var extra = Math.max(0, L - need);
        var logH = need + extra * 0.45;
        g1 += extra * 0.2; g2 += extra * 0.25;
        // The top fade dims only history, never the current exchange.
        hub.style.setProperty('--hub-fade', (two ? 18 : clamp(Math.floor(logH - tm.one), 4, 18)) + 'px');
        setTail(G);
        place(log, chatX, pad, chatW, logH + G - EDGE);
        cardY = pad + logH + G;
        placeCard();
        // The composer's line runs down through the footer's gap: centred, unless the
        // folder or the widest chip would come within 8px of it.
        var fb = box(folder), cmw = chipMaxW();
        var gl = fb.x + fb.w + 8, gr = chatX + chatW - 3 - cmw - 8;
        markX = clamp(w / 2, gl, Math.max(gl, gr)) - markS / 2;
        markY = cardY + cardH + FOOT_H + g1;
        place(mark, markX, markY, markS, markS);
        place(cat, catX, markY + markS + g2);
      }
      placePick();

      // Connectors, measured from what was placed
      svg.setAttribute('width', w); svg.setAttribute('height', h);
      svg.setAttribute('viewBox', '0 0 ' + w + ' ' + h);
      var cb = box(card), mb = box(mark);
      var dots = dotEls.map(function (d) { var b = box(d); return { x: b.x + b.w / 2, y: b.y + b.h / 2 }; });
      function lastRowY(ge, allCols) {
        var scope = allCols ? ge : ge.querySelector('.hub-col');
        var y = 0;
        scope.querySelectorAll('.hub-row').forEach(function (r) { var b = box(r); y = Math.max(y, b.y + b.h / 2); });
        return y;
      }
      var link, spokes = ['', '', ''], stubs = ['', '', ''], spines = [], trunk = '', curve = '', tree = false, tx = 0, ym = 0;
      if (!narrow) {
        var x1 = cb.x + cb.w, x2 = mb.x;
        ym = mb.y + mb.h / 2;
        link = 'M' + f(x1) + ' ' + f(ym) + 'H' + f(x2);
        var sx = mb.x + mb.w;
        // With a wide span the groups fan out on curves. When the mark sits
        // close to the catalogue (tablet widths) the curves would climb on top
        // of each other, so the groups hang off one trunk instead.
        tree = dots[0].x - sx < 110;
        if (!tree) {
          dots.forEach(function (d, i) {
            var k = (d.x - sx) * 0.5;
            spokes[i] = 'M' + f(sx) + ' ' + f(ym) + 'C' + f(sx + k) + ' ' + f(ym) + ' ' + f(d.x - k) + ' ' + f(d.y) + ' ' + f(d.x) + ' ' + f(d.y);
            spines.push('M' + f(d.x) + ' ' + f(d.y) + 'V' + f(lastRowY(groupEls[i], false)));
          });
        } else {
          tx = dots[0].x - 16;
          spokes[0] = 'M' + f(sx) + ' ' + f(ym) + 'H' + f(tx);
          trunk = 'M' + f(tx) + ' ' + f(Math.min(dots[0].y, ym)) + 'V' + f(Math.max(dots[2].y, ym));
          dots.forEach(function (d, i) {
            stubs[i] = 'M' + f(tx) + ' ' + f(d.y) + 'H' + f(d.x - 3);
            spines.push('M' + f(d.x) + ' ' + f(d.y + 3) + 'V' + f(lastRowY(groupEls[i], false)));
          });
        }
      } else {
        // Each group hangs off its own short branch of a trunk in the gutter,
        // so a turn never runs past another group's rows on its way.
        var cx = mb.x + mb.w / 2;
        link = 'M' + f(cx) + ' ' + f(cb.y + cb.h) + 'V' + f(mb.y);
        var sy = mb.y + mb.h;
        tx = chatX + 2.5;
        var yT = dots[0].y - 12;
        var k2 = (yT - sy) * 0.6;
        curve = 'M' + f(cx) + ' ' + f(sy) + 'C' + f(cx) + ' ' + f(sy + k2) + ' ' + f(tx) + ' ' + f(yT - k2) + ' ' + f(tx) + ' ' + f(yT);
        spokes[0] = curve;
        trunk = 'M' + f(tx) + ' ' + f(yT) + 'V' + f(dots[2].y);
        dots.forEach(function (d, i) {
          stubs[i] = 'M' + f(tx) + ' ' + f(d.y) + 'H' + f(d.x - 3);
          spines.push('M' + f(d.x) + ' ' + f(d.y + 3) + 'V' + f(lastRowY(groupEls[i], true)));
        });
      }
      geo = { narrow: narrow, tree: tree, link: link, spokes: spokes, curve: curve, dots: dots, tx: tx, ym: ym, sx: mb.x + mb.w };
      linkPath.setAttribute('d', link);
      spokePaths.forEach(function (p, i) { p.setAttribute('d', spokes[i]); p.style.display = spokes[i] ? '' : 'none'; });
      trunkPath.setAttribute('d', trunk); trunkPath.style.display = trunk ? '' : 'none';
      stubPaths.forEach(function (p, i) { p.setAttribute('d', stubs[i]); p.style.display = stubs[i] ? '' : 'none'; });
      spinePaths.forEach(function (p, i) { p.setAttribute('d', spines[i] || ''); });
      if (current != null) routePath.setAttribute('d', route(current));
      clipLog(0);
    }

    // The path a turn takes: composer → mark → its group → the row. One
    // subpath, so the dash stays one segment; the stretch behind the plate is hidden.
    function route(ti) {
      var t = TURNS[ti];
      var row = rows[t.row];
      var gi = groupEls.indexOf(row.closest('.hub-group'));
      var rb = box(row), ry = rb.y + rb.h / 2;
      var d = geo.dots[gi];
      if (geo.narrow) {
        return geo.link + geo.curve.replace(/^M/, 'L') + 'V' + f(d.y) + 'H' + f(d.x) + 'V' + f(ry);
      }
      if (geo.tree) {
        return geo.link + 'L' + f(geo.sx) + ' ' + f(geo.ym) + 'H' + f(geo.tx) + 'V' + f(d.y) + 'H' + f(d.x) + 'V' + f(ry);
      }
      return geo.link + geo.spokes[gi].replace(/^M/, 'L') + 'V' + f(ry);
    }

    /* ── State helpers ────────────────────────────────────────── */
    var current = null;
    function setChip(t) {
      chipName.textContent = t.model;
      chipLock.hidden = !t.lock;
    }
    function setActive(id) {
      Object.keys(rows).forEach(function (k) { rows[k].classList.toggle('on', k === id); });
    }
    function still(ti) {
      current = ti;
      setChip(TURNS[ti]);
      stack.innerHTML = ''; stack.style.transform = '';
      for (var i = 0; i <= ti; i++) stack.appendChild(makeTurn(TURNS[i], true));
      ph.textContent = PH_FOLLOW;
      ph.classList.remove('off'); typed.textContent = ''; caret.classList.remove('on');
      send.classList.remove('armed');
      setActive(TURNS[ti].row);
      layout();
      // A frame with no size yet (a hidden tab or pane) has no geometry; the
      // first layout() that has one draws the route (current is set above).
      if (geo) routePath.setAttribute('d', route(ti));
      routePath.classList.add('on');
    }

    still(STILL);
    var ro = ('ResizeObserver' in window) ? new ResizeObserver(function () { layout(); }) : null;
    if (ro) ro.observe(root); else window.addEventListener('resize', layout);
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(layout);

    if (reduced) return { start: function () {}, stop: function () {} };

    /* ── Timeline ─────────────────────────────────────────────── */
    var alive = 0, timers = [], raf = 0;
    function wait(ms) {
      return new Promise(function (res) {
        var id = setTimeout(function () { timers.splice(timers.indexOf(id), 1); res(); }, ms);
        timers.push(id);
      });
    }
    function tween(ms, fn) {
      return new Promise(function (res) {
        var t0 = performance.now();
        function step(now) {
          var p = Math.min(1, (now - t0) / ms);
          fn(p);
          if (p < 1) raf = requestAnimationFrame(step); else res();
        }
        raf = requestAnimationFrame(step);
      });
    }
    function halt() {
      alive++;
      timers.forEach(clearTimeout); timers = [];
      cancelAnimationFrame(raf);
    }

    function runPulse(ti) {
      var d = route(ti);
      pulsePath.setAttribute('d', d);
      var total = pulsePath.getTotalLength();
      var seg = Math.min(40, total * 0.2);
      var dur = clamp(total * 2, 1000, 1200);
      return tween(dur, function (p) {
        // mostly even speed, softened at both ends
        var q = 0.45 * p + 0.55 * easeInOut(p);
        var s = q * (total + seg);
        var a = clamp(s - seg, 0, total), b = clamp(s, 0, total);
        var len = b - a;
        if (len < 0.5) { pulsePath.style.opacity = '0'; return; }
        pulsePath.style.opacity = '1';
        pulsePath.style.strokeDasharray = len + ' ' + (total * 2 + 10);
        pulsePath.style.strokeDashoffset = String(-a);
      }).then(function () { pulsePath.style.opacity = '0'; });
    }

    // The sent message joins the chat and everything above scrolls up. A
    // message that would pass the top edge fades out whole first (125 ms),
    // then the scroll runs, so nothing is still showing as it leaves.
    function addTurn(t) {
      var h0 = stack.offsetHeight;
      var nt = makeTurn(t, false);
      nt.classList.add('enter');
      stack.appendChild(nt);
      var d = stack.offsetHeight - h0;
      stack.style.transform = 'translateY(' + d + 'px)';
      var lead = clipLog(d) ? wait(125) : Promise.resolve();
      return { turn: nt, done: lead.then(function () {
        nt.classList.remove('enter');
        return tween(340, function (p) {
          stack.style.transform = p < 1 ? 'translateY(' + f(d * (1 - easeOut(p))) + 'px)' : '';
        });
      }) };
    }

    function swapChip(t) {
      if (chipName.textContent === t.model && chipLock.hidden === !t.lock) return Promise.resolve();
      chipModel.classList.add('out');
      return wait(150).then(function () {
        setChip(t);
        chipModel.classList.remove('out'); chipModel.classList.add('in');
        void chipModel.offsetWidth;
        chipModel.classList.remove('in');
      });
    }

    async function reset(my) {
      // A new chat: the whole transcript goes at once, the lit row goes quiet,
      // the chip shows the new chat's model, and the empty chat rests a beat
      // on its open question. A composer left mid-turn by stop() is put to rest.
      chipModel.classList.remove('out', 'in');
      ph.classList.remove('hide');
      pick.classList.remove('open');
      PICK.forEach(function (p) { prows[p.row].classList.remove('on'); });
      chip.classList.remove('tint');
      send.classList.remove('armed', 'press');
      caret.classList.remove('on');
      if (typed.textContent) typed.classList.add('off');
      pulsePath.style.opacity = '0';
      routePath.classList.remove('on');
      setActive(null);
      log.classList.add('leave');
      current = null;
      var swapping = swapChip(NEW_CHAT);
      await wait(320); if (my !== alive) return;
      await swapping; if (my !== alive) return;
      stack.innerHTML = ''; stack.style.transform = '';
      typed.textContent = ''; typed.classList.remove('off');
      ph.textContent = PH_EMPTY;
      ph.classList.remove('off');
      log.classList.remove('leave');
      await wait(400);
    }

    async function turn(ti, my) {
      var t = TURNS[ti];
      var priv = chatIsPrivate(ti);
      var from = ti ? TURNS[ti - 1].row : NEW_CHAT.row;
      var a = ORDER.indexOf(from), b = ORDER.indexOf(t.row), dir = b > a ? 1 : -1;

      // 1. The person opens the model chip. The menu opens on the chat's
      //    current model, and the highlight moves row by row to the one they
      //    pick. In a chat that is already private, the public model is
      //    shown as unavailable. The last turn's route and row go quiet.
      PICK.forEach(function (p) {
        prows[p.row].classList.toggle('off', priv && !p.lock);
        prows[p.row].classList.toggle('on', p.row === from);
      });
      routePath.classList.remove('on');
      setActive(null);
      chip.classList.add('tint');
      ph.classList.add('hide');
      await wait(100); if (my !== alive) return;
      pick.classList.add('open');
      // about 1.1 to 1.3 s open: a beat on the current model, a step per
      // row, then a hold on the choice before the menu closes
      await wait(175 + (Math.abs(b - a) > 1 ? 225 : 320)); if (my !== alive) return;
      for (var k = a; k !== b; k += dir) {
        prows[ORDER[k]].classList.remove('on');
        prows[ORDER[k + dir]].classList.add('on');
        await wait(k + dir === b ? 600 : 260); if (my !== alive) return;
      }
      current = ti;
      pick.classList.remove('open');
      chip.classList.remove('tint');
      swapChip(t);   // the chip takes the chosen model while the menu fades
      await wait(185); if (my !== alive) return;

      // 2. The prompt types; Send arms with the first character.
      ph.classList.add('off'); ph.classList.remove('hide');
      typed.classList.remove('off');
      caret.classList.add('on');
      for (var i = 1; i <= t.prompt.length; i++) {
        typed.textContent = t.prompt.slice(0, i);
        if (i === 1) send.classList.add('armed');
        await wait(15); if (my !== alive) return;
      }
      await wait(110); if (my !== alive) return;

      // 3. Send. The composer clears and the message joins the chat.
      send.classList.add('press');
      await wait(125); if (my !== alive) return;
      send.classList.remove('press', 'armed');
      caret.classList.remove('on');
      typed.classList.add('off');
      await wait(110); if (my !== alive) return;
      typed.textContent = ''; typed.classList.remove('off');
      var added = addTurn(t);
      // The placeholder returns at once: the transcript ends above the card,
      // so the arriving message never crosses it.
      ph.textContent = PH_FOLLOW;
      ph.classList.remove('off');
      await added.done; if (my !== alive) return;

      // 4. The pulse carries the turn through Biorouter to the chosen model.
      //    Its path stays lit, with the row, until the next choice.
      await runPulse(ti); if (my !== alive) return;
      routePath.setAttribute('d', route(ti));
      routePath.classList.add('on');
      setActive(t.row);
      await wait(120); if (my !== alive) return;

      // 5. The reply streams back.
      var ws = added.turn.querySelectorAll('.w');
      for (var j = 0; j < ws.length; j++) {
        ws[j].classList.add('on');
        await wait(32); if (my !== alive) return;
      }
      await wait(220);
    }

    async function loop(my) {
      while (my === alive) {
        await reset(my); if (my !== alive) return;
        for (var i = 0; i < TURNS.length; i++) {
          await turn(i, my); if (my !== alive) return;
        }
      }
    }

    hub.classList.add('live');
    return {
      start: function () { halt(); loop(alive); },
      stop: function () { halt(); pulsePath.style.opacity = '0'; }
    };
  });
})();
