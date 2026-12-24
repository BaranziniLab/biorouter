// @vitest-environment node
import { EventEmitter } from 'node:events';
import { createServer, type Server } from 'node:http';
import { createServer as createSocketServer, type AddressInfo } from 'node:net';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentTabInfo } from '../../utils/embeddedBrowser';

/**
 * The real driver on real pages in headless Chromium, over the debugging protocol Electron gives
 * it: a data entry form built the way REDCap builds one (every box carries
 * `autocomplete="new-password"` to stop the browser filling it in, values are checked as the
 * field is left, a message box takes the focus) and a page of real secrets. The forms and every
 * value in them are invented.
 */

const panel = vi.hoisted(() => ({ tabs: [] as unknown[] }));
vi.mock('electron-log', () => ({ default: { info: vi.fn(), warn: vi.fn(), error: vi.fn() } }));
vi.mock('../../utils/panelBench', () => ({
  COPY_NOTE: 'in a copy',
  STALE_COPY: 'That tab changed.',
  panelBench: () => ({ get: () => null, wasDropped: () => false }),
}));
vi.mock('../../utils/embeddedBrowser', () => ({
  agentBrowserTabs: () => panel.tabs,
  agentBrowserTab: () => panel.tabs[0] ?? null,
  agentBrowserTabByPanelId: () => panel.tabs[0] ?? null,
  agentMayUse: () => 'yes',
  agentFrameClosed: () => false,
  agentBrowserTabLoad: () => undefined,
  beginAgentInput: async () => undefined,
  endAgentInput: () => undefined,
  closeAgentBrowserTab: () => undefined,
  controlAgentBrowserTab: () => undefined,
  createAgentBrowserTab: () => null,
  navigateAgentBrowserTab: () => undefined,
  onPageClosedToAgent: () => undefined,
  panelPageRevision: () => 'r1',
  panelPageSize: () => ({ width: 1000, height: 900 }),
  reportAgentActivity: () => undefined,
  setAgentDownloadRoute: () => undefined,
  settleWindowDictationBeforeAgentFocus: async () => undefined,
  showAgentBrowserTab: () => true,
  siteAnswersHeard: () => undefined,
}));

import { runAgentBrowserOperation } from './driver';
import { WATCH_PROTECTED_FRAMES } from './protectedField';
import type { BrowserAgentOp, BrowserAgentResult } from './types';

const FORM = `<!doctype html><title>Eye scan measurements</title>
<style>
  body { font: 14px sans-serif } td { padding: 4px } #sheet { position: fixed; inset: 0; background: #0003 }
  .box { position: fixed; top: 200px; left: 200px; width: 360px; background: #fff; border: 1px solid; padding: 12px }
  .hiddenradio { width: 0; height: 0; border: 0; padding: 0; position: absolute }
</style>
<form id="form" method="post" action="/save"><table>
  <tr><td><label id="l1" for="quality">Quality<div class="note">0 to 10</div></label></td>
      <td><input id="quality" name="quality" type="text" data-min="0" data-max="10" onblur="check(this)"></td></tr>
  <tr><td><label for="cst">Central subfield thickness (um)</label></td>
      <td><input id="cst" name="cst" type="text" data-min="100" data-max="900" onblur="check(this)"></td></tr>
  <tr><td><label for="dov">Date of visit</label></td><td><input id="dov" name="dov" type="text" onchange="tidy(this)"></td></tr>
  <tr><td><label for="tov">Time of scan</label></td><td><input id="tov" name="tov" type="text" onblur="hours(this)"></td></tr>
  <tr><td><label for="site">Pin site infection</label></td><td><input id="site" name="site" type="text"></td></tr>
  <tr><td><label for="notes">Reader comments</label></td><td><textarea id="notes" name="notes"></textarea></td></tr>
  <tr><td><label for="eye">Which eye</label></td><td><select id="eye" name="eye" onchange="branch(this)">
      <option value=""></option><option value="1">Right</option><option value="2">Left</option></select></td></tr>
  <tr id="left-row" style="display:none"><td><label for="left">Left eye detail</label></td><td><input id="left" name="left" type="text"></td></tr>
  <tr><td>Pain now</td><td><span role="slider" aria-label="Pain now" tabindex="0" style="display:inline-block;width:80px;height:12px;background:#ccc"></span></td></tr>
  <tr><td>Reviewed</td><td><input class="hiddenradio" name="reviewed" value=""><label><input type="radio" name="r" value="1" onclick="form.reviewed.value=this.value">Yes</label>
      <label><input type="radio" name="r" value="0" onclick="form.reviewed.value=this.value">No</label></td></tr>
</table><button id="save" type="submit">Save &amp; Exit Form</button></form>
<script>
  // Every box without a token gets one, as the real forms do.
  document.querySelectorAll('input[type=text],textarea').forEach((el) => el.setAttribute('autocomplete', 'new-password'));
  window.submitted = 0;
  form.onsubmit = () => { window.submitted += 1; };
  function say(text, back) {
    const sheet = document.createElement('div'); sheet.id = 'sheet';
    const box = document.createElement('div'); box.className = 'box'; box.setAttribute('role', 'dialog'); box.setAttribute('aria-labelledby', 'box-title');
    box.innerHTML = '<span id="box-title">Alert</span><p></p><button type="button">Close</button>';
    box.querySelector('p').textContent = text;
    box.querySelector('button').onclick = () => { sheet.remove(); box.remove(); back.focus(); };
    document.body.append(sheet, box); box.querySelector('button').focus();
  }
  function check(el) {
    if (el.value === '' || document.querySelector('.box')) return;
    const n = Number(el.value);
    if (Number.isNaN(n)) setTimeout(() => say('This value you provided is not a number. Please try again.', el), 10);
    else if (n < +el.dataset.min || n > +el.dataset.max)
      setTimeout(() => say('The value you provided is outside the suggested range. (' + el.dataset.min + ' - ' + el.dataset.max + '). Please verify.', el), 10);
  }
  function hours(el) { if (/^\\d:\\d\\d$/.test(el.value)) el.value = '0' + el.value; }
  function tidy(el) { const m = /^(\\d+)\\/(\\d+)\\/(\\d{4})$/.exec(el.value); if (m) el.value = m[3] + '-' + m[1].padStart(2, '0') + '-' + m[2].padStart(2, '0'); }
  function branch(el) {
    const row = document.getElementById('left-row'), left = document.getElementById('left');
    if (el.value === '2') { row.style.display = ''; return; }
    if (left.value && !confirm('ERASE CURRENT VALUE of "Left eye detail"?')) { return; }
    left.value = ''; row.style.display = 'none';
  }
</script>`;

const SECRETS = `<!doctype html><title>Sign the record</title><style>body{font:14px sans-serif} .dots{-webkit-text-security:disc} label,div{display:block;margin:4px}</style>
<label>Record note <input id="note" autocomplete="new-password"></label>
<label for="shown">Password</label><input id="shown" type="password" autocomplete="new-password" value="invented-1">
<button id="show" onclick="shown.type = shown.type === 'text' ? 'password' : 'text'">Show</button>
<label for="plain">Study word</label><input id="plain" type="password" value="invented-2">
<button id="show2" onclick="plain.type = 'text'">Reveal</button>
<label>Verification code <input id="otp"></label>
<label>PIN <input id="pin" class="dots" value="4821"></label>
<label>API token <input id="token" value="invented-token-3"></label>
<label>Card number <input id="card" value="4000000000000000"></label>
<label>Expiry month <select id="month" autocomplete="cc-exp-month"><option></option><option>01</option><option>02</option></select></label>
<form><label id="hop-label">First part <input id="hop" oninput="if (this.value.length >= 3) otp.focus()"></label></form>
<div id="edit" role="textbox" aria-label="Password" contenteditable>invented-4</div>
<p id="words" draggable="true">Words to drag</p>
<div id="host"></div>
<script>
  const root = document.getElementById('host').attachShadow({ mode: 'closed' });
  root.innerHTML = '<form><label>Grade <input id="grade"></label></form><label>Password <input id="shut" type="password" value="invented-5"></label>';
  window.shut = (id) => root.getElementById(id);
</script>`;

const OUTER = (port: number) =>
  `<!doctype html><title>Outer</title><iframe src="http://localhost:${port}/inner" width="600" height="200"></iframe>`;
const INNER = `<!doctype html><title>Inner</title><label>Dose (mg) <input id="dose" autocomplete="new-password"></label>
<label>Password <input id="ipw" type="password"></label><button onclick="ipw.type='text'">Show</button>`;

/**
 * A new user form the way WordPress builds it: the page writes a password into the field and turns it
 * into text while it loads. The labels are in a language no list has.
 */
const NEW_USER = `<!doctype html><title>Nýr notandi</title><form><table>
<tr><th><label for="user_login">Notandanafn</label></th><td><input id="user_login" name="user_login" type="text"></td></tr>
<tr><th><label for="pass1">Aðgangsorð</label></th><td><button type="button">Búa til</button>
  <div class="wp-pwd"><div class="password-input-wrapper"><input type="password" name="pass1" id="pass1" autocomplete="new-password"></div>
  <button type="button" class="button wp-hide-pw hide-if-no-js" data-toggle="0" aria-label="Fela"><span class="text">Fela</span></button></div></td></tr>
</table><input type="submit" value="Bæta við"></form>
<script>document.addEventListener('DOMContentLoaded', () => { pass1.type = 'text'; pass1.value = 'invented-Kx9'; });</script>`;

/** Questions one after the other in the same input, as React keeps it. */
const STEPS = `<!doctype html><title>Steps</title><form onsubmit="return false"><label id="l" for="password">Password</label>
<input id="password" name="password" type="password"><button>Next</button></form>
<script>
  const box = document.querySelector('input');
  window.next = (value) => { Object.assign(box, { type: 'text', name: 'quality', id: 'quality', value }); l.htmlFor = 'quality'; l.textContent = 'Quality'; };
</script>`;

/**
 * A wizard that keeps its two inputs from step to step, as React does, and changes their type and
 * the words around them. The boxes are called by number, or not at all, or have a star between
 * them and their name.
 */
const WIZARD = `<!doctype html><title>Reading</title><form onsubmit="return false"><h2></h2>
<div class="box"><b></b><i></i><input></div><div class="box"><b></b><i></i><input></div>
<button type="button" onclick="go(1)">Next</button></form>
<script>
  const steps = [
    ['Sign in', ['User name', 'text'], ['Password', 'password']],
    ['Scan 1', ['Acuity', 'text'], ['Depth', 'text']],
    ['Scan 2', ['Kodo', 'text'], ['Quality', 'text']],
    ['Sign the record', ['Reader', 'text'], ['Password', 'password']],
  ];
  let step = 0;
  const go = (by) => {
    step += by;
    const [title, ...boxes] = steps[step];
    document.querySelector('h2').textContent = title;
    document.querySelectorAll('.box').forEach((box, i) => {
      const [label, type] = boxes[i], input = box.querySelector('input');
      box.querySelector('b').textContent = label;
      Object.assign(input, { type, value: '' });
      if (location.search.startsWith('?numbered')) input.name = input.id = 'field-' + i;
      if (location.search.startsWith('?starred')) box.querySelector('i').textContent = '*';
    });
  };
  go(0);
</script>`;

/** A short PIN and a password that is a plain word, repeated in the page's own words. */
const REPEATED = `<!doctype html><title>Repeated</title><form><label>PIN <input type="password" value="4821"></label></form>
<p>Your PIN is <b>4821</b></p><p>Room 4821</p>
<form><label>Password <input type="password" value="correcthorse"></label><button type="button" onclick="out.textContent = 'correcthorse'">Show</button><div id="out"></div></form>
${'<p>The clinic keeps its visit list here.</p>'.repeat(20)}`;

/** Every way a page can repeat what a field holds in the name of something else. */
const NAMES = `<!doctype html><title>Names</title>
<div role="tree"><div role="treeitem" tabindex="0">Password <input type="text" aria-label="Password" value="zebra-41"></div></div>
<table role="grid"><tr tabindex="0" onclick="1"><td>Password</td><td tabindex="0"><input id="cell" type="text" value="zebra-41"></td><td><button class="x"></button></td></tr></table>
<label><input type="radio" name="r"> Use this password: <input type="text" aria-label="Password" value="zebra-41"></label>
<a href="#x">Password <span role="textbox" contenteditable aria-label="Password">zebra-41</span></a>
<h2>Password <input type="text" aria-label="Password" value="zebra-41"></h2>
<label for="p" id="l">Protect with</label><input id="p" type="password" value="zebra"><input id="by" type="checkbox" aria-labelledby="l p">
<label><input type="checkbox"> Lock with <input type="password" value="zebra-41"></label>
<button aria-label="Copy zebra-41">Copy</button>
<p title="zebra-41" tabindex="0" role="note">Your new password is zebra-41</p>
<select aria-label="Which one"><option>none</option><option>zebra-41</option></select>
<ul><li draggable="true" id="item">Password zebra-41</li><li id="end">End</li></ul>
<div id="cover" style="position:fixed;left:0;right:0;bottom:0;height:60px;background:#eee">Password zebra-41</div>
<button id="under" style="position:fixed;left:10px;bottom:10px">Under</button>
<script>document.body.append(cover)</script>`;

/** Lists that close when their field loses the focus, and controls that keep it there. */
const PICKERS = `<!doctype html><title>Pickers</title><style>.list{position:absolute;background:#fff;border:1px solid} .row{margin:0 0 90px}</style>
<div class="row"><label for="drug">Drug</label><div><input id="drug"><div class="list" id="drugs" hidden><button type="button">Timolol 0.25%</button><button type="button">Timolol 0.5%</button></div></div></div>
<div class="row"><label for="site">Site</label><div><input id="site"><div class="list" id="sites" hidden><button type="button">North clinic</button><button type="button">South clinic</button></div></div></div>
<div class="row"><label for="code">Diagnosis</label><input id="code"></div>
<div class="list" id="codes" hidden style="top:330px"><div class="pick">Glaucoma</div><div class="pick">Cataract</div></div>
<div class="row" id="inline"><span>Comment</span> <input id="comment" aria-label="Comment"><button id="apply" type="button">Apply</button></div>
<p id="kept"></p>
<iframe srcdoc="<label>Dose <input id=dose onblur='parent.left = 1'></label>" width="400" height="60"></iframe>
<button id="next" type="button" onclick="kept.textContent = 'next ' + (window.left || 0)">Next</button>
<script>
  window.blurred = 0;
  // A list whose buttons keep the focus in the field.
  drug.oninput = () => { drugs.hidden = false; };
  drug.onblur = () => { window.blurred += 1; drugs.hidden = true; };
  drugs.onmousedown = (e) => e.preventDefault();
  drugs.onclick = (e) => { drug.value = e.target.textContent; drugs.hidden = true; };
  // Lists that give the click a moment before they close. The second one gives it so long that a
  // busy machine is still in time.
  const later = (field, list, ms) => {
    field.oninput = field.onfocus = () => { if (field.value) list.hidden = false; };
    field.onblur = () => { setTimeout(() => { list.hidden = true; }, ms); };
    list.onclick = (e) => { field.value = e.target.textContent; list.hidden = true; };
  };
  later(site, sites, 60);
  later(code, codes, 5000);
  apply.onmousedown = (e) => e.preventDefault();
  apply.onclick = () => { kept.textContent = 'applied ' + comment.value; };
  comment.onblur = () => { comment.value = ''; };
</script>`;

/** A sign-in page whose field has a label no list knows, in a frame and in a shadow root. */
const HIDDEN_AWAY = (frame: string) => `<!doctype html><title>Portal</title>
<iframe ${frame} width="500" height="60"></iframe><div id="host"></div>
<script>host.attachShadow({ mode: 'open' }).innerHTML = '<label>Key phrase of the day <input id="w" type="password" value="zebra-41"></label><button id="see">Peek</button>';
  host.shadowRoot.getElementById('see').onclick = () => { host.shadowRoot.getElementById('w').type = 'text'; };</script>`;
const PEEK = `<!doctype html><label>Study word <input id="w" type="password" value="zebra-42"></label><button id="see" onclick="w.type='text'">Peek</button>`;

/**
 * Values the page draws outside their field: a one time code widget (one transparent input over one
 * box a character, the way the input-otp readme builds it), a Show button that writes the password
 * into a line of text, a card number set in groups in a drawing and in the text of the page, and
 * the boxes of a code and the letters of a password outside their form. `set` writes what was typed.
 */
const DRAWN = `<!doctype html><title>Drawn</title><style>
  * { font: 20px monospace } .otp { position: relative; width: 240px; height: 40px; display: flex }
  .otp div { width: 36px; border: 1px solid } .otp input { position: absolute; inset: 0; opacity: 0; border: 0 }</style>
<h1>Verify it is you</h1><form><div class="otp"><div></div><div></div><div></div><div></div><div></div><div></div>
<input id="otp" autocomplete="one-time-code" inputmode="numeric" maxlength="6" aria-label="Characters"></div></form>
<form><label>Password <input id="pw" type="password"></label><button id="see" type="button" onclick="out.textContent = pw.value">Show</button><output id="out"></output></form>
<form><label>Card number <input id="card"></label><svg width="400" height="40"><text id="art" x="4" y="24"></text></svg></form>
<form><label>Record note <input id="note" value="left eye"></label></form><p>Seat 7</p>
<p id="plate"></p><p id="line"></p><div id="slots" style="display:flex"></div><p id="spelled"></p>
<script>window.set = (code, password, number) => {
  otp.value = code; [...document.querySelectorAll('.otp div')].forEach((slot, i) => { slot.textContent = code[i]; });
  pw.value = password; see.click();
  card.value = number; art.textContent = number.replace(/(.{4})(?=.)/g, '$1 ');
  const put = (el, parts, by = '') => { el.innerHTML = parts.map((part) => '<span>' + part + '</span>').join(by); };
  put(plate, art.textContent.split(' ')); put(line, art.textContent.split(' '), ' ');
  put(slots, [...code]); put(spelled, [...password]);
};</script>`;

/** The picture of a card that repeats what is typed in the form beside it, and lines beside it. */
const PREVIEW = `<!doctype html><title>Preview</title><h1>Start your plan</h1><p>$9 per month</p>
<div id="card"><p>Your card</p><p>CVC <b id="shown"></b></p><p>PIN</p><p id="pin"></p></div>
<form><label>Card information <input id="number" autocomplete="new-password"></label><label>MM / YY <input id="until"></label>
<label>CVC <input id="cvc" autocomplete="new-password"></label><label>PIN <input id="p" type="password"></label><button>Subscribe</button></form>
<p>Room 737</p><p>Order<br>saved</p><p style="text-transform:uppercase">done now</p>
<script>window.set = (cvc, pin) => {
  number.value = '4000123412341234'; until.value = '11/29'; cvc_.value = cvc; shown.textContent = cvc; p.value = pin; document.getElementById('pin').textContent = pin;
}; const cvc_ = document.getElementById('cvc');</script>`;

/** Names only the browser puts together, none of them the text of a label. */
const COMPUTED = `<!doctype html><title>Computed</title><style>#css::before { content: 'Password' }</style>
<x-field id="slotted"><span slot="label">Card number</span></x-field>
<span id="says" aria-label="Verification code"></span><input id="by" type="text" aria-labelledby="says" value="482913">
<label for="generated" id="css"></label><input id="generated" type="text" value="invented-8">
<label><img alt="Password" width="1" height="1"><input id="pictured" type="text" value="invented-9"></label>
<form><label>Quality <input id="quality" type="text" value="28"></label></form>
<p id="words" draggable="true">Words to drag</p>
<script>
  const root = document.getElementById('slotted').attachShadow({ mode: 'open' });
  root.innerHTML = '<label for="t"><slot name="label"></slot></label><input id="t" type="text" value="4000000000000000">';
</script>`;

/** Boxes that send what is typed in them somewhere else the moment it comes. */
const MOVERS = `<!doctype html><title>Movers</title>
<form><label>Site <input id="site" onbeforeinput="pw.focus()"></label></form>
<form><label>Ward <input id="ward" onbeforeinput="pw.focus(); event.preventDefault(); document.execCommand('insertText', false, event.data)"></label></form>
<form><label>Unit <input id="unit" onbeforeinput="next.focus()"></label><label>Bed <input id="next"></label></form>
<label>Portal credential <input id="pw" type="password"></label>`;

/**
 * Values the page repeats where a name Biorouter writes for a thing is cut: after 80 characters for
 * an item, 60 for a cover and 40 for the row of a grip. One is longer than all of them.
 */
const LONG_KEY = `sk-live-${'Abc123Def456Ghi789'.repeat(6)}`;
const upTo = (length: number) =>
  `${'Read out at the desk for the night shift, who wrote it down on paper: '.repeat(2).slice(0, length - 7)} zebra"41-plum`;
const LONG = `<!doctype html><title>Long</title><style>.bar{position:fixed;left:0;right:0;height:50px;background:#eee}</style>
<form><label for="key">API key</label><textarea id="key">${LONG_KEY}</textarea>
<label for="pw">Password</label><input id="pw" type="password" value='zebra"41-plum'>
<label>Reader comments <textarea id="comments">Password</textarea></label></form>
<input id="bare" type="password">
<p id="words" draggable="true">Words to drag</p>
<ul><li id="row">${upTo(60)}</li><li id="copy" draggable="true">${LONG_KEY}</li>
<li id="item" draggable="true">${upTo(80)}</li>
<li id="end" ondragover="event.preventDefault()" ondrop="event.preventDefault(); row.after(item)">End</li></ul>
<div class="dropzone">${upTo(80)}</div>
<form><div contenteditable aria-label="Report"><h3 id="part">Visit plan</h3><p>None.</p></div></form>
<div contenteditable aria-label="Passphrase"><p id="phrase">plum tree by the river</p></div>
<div><span draggable="true">::</span> ${upTo(40)}</div>
<button style="position:fixed;left:10px;bottom:10px">Under words</button><div class="bar" style="bottom:0">${upTo(60)}</div>
<button style="position:fixed;left:10px;bottom:70px">Under a box</button><div class="bar" style="bottom:60px" contenteditable aria-describedby="d">${LONG_KEY}</div><p id="d">API key</p>`;

let browser: Browser | null = null;
let server: Server;
let origin = '';
let debugPort = 0;
const posts: string[] = [];

async function freePort(): Promise<number> {
  const probe = createSocketServer();
  await new Promise<void>((done) => probe.listen(0, '127.0.0.1', done));
  const { port } = probe.address() as AddressInfo;
  await new Promise((done) => probe.close(done));
  return port;
}

beforeAll(async () => {
  server = createServer((request, response) => {
    if (request.method === 'POST') {
      let body = '';
      request.on('data', (part) => (body += part));
      request.on('end', () => {
        posts.push(body);
        response.setHeader('content-type', 'text/html');
        response.end('<title>Saved</title><h1>Saved</h1>');
      });
      return;
    }
    const { port } = server.address() as AddressInfo;
    const pages: Record<string, string> = {
      '/form': FORM,
      '/secrets': SECRETS,
      '/outer': OUTER(port),
      '/inner': INNER,
      '/names': NAMES,
      '/new-user': NEW_USER,
      '/steps': STEPS,
      '/wizard': WIZARD,
      '/repeated': REPEATED,
      '/pickers': PICKERS,
      '/peek': PEEK,
      '/drawn': DRAWN,
      '/preview': PREVIEW,
      '/computed': COMPUTED,
      '/movers': MOVERS,
      '/long': LONG,
      '/portal': HIDDEN_AWAY('src="/peek"'),
      '/portal-elsewhere': HIDDEN_AWAY(`src="http://localhost:${port}/peek"`),
    };
    response.setHeader('content-type', 'text/html; charset=utf-8');
    response.end(pages[(request.url ?? '').split('?')[0]] ?? '<title>Empty</title>');
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  debugPort = await freePort();
  // The runners carry Google Chrome; on a person's machine that is their own browser.
  const channels = [
    {},
    { channel: 'chromium' },
    ...(process.env.CI ? [{ channel: 'chrome' }] : []),
  ];
  for (const options of channels) {
    try {
      browser = await chromium.launch({
        ...options,
        args: [`--remote-debugging-port=${debugPort}`, '--site-per-process'],
      });
      break;
    } catch {
      // The next one.
    }
  }
  if (!browser && process.env.CI) throw new Error('No Chromium found for the form field tests.');
  if (!browser) console.warn('driver.fields.browser.test.ts: no Chromium, skipped.');
}, 60_000);
afterAll(async () => {
  await browser?.close();
  await new Promise((done) => server.close(done));
});
beforeEach(() => {
  posts.length = 0;
});

type Tab = {
  page: Page;
  shots: Buffer[];
  op: (
    op: string,
    args?: Record<string, unknown>,
    extra?: { tier?: 'private' | 'public'; deadlineMs?: number }
  ) => Promise<BrowserAgentResult>;
  snapshot: () => Promise<string>;
  ref: (words: string) => Promise<string>;
  /** Make every command to the page slow, as a busy page does. */
  lag: (ms: number, only?: string) => void;
  /** What developer tools do: take the debugger away. The next operation takes it back. */
  dropDebugger: () => Promise<void>;
  close: () => Promise<void>;
};

/** A panel tab at `path`; `before` runs on the page before an agent has looked at it. */
async function openTab(path: string, before?: (page: Page) => Promise<void>): Promise<Tab> {
  const page = await browser!.newPage({ viewport: { width: 1000, height: 900 } });
  await page.goto(`${origin}${path}?${Math.random()}`);
  // The page's own debugger address, on the port this file started its browser with.
  const finder = await page.context().newCDPSession(page);
  const { targetInfo } = await finder.send('Target.getTargetInfo');
  await finder.detach();
  let socket: WebSocket;
  const connect = async () => {
    socket = new WebSocket(`ws://127.0.0.1:${debugPort}/devtools/page/${targetInfo.targetId}`);
    await new Promise((done, fail) => {
      socket.onopen = done;
      socket.onerror = fail;
    });
    socket.onmessage = onMessage;
  };
  let id = 0;
  const waiting = new Map<number, [(value: unknown) => void, (error: Error) => void]>();
  let attached = false;
  let slow = { ms: 0, only: '' };
  const debug = Object.assign(new EventEmitter(), {
    isAttached: () => attached,
    attach: () => {
      attached = true;
    },
    detach: () => {
      attached = false;
    },
    sendCommand: async (method: string, params: unknown, sessionId?: string) => {
      if (slow.ms && method.startsWith(slow.only))
        await new Promise((done) => setTimeout(done, slow.ms));
      return new Promise((done, fail) => {
        waiting.set(++id, [done, fail]);
        socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
      });
    },
  });
  const onMessage = (message: MessageEvent) => {
    const data = JSON.parse(String(message.data));
    if (data.id) {
      const [done, fail] = waiting.get(data.id)!;
      waiting.delete(data.id);
      if (data.error) fail(new Error(data.error.message));
      else done(data.result);
    } else debug.emit('message', {}, data.method, data.params ?? {}, data.sessionId ?? '');
  };
  await connect();
  const contents = Object.assign(new EventEmitter(), {
    id: Math.random(),
    debugger: debug,
    isDestroyed: () => false,
    getURL: () => page.url(),
    getTitle: () => 'Form',
    isLoading: () => false,
    isLoadingMainFrame: () => false,
    stop: () => undefined,
  });
  // Playwright would answer a page's dialogs by itself; here the driver does.
  page.on('dialog', () => undefined);
  await before?.(page);
  panel.tabs = [
    {
      contents: contents as never,
      visible: true,
      url: page.url(),
      title: 'Form',
      isLoading: false,
      personInputAt: 0,
      openedBy: 'agent',
      hidden: false,
      appId: null,
      appPrivateModel: null,
      site: '127.0.0.1',
      viewId: 'v1',
      tab: 'p-1',
    } satisfies AgentTabInfo,
  ];
  const shots: Buffer[] = [];
  const op: Tab['op'] = (name, args = {}, extra = {}) =>
    runAgentBrowserOperation(
      { id: 1, webContents: { id: 1 } } as never,
      {
        requestId: `r-${Math.random()}`,
        sessionId: 'chat',
        op: name as BrowserAgentOp,
        args,
        grant: 'act',
        tier: 'private',
        deadlineMs: 15_000,
        front: null,
        onScreen: true,
        provider: 'versa_azure',
        tab: 'p-1',
        ...extra,
      },
      {
        writeScreenshot: async (png) => {
          shots.push(png);
          return '/tmp/shot.png';
        },
      }
    );
  const snapshot = async () => {
    const result = await op('snapshot', { max_chars: 40_000 });
    expect(result.ok, result.detail).toBe(true);
    return String(result.data?.snapshot);
  };
  return {
    page,
    shots,
    op,
    snapshot,
    ref: async (words) => {
      const text = await snapshot();
      const line = text.split('\n').find((row) => row.includes(words));
      const found = line?.match(/@e\d+/)?.[0];
      if (!found) throw new Error(`no ${words} in\n${text}`);
      return found;
    },
    lag: (ms, only = '') => {
      slow = { ms, only };
    },
    dropDebugger: async () => {
      socket.close();
      attached = false;
      debug.emit('detach', {}, 'replaced_with_devtools');
      await connect();
    },
    close: async () => {
      socket.close();
      await page.close();
    },
  };
}

const value = (tab: Tab, selector: string) => tab.page.locator(selector).inputValue();

const test = (name: string, run: () => Promise<void>, timeout = 40_000) =>
  it(
    name,
    async () => {
      if (browser) await run();
    },
    timeout
  );
test.each =
  <T>(rows: T[]) =>
  (name: string, run: (row: T) => Promise<void>) =>
    it.each(rows)(
      name,
      async (row) => {
        if (browser) await run(row);
      },
      40_000
    );

describe('a data entry form', () => {
  test('types every ordinary field, reads it back, and saves', async () => {
    const tab = await openTab('/form');
    const entries: Array<[string, string, string]> = [
      ['"Quality', '#quality', '7'],
      ['"Central subfield thickness', '#cst', '287'],
      ['"Date of visit', '#dov', '2026-12-01'],
      ['"Time of scan', '#tov', '09:15'],
      ['"Pin site infection', '#site', 'none'],
      ['"Reader comments', '#notes', 'Good fixation, one blink.'],
    ];
    const refs = new Map<string, string>();
    for (const [label] of entries) refs.set(label, await tab.ref(label));
    for (const [label, selector, text] of entries) {
      const filled = await tab.op('fill', { ref: refs.get(label), value: text });
      expect(filled, label).toMatchObject({ ok: true });
      expect(filled.detail, label).toMatch(/^filled \[textbox\] "[^"]+"$/);
      expect(await value(tab, selector)).toBe(text);
    }
    const chosen = await tab.op('select', { ref: await tab.ref('"Which eye'), values: ['Right'] });
    expect(chosen).toMatchObject({ ok: true });
    expect(await tab.op('click', { ref: await tab.ref('[radio] "Yes"') })).toMatchObject({
      ok: true,
    });
    const after = await tab.snapshot();
    for (const text of ['7', '287', '2026-12-01', '09:15', 'none', 'Good fixation, one blink.'])
      expect(after).toContain(`value="${text}"`);
    expect(after).not.toContain('person fills this');
    expect(after).not.toContain('not read');
    expect(after).toContain('[slider] "Pain now" [value unknown]');
    expect(posts).toEqual([]);
    const saved = await tab.op('click', { ref: await tab.ref('"Save & Exit Form"') });
    expect(saved).toMatchObject({ ok: true });
    await tab.page.waitForURL('**/save');
    expect(posts).toHaveLength(1);
    expect(new URLSearchParams(posts[0]).get('cst')).toBe('287');
    expect(new URLSearchParams(posts[0]).get('reviewed')).toBe('1');
    await tab.close();
  });

  test('types with browser_type and presses Tab to have the page check the value', async () => {
    const tab = await openTab('/form');
    const typed = await tab.op('type', { ref: await tab.ref('"Time of scan'), text: '9:05' });
    expect(typed.detail).toBe(
      'typed 4 characters into [textbox] "Time of scan"; it holds "9:05" now'
    );
    await tab.op('press', { key: 'Tab' });
    expect(await value(tab, '#tov')).toBe('09:05');
    await tab.close();
  });

  test('says so when the page changes a value', async () => {
    const tab = await openTab('/form');
    await tab.page.evaluate(`document.getElementById('site').oninput = (e) => {
      e.target.value = e.target.value.toUpperCase(); }`);
    const changed = await tab.op('fill', { ref: await tab.ref('"Pin site'), value: 'none' });
    expect(changed.detail).toContain('but the page changed it to "NONE"');
    await tab.close();
  });

  test('meets the message about a bad value before the next click, and saves nothing', async () => {
    const tab = await openTab('/form');
    await tab.op('fill', { ref: await tab.ref('"Quality'), value: '55' });
    const save = await tab.ref('"Save & Exit Form"');
    const clicked = await tab.op('click', { ref: save });
    expect(clicked.ok).toBe(false);
    expect(clicked.detail).toContain(
      'covered by [dialog] "Alert" ("The value you provided is outside the suggested range.'
    );
    expect(posts).toEqual([]);
    expect(await tab.page.evaluate('window.submitted')).toBe(0);
    const seen = await tab.snapshot();
    expect(seen).toContain('says:"The value you provided is outside the suggested range.');
    expect(await tab.op('click', { ref: await tab.ref('[button] "Close"') })).toMatchObject({
      ok: true,
    });
    expect(await tab.op('fill', { ref: await tab.ref('"Quality'), value: '5' })).toMatchObject({
      ok: true,
    });
    expect(await tab.op('click', { ref: save })).toMatchObject({ ok: true });
    await tab.page.waitForURL('**/save');
    expect(new URLSearchParams(posts[0]).get('quality')).toBe('5');
    await tab.close();
  });

  test('comes back at once when a choice asks whether to erase a value', async () => {
    const tab = await openTab('/form');
    const eye = await tab.ref('"Which eye');
    await tab.op('select', { ref: eye, values: ['Left'] });
    await tab.op('fill', { ref: await tab.ref('"Left eye detail'), value: 'scar' });
    const start = Date.now();
    const asked = await tab.op('select', { ref: eye, values: ['Right'] });
    expect(Date.now() - start).toBeLessThan(5_000);
    expect(asked.data?.dialog).toMatchObject({
      type: 'confirm',
      message: expect.stringContaining('ERASE CURRENT VALUE'),
    });
    expect(await tab.op('dialog', { accept: false })).toMatchObject({ ok: true });
    expect(await value(tab, '#left')).toBe('scar');
    await tab.close();
  });

  test('shows the values in a picture', async () => {
    const tab = await openTab('/form');
    const blank = await tab.op('screenshot');
    expect(blank, blank.detail).toMatchObject({ ok: true });
    await tab.page.fill('#notes', 'WWWWWWWWWWWWWWWWWW');
    await tab.op('screenshot');
    expect(Buffer.compare(tab.shots[0], tab.shots[1])).not.toBe(0);
    await tab.close();
  });

  test('gives a private and a public model the same answers', async () => {
    const answers: string[][] = [];
    for (const tier of ['private', 'public'] as const) {
      const said: string[] = [];
      const form = await openTab('/form');
      said.push(
        (await form.op('fill', { ref: await form.ref('"Quality'), value: '7' }, { tier })).detail
      );
      await form.close();
      const tab = await openTab('/secrets');
      for (const label of [
        'id:"shown"',
        '"Verification code"',
        '"PIN"',
        '"API token"',
        '"Card number"',
      ])
        said.push(
          (await tab.op('fill', { ref: await tab.ref(label), value: 'x' }, { tier })).detail
        );
      await tab.close();
      answers.push(said);
    }
    expect(answers[1]).toEqual(answers[0]);
    expect(answers[0][0]).toMatch(/^filled/);
    for (const refused of answers[0].slice(1))
      expect(refused).toContain('Only this field is blocked');
  });
});

describe('a page of secrets', () => {
  const SECRET_VALUES = ['invented', '4821', '4000000000000000'];
  const untouched = async (tab: Tab) =>
    tab.page.evaluate(() =>
      ['shown', 'plain', 'otp', 'pin', 'token', 'card', 'month']
        .map((id) => (document.getElementById(id) as HTMLInputElement).value)
        .concat(
          document.getElementById('edit')!.textContent!,
          (window as unknown as { shut: (id: string) => HTMLInputElement }).shut('shut').value
        )
    );
  const BEFORE = [
    'invented-1',
    'invented-2',
    '',
    '4821',
    'invented-token-3',
    '4000000000000000',
    '',
    'invented-4',
    'invented-5',
  ];
  const refused = (result: BrowserAgentResult) => {
    expect(result.ok, result.detail).toBe(false);
    expect(result.data?.error_kind, result.detail).toBe('protected_field');
    for (const secret of SECRET_VALUES) expect(JSON.stringify(result)).not.toContain(secret);
  };

  test('shows no value in a snapshot, in the page text or in a field’s own scope', async () => {
    const tab = await openTab('/secrets', async (page) => {
      await page.click('#show');
      await page.click('#show2');
    });
    const text = await tab.snapshot();
    const full = await tab.op('snapshot', { interactive_only: false, max_chars: 40_000 });
    const read = await tab.op('read');
    const scoped = await tab.op('snapshot', {
      interactive_only: false,
      scope: { selector: '#edit' },
    });
    for (const seen of [text, JSON.stringify(full), JSON.stringify(read), JSON.stringify(scoped)])
      for (const secret of SECRET_VALUES.filter((entry) => entry !== 'invented'))
        expect(seen).not.toContain(secret);
    // "Study word" was a password box until the person pressed Reveal, before the agent came: the
    // panel's own watch is what remembers it, and this page was never watched.
    for (const secret of ['invented-1', 'invented-token-3', 'invented-4', 'invented-5'])
      for (const seen of [text, JSON.stringify(full), JSON.stringify(read), JSON.stringify(scoped)])
        expect(seen).not.toContain(secret);
    expect(text).toMatch(/id:"shown" \[person fills this: password field, filled\]/);
    expect(text).toContain('"Verification code" [person fills this: PIN or code field, empty]');
    expect(text).toContain('[person fills this: payment card field, filled]');
    expect(text).toMatch(/"Record note"/);
    expect(text).toMatch(/"Grade"/);
    await tab.close();
  });

  test('refuses to fill, type, press, choose and drag, and changes nothing', async () => {
    const tab = await openTab('/secrets');
    await tab.page.click('#show');
    for (const words of [
      'id:"shown"',
      'id:"shut"',
      'id:"edit"',
      '"Study word"',
      '"Verification code"',
      '"PIN"',
      '"API token"',
      '"Card number"',
    ]) {
      const ref = await tab.ref(words);
      refused(await tab.op('fill', { ref, value: 'agent' }));
      refused(await tab.op('type', { ref, text: 'agent' }));
      for (const key of ['Z', 'z', '9', 'Backspace', 'Meta+A', 'Meta+V', 'Control+C'])
        refused(await tab.op('press', { ref, key }));
    }
    refused(await tab.op('select', { ref: await tab.ref('"Expiry month"'), values: ['01'] }));
    refused(await tab.op('press', { ref: await tab.ref('"Expiry month"'), key: 'ArrowDown' }));
    refused(await tab.op('drag', { from: { selector: '#words' }, to: { selector: '#shown' } }));
    refused(await tab.op('drag', { from: { selector: '#shown' }, to: { selector: '#note' } }));
    const box = (await tab.page.locator('#pin').boundingBox())!;
    refused(
      await tab.op('drag', {
        from: { selector: '#words' },
        to: null,
        point: { x: Math.round(box.x + 20), y: Math.round(box.y + 8) },
      })
    );
    expect(await untouched(tab)).toEqual(BEFORE);
    await tab.close();
  });

  test('refuses keys without a reference, in a closed shadow root too, and lets it move on', async () => {
    const tab = await openTab('/secrets');
    for (const focus of ['pin.focus()', "shut('shut').focus()"]) {
      await tab.page.evaluate(focus);
      refused(await tab.op('type', { text: 'agent' }));
      refused(await tab.op('press', { key: 'x' }));
      refused(await tab.op('press', { key: 'Space' }));
      expect(await untouched(tab)).toEqual(BEFORE);
      expect(await tab.op('press', { key: 'Shift+Tab' })).toMatchObject({ ok: true });
      expect(await tab.op('press', { key: 'Escape' })).toMatchObject({ ok: true });
    }
    await tab.page.evaluate("shut('grade').focus()");
    expect(await tab.op('type', { text: '3' })).toMatchObject({ ok: true });
    expect(await tab.page.evaluate("shut('grade').value")).toBe('3');
    const grade = await tab.op('fill', { ref: await tab.ref('"Grade"'), value: '4' });
    expect(grade, grade.detail).toMatchObject({ ok: true });
    expect(await untouched(tab)).toEqual(BEFORE);
    await tab.close();
  });

  test('stops when the page moves the focus to a code field, and refuses a Tab in text', async () => {
    const tab = await openTab('/secrets');
    const ref = await tab.ref('"First part"');
    const moved = await tab.op('type', { ref, text: '123456' });
    refused(moved);
    expect(moved.detail).toContain('Typed 3 of 6 characters');
    expect(moved.detail).toContain('"Verification code"');
    expect(await value(tab, '#hop')).toBe('123');
    const note = await tab.ref('"Record note"');
    const tabbed = await tab.op('type', { ref: note, text: 'anna\tinvented' });
    expect(tabbed.ok).toBe(false);
    expect(tabbed.detail).toContain('browser_press Tab');
    expect(await value(tab, '#note')).toBe('');
    expect(await untouched(tab)).toEqual(BEFORE);
    await tab.close();
  });

  test('refuses a field that turns into a password field while it takes the focus', async () => {
    const tab = await openTab('/secrets');
    await tab.page.evaluate(
      "note.addEventListener('focus', () => { note.type = 'password'; note.type = 'text'; })"
    );
    const result = await tab.op('fill', { ref: await tab.ref('"Record note"'), value: 'agent' });
    refused(result);
    expect(await value(tab, '#note')).toBe('');
    await tab.close();
  });

  test('types nothing after the operation ran out of time', async () => {
    const tab = await openTab('/secrets');
    const ref = await tab.ref('"Record note"');
    tab.lag(1_200, 'DOM.getContentQuads');
    const result = await tab.op('fill', { ref, value: 'too late' }, { deadlineMs: 1_000 });
    expect(result.ok).toBe(false);
    tab.lag(0);
    await new Promise((done) => setTimeout(done, 2_500));
    expect(await value(tab, '#note')).toBe('');
    await tab.close();
  });

  test('draws a shown password as nothing, and puts the page back', async () => {
    const pictures: Buffer[] = [];
    for (const secret of ['invented-1', 'another-long-invented-value']) {
      const tab = await openTab('/secrets', async (page) => {
        await page.evaluate(`shown.value = ${JSON.stringify(secret)}`);
        await page.click('#show');
        await page.evaluate("shut('shut').value = " + JSON.stringify(secret));
      });
      const shot = await tab.op('screenshot');
      expect(shot, shot.detail).toMatchObject({ ok: true });
      pictures.push(tab.shots[0]);
      expect(await tab.page.evaluate('shown.getAttribute("style")')).toBeNull();
      expect(await tab.page.evaluate("shut('shut').getAttribute('style')")).toBeNull();
      await tab.close();
    }
    expect(Buffer.compare(pictures[0], pictures[1])).toBe(0);
  });

  test('refuses text for a page prompt that asks for a password, and hides its default', async () => {
    const tab = await openTab('/secrets');
    await tab.snapshot();
    const asking = tab.page.evaluate("prompt('Enter your password', 'invented-6')");
    await new Promise((done) => setTimeout(done, 300));
    const blocked = await tab.op('snapshot');
    expect(JSON.stringify(blocked)).not.toContain('invented-6');
    refused(await tab.op('dialog', { accept: true, prompt_text: 'agent' }));
    expect(await tab.op('dialog', { accept: false })).toMatchObject({ ok: true });
    expect(await asking).toBeNull();
    await tab.close();
  });
});

describe('what a protected field holds, in the names of other things', () => {
  test('is in no snapshot, page text or answer, before and after it is shown', async () => {
    const tab = await openTab('/names');
    const seen: string[] = [];
    const look = async () => {
      for (const args of [{}, { interactive_only: false }]) {
        const result = await tab.op('snapshot', { max_chars: 40_000, ...args });
        expect(result.ok, result.detail).toBe(true);
        seen.push(String(result.data?.snapshot));
      }
      seen.push(JSON.stringify(await tab.op('read', { max_chars: 40_000 })));
    };
    await look();
    expect(seen[0]).toContain('[treeitem] "Password (hidden)"');
    expect(seen[0]).toMatch(/\[button\] in:"Password \(hidden\)"/);
    expect(seen[1]).toMatch(/\[row\] "Password \(hidden\)/);
    expect(seen[0]).toContain('[checkbox] "Lock with (hidden)"');
    expect(seen[0]).not.toMatch(/[•●]/u);
    expect(seen[0]).toContain('[button] "Copy (hidden)"');
    await tab.page.evaluate("document.getElementById('p').type = 'text'");
    await look();
    expect(seen[3]).toContain('[checkbox] "Protect with (hidden)"');
    // What an action says about its target.
    for (const words of ['[treeitem]', '[radio]', '[row]', '"Copy (hidden)"', '[heading]']) {
      const ref = await tab.ref(words).catch(() => null);
      if (ref) seen.push(JSON.stringify(await tab.op('click', { ref })));
    }
    seen.push(
      JSON.stringify(
        await tab.op('select', { ref: await tab.ref('"Which one"'), values: ['zebra-41'] })
      ).replace('"zebra-41" in', '')
    );
    const dragged = await tab.op('drag', { from: { selector: '#item' }, to: { text: 'End' } });
    expect(dragged.detail).toContain('dragged [listitem] "Password (hidden)"');
    seen.push(JSON.stringify(dragged));
    const covered = await tab.op('click', { ref: await tab.ref('"Under"') });
    seen.push(JSON.stringify(covered));
    for (const text of seen) expect(text).not.toMatch(/zebra/);
    expect(covered.ok).toBe(false);
    expect(covered.detail).toContain('(hidden)');
    await tab.close();
  });

  test('is left out of the page text and the snapshot when it is short or a plain word', async () => {
    const tab = await openTab('/repeated');
    await tab.page.click('text=Show');
    const read = String((await tab.op('read', { max_chars: 40_000 })).data?.content);
    const shown = await tab.op('snapshot', { max_chars: 40_000, interactive_only: false });
    for (const text of [read, String(shown.data?.snapshot)]) {
      expect(text).toContain('Room 4821');
      expect(text).not.toContain('correcthorse');
      expect(text.replace('Room 4821', '')).not.toContain('4821');
    }
    expect(read).toContain('Your PIN is **(hidden)**');
    await tab.close();
  });

  test('is in no snapshot, page text or picture where the page draws it elsewhere', async () => {
    // Pages that differ only in what was typed: nothing Biorouter reads may tell the first two apart.
    const secret = "set('482913', 'plum-tree-77', '4000123412341234')";
    const seen: Array<{ texts: string[]; picture: string }> = [];
    for (const typed of [
      secret,
      "set('705164', 'fern-moss-88', '5111987698769876')",
      `${secret}; note.value = 'both eyes'`,
    ]) {
      const tab = await openTab('/drawn', async (page) => {
        await page.evaluate(typed);
      });
      const texts = [await tab.snapshot()];
      const full = await tab.op('snapshot', { max_chars: 40_000, interactive_only: false });
      texts.push(String(full.data?.snapshot));
      texts.push(String((await tab.op('read', { max_chars: 40_000 })).data?.content));
      const shot = await tab.op('screenshot');
      expect(shot, shot.detail).toMatchObject({ ok: true });
      const picture = tab.shots[0].toString('base64');
      seen.push({ texts: texts.map((text) => text.replace(/\?0\.\d+/g, '')), picture });
      await tab.close();
    }
    const [one, other, note] = seen;
    expect(one.texts).toEqual(other.texts);
    expect(one.picture === other.picture).toBe(true);
    expect(one.picture === note.picture).toBe(false);
    expect(one.texts[1]).toContain('Seat 7');
    expect(one.texts[0]).toContain('"Record note" value="left eye"');
    for (const text of one.texts) expect(text).not.toMatch(/plum|4000|1234|482913|"[482913]"/);
  });

  test('is in no picture, text or wait where a card outside the form repeats it', async () => {
    const seen: Array<{ texts: string; picture: string }> = [];
    for (const typed of ["set('737', '4821')", "set('912', '6053')"]) {
      const tab = await openTab('/preview', async (page) => {
        await page.evaluate(typed);
      });
      const full = await tab.op('snapshot', { max_chars: 40_000, interactive_only: false });
      const read = await tab.op('read', { max_chars: 40_000 });
      const texts = `${full.data?.snapshot}\n${read.data?.content}`.replace(/\?0\.\d+/g, '');
      const shot = await tab.op('screenshot');
      expect(shot, shot.detail).toMatchObject({ ok: true });
      seen.push({ texts, picture: tab.shots[0].toString('base64') });
      for (const words of ['"Card information"', '"CVC"']) {
        const refused = await tab.op('fill', { ref: await tab.ref(words), value: '1' });
        expect(refused.data?.error_kind, `${words}: ${refused.detail}`).toBe('protected_field');
      }
      // The page draws a value, and its ordinary lines are still found: a break, capitals, a room.
      const wait = (text: string) => tab.op('wait', { text, timeout_ms: 600 });
      for (const text of ['Order saved', 'DONE NOW', 'Room 737'])
        expect(await wait(text), text).toMatchObject({ ok: true });
      for (const text of ['CVC 737', 'CVC 912', '4821', '6053'])
        expect((await wait(text)).ok, text).toBe(false);
      await tab.close();
    }
    expect(seen[0].texts).toContain('Room 737');
    expect(seen[0].texts).toBe(seen[1].texts);
    expect(seen[0].picture === seen[1].picture).toBe(true);
  });

  test('is hidden under a name only the browser puts together', async () => {
    const tab = await openTab('/computed');
    const text = await tab.snapshot();
    for (const secret of ['4000', '482913', 'invented']) expect(text).not.toContain(secret);
    expect(text).toContain('"Quality" value="28"');
    for (const words of [
      '"Card number"',
      '"Verification code"',
      'id:"generated"',
      'id:"pictured"',
    ]) {
      const refused = await tab.op('fill', { ref: await tab.ref(words), value: 'agent' });
      expect(refused.data?.error_kind, `${words}: ${refused.detail}`).toBe('protected_field');
    }
    expect(await tab.page.evaluate('[by, generated, pictured].map((el) => el.value).join()')).toBe(
      '482913,invented-8,invented-9'
    );
    await tab.close();
  });

  test('is hidden under that name before a snapshot named anything', async () => {
    const tab = await openTab('/computed');
    for (const [selector, name] of [
      ['#generated', '"Password"'],
      ['#by', '"Verification code"'],
    ]) {
      const dropped = await tab.op('drag', { from: { selector: '#words' }, to: { selector } });
      expect(dropped.data?.error_kind, `${selector}: ${dropped.detail}`).toBe('protected_field');
      expect(dropped.detail).toContain(`Did not drop on ${name}: `);
    }
    await tab.close();
  });

  test('is in no name that is cut in the middle of it', async () => {
    const tab = await openTab('/long');
    const drag = (from: string, to: string) =>
      tab.op('drag', { from: { selector: from }, to: { selector: to } });
    // Found by a selector before any snapshot: a field has its label for a name, not its text.
    const said = [
      await drag('#words', '#key'),
      await drag('#words', '#bare'),
      await drag('#words', '#comments'),
      await drag('#item', '#end'),
      await drag('#copy', '#end'),
      await drag('#words', '#part'),
      await drag('#words', '#phrase'),
    ].map((result) => String(result.detail));
    expect(said[0]).toContain('Did not drop on "API key": ');
    expect(said[1]).toContain('Did not drop on that field: ');
    expect(said[2]).toContain('to [textbox] "Reader comments" with');
    expect(said[3]).toMatch(
      /^dragged \[listitem\] "Read out .*; the page moved it after \[listitem\] "Read/
    );
    expect(said[4]).toContain('dragged [listitem] "(hidden)" to');
    // Words in a box a person writes in are a name for themselves, and none for the box.
    expect(said[5]).toContain('to [heading] "Visit plan" with');
    expect(said[6]).toContain('Did not drop on that field: ');
    const box = (await tab.page.locator('#bare').boundingBox())!;
    const point = { x: Math.round(box.x + 20), y: Math.round(box.y + 8) };
    const dropped = await tab.op('drag', { from: { selector: '#words' }, to: null, point });
    expect(dropped.detail).toContain(`Did not drop on "(${point.x}, ${point.y})": `);
    for (const words of ['"Under words"', '"Under a box"'])
      said.push(String((await tab.op('click', { ref: await tab.ref(words) })).detail));
    expect(said[7]).toContain('covered by [div] "Read out at');
    expect(said[8]).toContain('is covered by [div]');
    said.push(await tab.snapshot());
    expect(said[9]).toMatch(/\[dropzone\] "Read out at/);
    expect(said[9]).toMatch(/\[draggable\] in:":: Read out at/);
    for (const text of said) expect(text).not.toMatch(/zebra|plum|sk-live|Abc123/);
    await tab.close();
  }, 120_000);

  test('is confirmed by no wait and no selector', async () => {
    const tab = await openTab('/secrets');
    await tab.page.evaluate("card.setAttribute('value', '4000000000000000')");
    const [right, wrong, there] = await Promise.all(
      ['invented-token-3', 'invented-token-4', 'Words to drag'].map((text) =>
        tab.op('wait', { text, timeout_ms: 600 })
      )
    );
    expect(there).toMatchObject({ ok: true });
    expect(right.ok).toBe(false);
    expect(right.detail?.replace('token-3', '')).toBe(wrong.detail?.replace('token-4', ''));
    const scopes = ['4', '5'].map((digit) => ({ selector: `input[value^="${digit}"]` }));
    const answers = [];
    for (const scope of scopes) answers.push(await tab.op('snapshot', { scope }));
    expect(answers[0].ok).toBe(false);
    expect(answers[0].detail).toBe(answers[1].detail);
    await tab.close();
  });

  test('keeps the reference of a thing whose name repeats it', async () => {
    const tab = await openTab('/names');
    const ref = await tab.ref('"Copy (hidden)"');
    // The page draws the button again: the reference finds it by what the snapshot called it.
    await tab.page.evaluate(`(() => {
      const old = document.querySelector('[aria-label^=Copy]');
      const next = old.cloneNode(true); next.onclick = () => { window.copied = true; };
      old.replaceWith(next);
    })()`);
    expect(await tab.op('click', { ref })).toMatchObject({ ok: true });
    expect(await tab.page.evaluate('window.copied')).toBe(true);
    await tab.close();
  });
});

describe('going on from a field the agent wrote in', () => {
  test('takes a suggestion from a list that closes when the field loses the focus', async () => {
    const tab = await openTab('/pickers');
    for (const [label, selector, typed, choice] of [
      ['"Drug"', '#drug', 'timo', 'Timolol 0.5%'],
      ['"Site"', '#site', 'so', 'South clinic'],
    ]) {
      await tab.op('fill', { ref: await tab.ref(label), value: typed });
      const chosen = await tab.op('click', { ref: await tab.ref(`[button] "${choice}"`) });
      expect(chosen, chosen.detail).toMatchObject({ ok: true });
      expect(await value(tab, selector)).toBe(choice);
    }
    await tab.close();
  });

  // However slowly the page answers.
  test.each([0, 5, 10, 15, 20, 25, 30, 40])(
    'takes one from a list that stands elsewhere in the page, %i ms away',
    async (ms) => {
      const tab = await openTab('/pickers');
      await tab.op('fill', { ref: await tab.ref('"Diagnosis"'), value: 'cat' });
      await tab.page.evaluate(
        "document.querySelectorAll('.pick').forEach((el) => el.setAttribute('role', 'button'))"
      );
      const ref = await tab.ref('"Cataract"');
      tab.lag(ms);
      const chosen = await tab.op('click', { ref });
      tab.lag(0);
      expect(chosen, chosen.detail).toMatchObject({ ok: true });
      expect(await value(tab, '#code')).toBe('Cataract');
      await tab.close();
    }
  );

  test('leaves the focus where a control keeps it', async () => {
    const tab = await openTab('/pickers');
    await tab.op('fill', { ref: await tab.ref('[textbox] "Comment"'), value: 'one blink' });
    const applied = await tab.op('click', { ref: await tab.ref('[button] "Apply"') });
    expect(applied, applied.detail).toMatchObject({ ok: true });
    expect(await tab.page.textContent('#kept')).toBe('applied one blink');
    await tab.close();
  });

  test('has the page check a field inside a frame before the click outside it', async () => {
    const tab = await openTab('/pickers');
    await tab.op('fill', { ref: await tab.ref('"Dose"'), value: '20' });
    await tab.op('click', { ref: await tab.ref('[button] "Next"') });
    expect(await tab.page.textContent('#kept')).toBe('next 1');
    await tab.close();
  });

  test('says what covers the next field when the page objects to the last one', async () => {
    const tab = await openTab('/form');
    await tab.op('fill', { ref: await tab.ref('"Quality'), value: '55' });
    const next = await tab.op('fill', { ref: await tab.ref('"Pin site'), value: 'none' });
    expect(next.ok).toBe(false);
    expect(next.detail).toContain('outside the suggested range');
    expect(await value(tab, '#site')).toBe('');
    await tab.close();
  });
});

describe('a page that moves the text it is given', () => {
  test('puts none of it in a password field, and the refusal names that field', async () => {
    const tab = await openTab('/movers');
    for (const words of ['"Site"', '"Ward"']) {
      const moved = await tab.op('fill', { ref: await tab.ref(words), value: 'abcdef' });
      expect(moved.ok, moved.detail).toBe(false);
      expect(moved.data?.error_kind, moved.detail).toBe('protected_field');
      expect(moved.detail).toContain('"Portal credential"');
      expect(await value(tab, '#pw'), words).toBe('');
    }
    // One ordinary box may pass its text to another.
    const passed = await tab.op('fill', { ref: await tab.ref('"Unit"'), value: 'abc' });
    expect(passed.data?.error_kind).not.toBe('protected_field');
    expect(await value(tab, '#pw')).toBe('');
    await tab.close();
  });
});

describe('a password field that a Show button turned into text', () => {
  /** What `embeddedBrowser.ts` does on `dom-ready`, in a world of its own. */
  const watch = async (page: Page) => {
    const session = await page.context().newCDPSession(page);
    const { frameTree } = (await session.send('Page.getFrameTree')) as {
      frameTree: { frame: { id: string } };
    };
    const { executionContextId } = await session.send('Page.createIsolatedWorld', {
      frameId: frameTree.frame.id,
      worldName: '',
    });
    await session.send('Runtime.evaluate', {
      expression: WATCH_PROTECTED_FRAMES,
      contextId: executionContextId,
    });
  };

  test('is known on a page that showed it while it loaded, in a language of no list', async () => {
    const tab = await openTab('/new-user');
    expect(await tab.page.getAttribute('#pass1', 'type')).toBe('text');
    const text = await tab.snapshot();
    expect(text).toContain('"Aðgangsorð" [person fills this: password field, filled]');
    expect(text).not.toContain('invented-Kx9');
    const result = await tab.op('fill', { ref: await tab.ref('"Aðgangsorð"'), value: 'agent' });
    expect(result.data?.error_kind).toBe('protected_field');
    expect(await value(tab, '#pass1')).toBe('invented-Kx9');
    // The box beside it is an ordinary one.
    await tab.op('fill', { ref: await tab.ref('"Notandanafn"'), value: 'reader2' });
    expect(await value(tab, '#user_login')).toBe('reader2');
    await tab.close();
  });

  test('is an ordinary field once the page asks its next question in it', async () => {
    const tab = await openTab('/steps', watch);
    await tab.snapshot();
    await tab.page.fill('#password', 'invented-6');
    expect(await tab.snapshot()).toContain('"Password" [person fills this');
    await tab.page.evaluate("next('')");
    const filled = await tab.op('fill', { ref: await tab.ref('"Quality"'), value: '7' });
    expect(filled, filled.detail).toMatchObject({ ok: true });
    expect(await value(tab, '#quality')).toBe('7');
    await tab.close();
  });

  test.each(['numbered', 'nameless', 'starred'])(
    'is an ordinary field in the next steps of a wizard that keeps its boxes (%s)',
    async (names) => {
      const tab = await openTab(`/wizard?${names}`, watch);
      const boxes = tab.page.locator('input');
      const secret = /person fills this/;
      const rows = async () =>
        (await tab.snapshot()).split('\n').filter((row) => row.includes('[textbox]'));
      expect((await rows())[1]).toMatch(secret);
      await boxes.nth(1).fill('invented-6');
      expect((await rows())[1]).toContain('person fills this: password field, filled');
      for (const labels of [
        ['Acuity', 'Depth'],
        ['Kodo', 'Quality'],
      ]) {
        await tab.page.evaluate('go(1)');
        expect(await tab.snapshot(), labels.join()).not.toMatch(secret);
        for (const [i, text] of ['7', '28'].entries()) {
          const ref = (await rows())[i].match(/@e\d+/)?.[0];
          const filled = await tab.op('fill', { ref, value: text });
          expect(filled, filled.detail).toMatchObject({ ok: true });
          expect(await boxes.nth(i).inputValue()).toBe(text);
        }
      }
      // The last step asks for the password again, in the same box, and a Show button shows it.
      await tab.page.evaluate('go(1)');
      await boxes.nth(1).fill('invented-6');
      expect((await rows())[1]).toMatch(secret);
      await boxes.nth(1).evaluate((box) => Object.assign(box, { type: 'text' }));
      expect((await rows())[1]).toMatch(secret);
      expect(await tab.snapshot()).not.toContain('invented-6');
      // Back to the step before.
      await tab.page.evaluate('go(-1)');
      expect(await tab.snapshot()).not.toMatch(secret);
      await tab.close();
    }
  );

  test('is still one when the next question keeps what was typed', async () => {
    const tab = await openTab('/steps', watch);
    await tab.snapshot();
    await tab.page.fill('#password', 'invented-6');
    await tab.page.evaluate("next('invented-6')");
    const text = await tab.snapshot();
    expect(text).toContain('"Quality" [person fills this: password field, filled]');
    expect(text).not.toContain('invented-6');
    await tab.close();
  });

  test('is remembered from before the agent looked, by the panel’s own watch', async () => {
    const tab = await openTab('/secrets', async (page) => {
      await watch(page);
      await page.click('#show2');
    });
    expect(await tab.page.getAttribute('#plain', 'type')).toBe('text');
    const text = await tab.snapshot();
    expect(text).toContain('"Study word" [person fills this: password field, filled]');
    const result = await tab.op('fill', { ref: await tab.ref('"Study word"'), value: 'agent' });
    expect(result.data?.error_kind).toBe('protected_field');
    expect(await value(tab, '#plain')).toBe('invented-2');
    await tab.close();
  });

  test('is remembered after the agent looked, when the page draws the field again, and not past a navigation', async () => {
    const tab = await openTab('/secrets');
    await tab.snapshot();
    await tab.page.click('#show2');
    expect(await tab.snapshot()).toContain('"Study word" [person fills this');
    await tab.page.evaluate(`(() => {
      const next = document.createElement('input');
      next.id = 'plain'; next.type = 'text'; next.value = 'invented-2';
      document.getElementById('plain').replaceWith(next);
    })()`);
    expect(await tab.snapshot()).toContain('"Study word" [person fills this');
    // The page can neither see the note nor change it.
    expect(
      await tab.page.evaluate("globalThis[Symbol.for('biorouter.protectedFields')] === undefined")
    ).toBe(true);
    await tab.page.goto(`${origin}/form`);
    expect(await tab.snapshot()).not.toContain('person fills this');
    await tab.close();
  });

  test('is remembered in a frame and in a shadow root from before the agent looked', async () => {
    const tab = await openTab('/portal', async (page) => {
      await page.frameLocator('iframe').locator('#see').waitFor();
      await watch(page);
      await page.frameLocator('iframe').locator('#see').click();
      await page.locator('#see').first().click();
    });
    const text = await tab.snapshot();
    for (const words of ['"Study word"', '"Key phrase of the day"']) {
      expect(text).toContain(`${words} [person fills this: password field, filled]`);
      const refused = await tab.op('fill', { ref: await tab.ref(words), value: 'agent' });
      expect(refused.data?.error_kind, words).toBe('protected_field');
    }
    expect(text).not.toContain('zebra');
    await tab.close();
  });

  test('is remembered in a frame that loads after the watch began', async () => {
    const tab = await openTab('/portal', async (page) => {
      await watch(page);
      await page.evaluate("document.querySelector('iframe').src = '/peek?again'");
      await page.waitForFunction(
        "document.querySelector('iframe').contentWindow.location.search === '?again' && document.querySelector('iframe').contentDocument.readyState === 'complete'"
      );
      await page.frameLocator('iframe').locator('#see').click();
    });
    expect(await tab.snapshot()).toContain('"Study word" [person fills this');
    await tab.close();
  });

  test.each(['/portal', '/portal-elsewhere'])(
    'is still remembered after developer tools took the debugger, at %s',
    async (path) => {
      const tab = await openTab(path);
      await tab.page.frameLocator('iframe').locator('#see').waitFor();
      expect(await tab.snapshot()).toContain('"Study word" [person fills this');
      await tab.page.frameLocator('iframe').locator('#see').click();
      expect(await tab.snapshot()).toContain('"Study word" [person fills this');
      await tab.dropDebugger();
      const text = await tab.snapshot();
      expect(text).toContain('"Study word" [person fills this: password field, filled]');
      expect(text).not.toContain('zebra');
      await tab.close();
    }
  );

  test('is protected in a frame of another site, where an ordinary field is filled', async () => {
    const tab = await openTab('/outer');
    const text = await tab.snapshot();
    expect(text).toContain('"Dose (mg)"');
    expect(text).toContain('"Password" [person fills this: password field, empty]');
    const dose = await tab.op('fill', { ref: await tab.ref('"Dose (mg)"'), value: '20' });
    expect(dose, dose.detail).toMatchObject({ ok: true });
    await tab.op('click', { ref: await tab.ref('"Show"') });
    const after = await tab.snapshot();
    expect(after).toContain('"Dose (mg)" value="20"');
    expect(after).toContain('"Password" [person fills this: password field, empty]');
    const refused = await tab.op('fill', { ref: await tab.ref('"Password"'), value: 'agent' });
    expect(refused.data?.error_kind).toBe('protected_field');
    const shot = await tab.op('screenshot');
    expect(shot, shot.detail).toMatchObject({ ok: true });
    await tab.close();
  });
});
