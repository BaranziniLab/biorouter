// @vitest-environment node
/**
 * Selecting and right-clicking in a real conversation, with a real mouse.
 *
 * The bug this holds: some selected text in a chat opened Biorouter's menu and
 * some the system's, because each answer carried a menu of its own that opened
 * only for a selection lying wholly inside it. A triple click does not (it ends
 * at the start of the next block), nor does a drag across two messages, and a
 * tool's output, a thought and a notice had no menu at all. jsdom can fake none
 * of that: it has no triple click, lays nothing out and never reads
 * `user-select`.
 *
 * So the chat's scroll box and message list are bundled with esbuild, styled by
 * `main.css` as Tailwind compiles it, and driven by the mouse in Chromium.
 * `contextmenu` being prevented is what keeps Electron's own menu away: it sends
 * the main process no `context-menu` for an event the page took.
 *
 * A right press is the mouse's own, sent through the browser, so that on a Mac Chromium does
 * here what it does in the app: it selects the word under the pointer, but only after the page
 * has had the event. With nothing selected, the page must pick the word itself.
 *
 * Set `SELECTION_SHOTS_DIR` to save the menu in every family and mode.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import postcss from 'postcss';
import { chromium, type Browser, type Locator, type Page } from 'playwright';
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest';

import { fontScale } from '../../vite-plugins/fontScale.mjs';
import { MENU_KEYS } from '../shortcuts/menuKeys';

const here = dirname(fileURLToPath(import.meta.url));
const STYLES = resolve(here, '../styles');
const requireFromDesktop = createRequire(resolve(here, '../../package.json'));
const SHOTS = process.env.SELECTION_SHOTS_DIR;

const ENTRY = `
import * as React from 'react';
import { createRoot } from 'react-dom/client';
import ProgressiveMessageList from './ProgressiveMessageList';
import { TranscriptScrollArea } from './TranscriptSelectionMenu';
import { Note } from './ui/note';
import { Button } from './ui/button';
import { onQuotedText, quoteTag } from '../utils/quotedText';
import { annotationContextText, onArtifactAnnotation } from '../utils/annotationChannel';

window.copied = [];
window.quotes = [];
window.taken = [];
window.electron = {
  platform: 'darwin',
  logInfo() {},
  on() {},
  off() {},
  copySelectedText: async (text) => void window.copied.push(text),
  readArtifactFile: async (path) => ({
    kind: 'image', title: 'volcano.svg', path, mimeType: 'image/svg+xml', size: 1, found: true,
    dataUrl: 'data:image/svg+xml;base64,' +
      btoa('<svg xmlns="http://www.w3.org/2000/svg" width="80" height="60"><rect width="80" height="60" fill="teal"/></svg>'),
  }),
  // The clipboard of this machine is never written.
  copyImageFile: async (path) => { window.copied.push('picture ' + path); return true; },
  saveDataUrlToTemp: async (url) => ({ id: 'p', filePath: '/tmp/' + url.slice(0, 14) }),
};
// Kept, not read: what a menu on the page decides comes after this.
window.addEventListener('contextmenu', (event) => window.taken.push(event), true);

const shown = { userVisible: true, agentVisible: true };
const row = (id, role, content) => ({ id, role, created: 1700000000, metadata: shown, content });
const text = (value) => ({ type: 'text', text: value });
const FOLDED = Array.from({ length: 30 }, (_, i) => 'Folded line ' + (i + 1)).join('\\n');

const MESSAGES = [
  row('a5', 'assistant', [text('Read [the trial register](https://example.org/trial) or ' +
    '[write to us](mailto:lab@example.org). It took CO~~2~~, **EPAS**1 and foo-bar.\\n\\n' +
    '- Fibroblasts rose\\n- Astrocytes fell\\n\\n![Volcano plot](/work/volcano.svg)')]),
  row('u1', 'user', [text('Which genes moved in the hypoxia arm?')]),
  row('a1', 'assistant', [
    text('<think>Compare the two arms first.</think>EPAS1 moved most in the hypoxia arm.\\n\\n' +
      'The second paragraph names HIF2A.\\n\\n' +
      '| Gene | Change |\\n| --- | --- |\\n| EPAS1 | 2.4 |\\n| VHL | 0.3 |\\n\\n' +
      '\`\`\`r\\nsummary(fit)\\n\`\`\`'),
  ]),
  row('a2', 'assistant', [
    { type: 'toolRequest', id: 't1', toolCall: { status: 'success', value: {
      name: 'developer__shell', arguments: { command: 'wc -l counts.tsv' } } } },
  ]),
  row('u2', 'user', [
    { type: 'toolResponse', id: 't1', toolResult: { status: 'success', value: {
      content: [text('1204 counts.tsv')], isError: false } } },
  ]),
  row('u3', 'user', [text(FOLDED)]),
  row('u4', 'user', [text('key is gsk_' + 'a'.repeat(40))]),
  row('u5', 'user', [text('Before the quote ' +
    quoteTag({ kind: 'quote', label: 'File', value: 'Attached text', start: 0, end: 0 }) +
    ' after the quote')]),
  row('u6', 'user', [text('How many desks?')]),
  row('a4', 'assistant', [text('Counted by floor.\\n\\n<a2ui>\\nroot = DataFrameViewer(title="Desks", ' +
    'columns=["Floor","Count"], rows=[["North floor",4]], caption="Counted in May")\\n</a2ui>')]),
  row('a6', 'assistant', [text('| Test | Result |\\n| --- | --- |\\n| n.s. | <0.001 |\\n| — | ✓ |\\n' +
    '| ... | 0.4 ± 0.1 |\\n| IL-6 | fell by half |\\n| 基因表达增加 | no data |\\n\\n' +
    '...\\n\\n— ✓\\n\\nRose … then\\n\\n\`\`\`r\\nif (ok) {\\n}\\n\`\`\`')]),
  row('a3', 'assistant', [text('The last answer ends here.')]),
];

function App() {
  const live = !new URLSearchParams(location.hash.slice(1)).has('saved');
  React.useEffect(() => onQuotedText('chat-one', (quote) => window.quotes.push(quote)), []);
  React.useEffect(() => onArtifactAnnotation('chat-one', (asked) =>
    window.quotes.push({ text: annotationContextText(asked) })), []);
  return (
    <div style={{ display: 'flex', height: '100vh' }}>
      <nav id="nav" style={{ width: 200, flexShrink: 0 }}>
        <h2 id="nav-heading">Conversations</h2>
        <button id="chat-row" type="button">A saved conversation title</button>
      </nav>
      <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column' }}>
        <div id="strip" role="tablist"><button id="tab" role="tab" type="button">Hypoxia analysis</button></div>
        <TranscriptScrollArea
          className="flex-1 min-h-0 relative"
          data-preview-transcript=""
          quoteTarget={live ? { sessionId: 'chat-one', scope: undefined } : undefined}
          paddingX={6}
          paddingY={0}
        >
          <div className="biorouter-chat-column mx-auto w-full max-w-measure-chat">
            <ProgressiveMessageList
              messages={MESSAGES}
              chat={{ sessionId: 'chat-one' }}
              chatState={live ? 'idle' : undefined}
              isUserMessage={(message) => message.role === 'user'}
              onA2UIPrompt={live ? () => true : undefined}
              onOpenArtifact={() => {}}
              onRunInTerminal={null}
              workingDir="/work"
            />
            <Note tone="danger">Error code 529 from the provider.</Note>
          </div>
        </TranscriptScrollArea>
        <div id="composer">
          <p id="composer-label">Enter sends the message</p>
          <textarea id="field" defaultValue="Words being typed" />
        </div>
        <div className="br-library-card-scroll" id="details">
          <p id="details-text">Detail text of one listing.</p>
          <Button id="details-button">Install this skill</Button>
        </div>
      </div>
    </div>
  );
}

createRoot(document.getElementById('root')).render(<App />);
`;

async function bundle(): Promise<{ script: string; css: string }> {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: here, sourcefile: 'entry.tsx' },
    bundle: true,
    write: false,
    outdir: resolve(here, '.transcript-selection-bundle'),
    format: 'iife',
    jsx: 'automatic',
    platform: 'browser',
    define: {
      'process.env.NODE_ENV': '"production"',
      'import.meta.env': JSON.stringify({ MODE: 'production', DEV: false, PROD: true }),
    },
    loader: {
      '.css': 'css',
      '.svg': 'dataurl',
      '.png': 'dataurl',
      '.woff': 'empty',
      '.woff2': 'empty',
      '.ttf': 'empty',
    },
    logLevel: 'silent',
  });
  const script = out.outputFiles.find((f) => f.path.endsWith('.js'))!.text;
  const components = out.outputFiles.find((f) => f.path.endsWith('.css'))?.text ?? '';
  const { compile } = await import(requireFromDesktop.resolve('@tailwindcss/node'));
  const { Scanner } = requireFromDesktop('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(resolve(STYLES, 'main.css'), 'utf8'), {
    base: STYLES,
    onDependency() {},
  });
  const tailwind = compiler.build(
    new Scanner({}).scanFiles([{ content: script, extension: 'js' }])
  );
  const sheet = await postcss([fontScale()]).process(tailwind + components, { from: undefined });
  return { script, css: sheet.css };
}

const launchChromium = async (): Promise<Browser | null> => {
  for (const options of [{}, { channel: 'chromium' }, { channel: 'chrome' }] as const) {
    try {
      return await chromium.launch(options);
    } catch {
      // try the next build
    }
  }
  return null;
};

type Quote = { text: string; source: { sessionId: string; title: string; locator?: string } };

describe('selecting text in a conversation', () => {
  let browser: Browser | null = null;
  let page: { script: string; css: string };
  let tab: Page;

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn('No Chromium found: skipping the transcript selection cases.');
      return;
    }
    page = await bundle();
  }, 240_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(hash = '', html = '') {
    tab = await browser!.newPage({ viewport: { width: 1100, height: 2500 } });
    tab.setDefaultTimeout(8000);
    const errors: string[] = [];
    tab.on('pageerror', (error) => errors.push(String(error)));
    await tab.goto(`about:blank${hash}`);
    await tab.setContent(
      `<!doctype html><html ${html}><head><style>${page.css}</style></head>` +
        `<body><div id="root"></div></body></html>`
    );
    await tab.addScriptTag({ content: page.script });
    expect(errors, 'the bundle runs').toEqual([]);
    await tab.getByText('The last answer ends here.').waitFor();
  }

  beforeEach(async (ctx) => {
    if (!browser) return ctx.skip();
    await open();
  }, 60_000);

  afterEach(async () => {
    await tab?.close();
  });

  const answer = (words: string) => tab.getByText(words, { exact: false }).first();

  /** The page point over `words`, at their first or last character. */
  async function at(target: Locator, words: string, edge: 'start' | 'end' = 'start') {
    await target.scrollIntoViewIfNeeded();
    return target.evaluate(
      (element, [needle, side]) => {
        const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const node = walker.currentNode as Text;
          const from = node.data.indexOf(needle);
          if (from < 0) continue;
          const range = document.createRange();
          range.setStart(node, from);
          range.setEnd(node, from + needle.length);
          const rects = range.getClientRects();
          const box = side === 'start' ? rects[0] : rects[rects.length - 1];
          return {
            x: side === 'start' ? box.left + 1 : box.right - 1,
            y: (box.top + box.bottom) / 2,
          };
        }
        throw new Error(`no text ${needle}`);
      },
      [words, edge] as const
    );
  }

  async function drag(from: { x: number; y: number }, to: { x: number; y: number }) {
    await tab.mouse.move(from.x, from.y);
    await tab.mouse.down();
    await tab.mouse.move(to.x, to.y, { steps: 12 });
    await tab.mouse.up();
  }

  const points = (point: { x: number; y: number }) => [point.x, point.y] as const;

  const selected = () => tab.evaluate(() => getSelection()!.toString());

  /** Whether the page took the last right click from the system's menu. */
  const taken = () =>
    tab.evaluate(
      () => (window as unknown as { taken: Event[] }).taken.slice(-1)[0].defaultPrevented
    );

  /** The open menu, each item as its label and the letter drawn at its end. */
  const items = () =>
    tab.getByRole('menuitem').evaluateAll((rows) =>
      rows.map((row) => {
        const item = row as HTMLElement;
        const key = item.querySelector<HTMLElement>('[data-slot="menu-key"]')?.innerText ?? '';
        return [item.innerText.slice(0, item.innerText.length - key.length).trim(), key];
      })
    );

  /** Right-clicks a point: the page must take the event and draw one menu. */
  async function menuAt(point: { x: number; y: number }) {
    await tab.mouse.click(point.x, point.y, { button: 'right' });
    await tab.getByRole('menuitem', { name: 'Copy', exact: true }).waitFor();
    expect(await taken()).toBe(true);
    expect(await tab.getByRole('menu').count()).toBe(1);
    expect(await items()).toEqual([
      ['Ask about it', MENU_KEYS.ask],
      ['Copy', MENU_KEYS.copy],
    ]);
  }

  async function copied() {
    await tab.getByRole('menuitem', { name: 'Copy', exact: true }).click();
    await tab.getByRole('menu').waitFor({ state: 'detached' });
    return tab.evaluate(() => (window as unknown as { copied: string[] }).copied.slice(-1)[0]);
  }

  async function asked(): Promise<Quote> {
    await tab.getByRole('menuitem', { name: 'Ask about it' }).click();
    await tab.getByRole('menu').waitFor({ state: 'detached' });
    return tab.evaluate(() => (window as unknown as { quotes: Quote[] }).quotes.slice(-1)[0]);
  }

  const reason = () =>
    tab.getByRole('menu').evaluate((menu) => {
      const id = menu.getAttribute('aria-describedby');
      return id ? document.getElementById(id)!.textContent : null;
    });

  describe("opens Biorouter's menu", () => {
    it('on a few dragged words of an answer, and quotes that answer', async () => {
      const line = answer('EPAS1 moved most');
      await drag(await at(line, 'moved'), await at(line, 'most', 'end'));
      const words = await selected();
      expect(words).toBe('moved most');
      const point = await at(line, 'moved');
      await menuAt({ x: point.x + 10, y: point.y });
      expect(await asked()).toEqual({
        text: 'moved most',
        source: {
          sessionId: 'chat-one',
          title: 'Agent response',
          locator: 'conversation:chat-one/message:a1',
        },
      });
    });

    it('on a triple-clicked paragraph, whose selection ends in the next block', async () => {
      const line = answer('EPAS1 moved most');
      const point = await at(line, 'moved');
      await tab.mouse.click(point.x, point.y, { clickCount: 3 });
      // The instrument: the selection really does leave the paragraph.
      expect(
        await line.evaluate((p) => p.contains(getSelection()!.getRangeAt(0).endContainer))
      ).toBe(false);
      await menuAt(point);
      expect(await copied()).toBe('EPAS1 moved most in the hypoxia arm.');
    });

    it('on the last line of a message, triple-clicked into the message after it', async () => {
      const line = answer('Which genes moved');
      const point = await at(line, 'genes');
      await tab.mouse.click(point.x, point.y, { clickCount: 3 });
      await menuAt(point);
      const quote = await asked();
      expect(quote.text).toBe('Which genes moved in the hypoxia arm?');
      expect(quote.source.title).toBe('Your message');
      expect(quote.source.locator).toBe('conversation:chat-one/message:u1');
    });

    it('on a selection across messages, and quotes the conversation', async () => {
      const from = await at(answer('Which genes moved'), 'hypoxia arm?');
      const last = answer('The second paragraph');
      await drag(from, await at(last, 'paragraph', 'end'));
      const words = await selected();
      await menuAt(await at(last, 'second'));
      const quote = await asked();
      expect(quote.source).toEqual({
        sessionId: 'chat-one',
        title: 'Conversation',
        locator: 'conversation:chat-one',
      });
      expect(quote.text).toBe(words);
      expect(quote.text).toMatch(/^hypoxia arm\?/);
      expect(quote.text).toContain('EPAS1 moved most in the hypoxia arm.');
      expect(quote.text).toMatch(/The second paragraph$/);
      // The hover actions and their time sit between the two, and are not text.
      expect(quote.text).not.toMatch(/AM|PM/);
    });

    it.each([
      ['a thought', 'Compare the two arms', 'Agent response', 'Thought'],
      ["a tool's output", '1204 counts.tsv', 'Tool call', 'wc -l'],
    ])('in %s', async (_name, words, title, head) => {
      await tab.locator('button.br-transcript-row-head', { hasText: head }).first().click();
      const line = answer(words);
      await line.waitFor();
      // Past the row's opening motion.
      await tab.waitForTimeout(400);
      const point = await at(line, words.split(' ')[0]);
      await tab.mouse.dblclick(point.x + 4, point.y);
      await menuAt(point);
      const quote = await asked();
      expect(words).toContain(quote.text.trim());
      expect(quote.source.title).toBe(title);
    });

    it('on the label of a tool row, which is a button', async () => {
      const head = tab.locator('button.br-transcript-row-head', { hasText: 'wc -l' }).first();
      const from = await at(head, 'wc');
      const below = await at(answer('The last answer'), 'last');
      await drag(from, below);
      expect(await selected()).toContain('counts.tsv');
      await menuAt(from);
      expect((await asked()).source.title).toBe('Conversation');
    });

    it('in a code block, a table and a notice', async () => {
      for (const [target, words] of [
        [tab.locator('.br-md-code-body').first(), 'summary'],
        [tab.locator('td', { hasText: 'EPAS1' }), 'EPAS1'],
        [answer('Error code 529'), 'provider'],
      ] as const) {
        const point = await at(target, words);
        await tab.mouse.dblclick(point.x + 4, point.y);
        await menuAt(point);
        expect((await copied())!.trim()).toBe(words);
      }
    });

    it('with a tab between the cells of a table', async () => {
      const from = await at(tab.locator('td', { hasText: 'EPAS1' }), 'EPAS1');
      const to = await at(tab.locator('td', { hasText: '0.3' }), '0.3', 'end');
      await drag(from, to);
      await menuAt(from);
      expect((await copied())!.replace(/ /g, '')).toBe('EPAS1\t2.4\nVHL\t0.3');
    });
  });

  it('names the sort of the table a quoted cell comes from', async () => {
    await tab.locator('th button').first().click();
    const cell = tab.locator('td', { hasText: 'VHL' });
    const point = await at(cell, 'VHL');
    await tab.mouse.click(point.x, point.y, { clickCount: 3 });
    await menuAt(point);
    const quote = await asked();
    expect(quote.text.trim()).toBe('VHL');
    expect(quote.source.title).toMatch(/^Agent response · Sorted by Gene \((a|de)scending\)$/);
  });

  it('leaves a figure its own menu, until the selection runs past the figure', async () => {
    const cell = tab.locator('.br-a2ui-inspect td', { hasText: 'North floor' });
    const inside = await at(cell, 'North');
    await tab.mouse.dblclick(inside.x + 4, inside.y);
    await menuAt(inside);
    await tab.keyboard.press('Escape');
    await tab.getByRole('menu').waitFor({ state: 'detached' });
    await tab.evaluate(() => getSelection()!.removeAllRanges());

    const from = await at(answer('Counted by floor'), 'Counted');
    await drag(from, await at(answer('The last answer'), 'last', 'end'));
    await menuAt(inside);
    const quote = await asked();
    expect(quote.source.title).toBe('Conversation');
    expect(quote.text).toMatch(/^Counted by floor\./);
    expect(quote.text).toContain('North floor');
    expect(quote.text).toMatch(/The last$/);
  });

  describe('keeps what may not be quoted out of Ask, and Copy', () => {
    it('clips a collapsed message at its fold', async () => {
      const bubble = tab.locator('[data-clamped]');
      const from = await at(bubble, 'Folded line 1');
      await drag(from, await at(answer('key is'), 'key'));
      expect(await selected()).toContain('Folded line 30');
      await menuAt(from);
      const copy = await copied();
      expect(copy).toContain('Folded line 2');
      expect(copy).not.toContain('Folded line 30');
      // The fold's own control is not the message's words.
      expect(copy).not.toContain('Show more');
    });

    it('offers Copy alone on a message that may hold a key, and drops it from a longer quote', async () => {
      const line = answer('key is');
      const point = await at(line, 'key is');
      await tab.mouse.click(point.x, point.y, { clickCount: 3 });
      await menuAt(point);
      expect(await reason()).toBe('This message may hold an API key.');
      expect(
        await tab.getByRole('menuitem', { name: 'Ask about it' }).getAttribute('aria-disabled')
      ).toBe('true');
      expect(await copied()).toBe('key is gsk_' + 'a'.repeat(40));

      // A press on selected text would drag the text.
      await tab.evaluate(() => getSelection()!.removeAllRanges());
      const end = await at(answer('Before the quote'), 'the', 'end');
      await drag(point, end);
      await menuAt(end);
      const quote = await asked();
      expect(quote.text).toBe('Before the');
    });

    it('keeps another quotation out, and says where', async () => {
      const line = answer('Before the quote');
      const from = await at(line, 'Before');
      const last = await at(answer('The last answer'), 'last', 'end');
      await drag(from, last);
      await menuAt(from);
      const quote = await asked();
      expect(quote.text).toMatch(/^Before the quote\s*\n\[…\]\n\s*after the quote\n/);
      expect(quote.text).toMatch(/The last$/);
      expect(quote.text).not.toContain('Attached text');
    });

    it('never takes the composer or the page around the conversation', async () => {
      await tab.evaluate(() => {
        const range = document.createRange();
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        while (walker.nextNode())
          if ((walker.currentNode as Text).data.includes('Error code 529')) break;
        range.setStart(walker.currentNode, 0);
        range.setEnd(document.querySelector('#details-text')!.firstChild!, 6);
        getSelection()!.removeAllRanges();
        getSelection()!.addRange(range);
      });
      expect(await selected()).toContain('Detail');
      await menuAt(await at(answer('Error code 529'), 'code'));
      expect((await asked()).text).toBe('Error code 529 from the provider.');
    });
  });

  describe('with nothing selected, selects what is under the pointer and opens there', () => {
    /** Right-clicks with nothing selected, and reads what the menu is about by copying it. */
    async function about(point: { x: number; y: number }) {
      await tab.evaluate(() => getSelection()!.removeAllRanges());
      await menuAt(point);
      const words = (await selected()).trim();
      expect((await copied())!.trim()).toBe(words);
      return words;
    }
    const middle = async (target: Locator) => {
      await target.scrollIntoViewIfNeeded();
      const box = (await target.boundingBox())!;
      return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    };

    it('a word of an answer, of a person’s message, of a list, of code and of a notice', async () => {
      for (const [line, needle, word = needle] of [
        ['EPAS1 moved most', 'moved'],
        ['Which genes moved', 'genes'],
        ['Fibroblasts rose', 'rose'],
        ['Error code 529', 'provider'],
        // A word stands by itself beside a hyphen, and runs on through markup.
        ['It took CO', 'foo'],
        ['It took CO', '2', 'CO2'],
        ['It took CO', '1', 'EPAS1'],
        ['It took CO', 'EPAS', 'EPAS1'],
      ] as const) {
        const target = answer(line);
        const point = await at(target, needle);
        expect(await about({ x: point.x + 2, y: point.y }), needle).toBe(word);
        // Its last character too, where the caret falls after the word.
        expect(await about(await at(target, needle, 'end')), needle).toBe(word);
      }
      expect(await about(await at(tab.locator('.br-md-code-body').first(), 'fit'))).toBe('fit');
    });

    it('the word beside a space or a full stop, and between two lines of a paragraph', async () => {
      const line = answer('EPAS1 moved most');
      const space = await at(line, ' most');
      expect(await about({ x: space.x + 1, y: space.y })).toBe('moved');
      expect(await about(await at(line, '.', 'end'))).toBe('arm');
      const { top, word } = await line.evaluate((p) => {
        const range = document.createRange();
        range.selectNodeContents(p);
        const box = p.getBoundingClientRect();
        return { top: box.top, word: range.getBoundingClientRect().top };
      });
      expect(word).toBeGreaterThan(top);
      const point = await at(line, 'moved');
      expect(await about({ x: point.x + 3, y: top + 1 })).toBe('moved');
    });

    it('a table’s cell and its header, beside their words as well', async () => {
      const cell = tab.locator('.biorouter-markdown td', { hasText: 'VHL' });
      expect(await about(await at(cell, 'VHL'))).toBe('VHL');
      const box = (await cell.boundingBox())!;
      expect(await about({ x: box.x + box.width - 2, y: box.y + box.height / 2 })).toBe('VHL');
      const head = tab.locator('.biorouter-markdown th', { hasText: 'Change' });
      expect(await about(await at(head, 'Change'))).toBe('Change');
      // The arrow that sorts by it.
      expect(await about(await middle(head.getByRole('button')))).toBe('Change');
    });

    it('all of a cell that holds one value, with its symbols, and a word of any other', async () => {
      const cells = tab.locator('[data-message-id="a6"] td');
      for (const [value, word = value] of [
        ['n.s.'],
        ['<0.001'],
        ['—'],
        ['✓'],
        ['...'],
        ['0.4 ± 0.1'],
        ['IL-6'],
        ['fell by half', 'fell'],
        ['基因表达增加', '基因'],
      ]) {
        const cell = cells.getByText(value, { exact: true });
        expect(await about(await at(cell, value)), value).toBe(word);
        // Its last character too, a full stop or a dot of three.
        if (word === value) expect(await about(await at(cell, value, 'end')), value).toBe(value);
      }
    });

    it('the whole of a link and of a button, wherever it is pressed', async () => {
      const line = answer('It took CO');
      expect(await about(await at(line, 'register'))).toBe('the trial register');
      expect(await about(await at(line, 'write'))).toBe('write to us');
      const head = tab.locator('button.br-transcript-row-head', { hasText: 'wc -l' }).first();
      const label = await about(await at(head, 'wc'));
      expect(label).toContain('counts.tsv');
      expect(await about(await middle(head.locator('svg').first()))).toBe(label);
      // It only opened the menu: the row is as it was.
      expect(await head.getAttribute('aria-expanded')).toBe('false');
    });

    it('all of a block of code, from the line above it, whatever is selected', async () => {
      const head = tab.locator('.br-md-code-head').first();
      const word = await at(answer('EPAS1 moved most'), 'moved');
      for (const place of [head.getByRole('button').last(), head.locator('.br-md-code-lang')]) {
        const point = await middle(place);
        expect(await about(point)).toBe('summary(fit)');
        await tab.mouse.dblclick(word.x + 4, word.y);
        // A press here clears no selection, unlike one on text, a link or a tool's row.
        await tab.evaluate(() =>
          window.addEventListener(
            'contextmenu',
            () => (document.title = getSelection()!.toString()),
            { capture: true, once: true }
          )
        );
        await menuAt(point);
        expect(await tab.title()).toBe('moved');
        expect(await copied()).toBe('summary(fit)');
      }
    });

    it('a picture, which is asked about and copied as a picture', async () => {
      const picture = tab.locator('img[alt="Volcano plot"]');
      await picture.waitFor();
      const point = await middle(picture);
      await menuAt(point);
      expect(await copied()).toBe('picture /work/volcano.svg');
      // What is selected elsewhere is not what the click is about.
      const line = answer('EPAS1 moved most');
      await tab.mouse.dblclick((await at(line, 'moved')).x + 4, (await at(line, 'moved')).y);
      await menuAt(await middle(picture));
      const { text } = await asked();
      expect(text).toMatch(
        /^\[Picture from this conversation\]\nSource: Volcano plot \(\/work\/volcano\.svg\)\nSize: 80×60 px/
      );
    });

    it('the caption and the cell of a figure, in the figure’s own menu', async () => {
      const view = tab.locator('.br-a2ui-inspect');
      for (const [target, text] of [
        [view.locator('figcaption span'), 'Counted in May'],
        [view.locator('td', { hasText: 'North floor' }), 'North floor'],
      ] as const) {
        await tab.evaluate(() => getSelection()!.removeAllRanges());
        await menuAt(await middle(target));
        // The conversation's menu would have selected one word, and the figure's been about it.
        expect(await selected()).toBe('');
        expect(await copied()).toBe(text);
      }
    });

    it('quotes the word, its message and the sort of its table', async () => {
      await tab.locator('.biorouter-markdown th button').first().click();
      await menuAt(await at(tab.locator('.biorouter-markdown td', { hasText: 'VHL' }), 'VHL'));
      const quote = await asked();
      expect(quote.text).toBe('VHL');
      expect(quote.source.title).toMatch(/^Agent response · Sorted by Gene/);
      expect(quote.source.locator).toBe('conversation:chat-one/message:a1');
    });

    it('the next word, with the one before still selected', async () => {
      expect(await about(await at(answer('EPAS1 moved most'), 'moved'))).toBe('moved');
      expect(await selected()).toBe('moved');
      await menuAt(await at(answer('The second paragraph'), 'second'));
      expect(await copied()).toBe('second');
      await menuAt(await at(answer('It took CO'), 'register'));
      expect(await copied()).toBe('the trial register');
      const head = tab.locator('button.br-transcript-row-head', { hasText: 'wc -l' }).first();
      await menuAt(await at(head, 'wc'));
      expect(await copied()).toContain('counts.tsv');
    });

    it('opens nothing on a symbol that stands alone, unless a word is beside it', async () => {
      const said = tab.locator('[data-message-id="a6"]');
      const line = said.locator('p', { hasText: 'Rose … then' });
      expect(await about(await at(line, '…'))).toBe('Rose');
      for (const [target, symbol] of [
        [said.locator('p').getByText('...', { exact: true }), '...'],
        [said.locator('p', { hasText: '— ✓' }), '—'],
        [said.locator('p', { hasText: '— ✓' }), '✓'],
        [said.locator('.br-md-code-body'), '}'],
      ] as const) {
        await tab.evaluate(() => getSelection()!.removeAllRanges());
        await tab.mouse.click(...points(await at(target, symbol)), { button: 'right' });
        expect(await taken(), symbol).toBe(true);
        expect(await tab.getByRole('menu').count(), symbol).toBe(0);
        expect(await selected()).toBe('');
      }
    });

    it('opens nothing on empty space or an icon, and not the system’s menu either', async () => {
      const line = answer('The second paragraph');
      const box = (await line.boundingBox())!;
      const words = await at(line, 'HIF2A', 'end');
      const last = answer('Astrocytes fell');
      const item = (await last.boundingBox())!;
      for (const point of [
        { x: box.x + box.width - 2, y: words.y },
        { x: words.x + 60, y: words.y },
        // Between this paragraph and the table under it.
        { x: words.x - 10, y: box.y + box.height + 3 },
        // The gutter beside the column.
        { x: 204, y: words.y },
        { x: item.x + item.width - 2, y: item.y + item.height / 2 },
      ]) {
        await tab.mouse.click(point.x, point.y, { button: 'right' });
        expect(await taken(), JSON.stringify(point)).toBe(true);
        expect(await tab.getByRole('menu').count()).toBe(0);
        expect(await selected()).toBe('');
      }
    });

    it('in a saved conversation, with Copy alone', async () => {
      await tab.close();
      await open('#saved');
      await tab.mouse.click(...points(await at(answer('EPAS1 moved most'), 'moved')), {
        button: 'right',
      });
      await tab.getByRole('menuitem', { name: 'Copy', exact: true }).waitFor();
      expect(await items()).toEqual([['Copy', MENU_KEYS.copy]]);
      expect(await copied()).toBe('moved');
    }, 60_000);
  });

  describe('from the keyboard', () => {
    const heads = () => tab.locator('button.br-transcript-row-head', { hasText: 'wc -l' }).first();

    it.each(['Shift+F10', 'ContextMenu'])(
      '%s opens on the selection, at its words',
      async (key) => {
        const line = answer('EPAS1 moved most');
        const from = await at(line, 'moved');
        await drag(from, await at(line, 'most', 'end'));
        await tab.keyboard.press(key);
        await tab.getByRole('menuitem', { name: 'Copy', exact: true }).waitFor();
        expect(await tab.getByRole('menu').count()).toBe(1);
        const menu = (await tab.getByRole('menu').boundingBox())!;
        expect(Math.abs(menu.x - from.x)).toBeLessThan(12);
        expect(menu.y).toBeGreaterThan(from.y);
        expect(menu.y - from.y).toBeLessThan(40);
        expect(await copied()).toBe('moved most');
      }
    );

    it('opens on the row that has the focus, and gives the focus back', async () => {
      await heads().focus();
      await tab.keyboard.press('Shift+F10');
      await tab.getByRole('menuitem', { name: 'Copy', exact: true }).waitFor();
      await tab.keyboard.press('Escape');
      await tab.getByRole('menu').waitFor({ state: 'detached' });
      await expect
        .poll(() => heads().evaluate((head) => head === document.activeElement))
        .toBe(true);
      await tab.keyboard.press('Shift+F10');
      expect(await copied()).toContain('counts.tsv');
    });

    it('is left to a field, to the control outside that has the focus, and to empty focus', async () => {
      await tab.locator('#field').focus();
      await tab.keyboard.press('Shift+F10');
      await tab.locator('#chat-row').focus();
      await tab.keyboard.press('Shift+F10');
      await tab.evaluate(() => (document.activeElement as HTMLElement).blur());
      await tab.keyboard.press('Shift+F10');
      await tab.waitForTimeout(100);
      expect(await tab.getByRole('menu').count()).toBe(0);
      // Words are still selected in the conversation while a row beside it has the focus.
      const point = await at(answer('EPAS1 moved most'), 'moved');
      await tab.mouse.dblclick(point.x + 4, point.y);
      await tab.locator('#chat-row').focus();
      expect((await selected()).trim()).toBe('moved');
      await tab.keyboard.press('Shift+F10');
      await tab.waitForTimeout(100);
      expect(await tab.getByRole('menu').count()).toBe(0);
    });
  });

  it('offers Copy alone in a saved conversation', async () => {
    await tab.close();
    await open('#saved');
    const line = answer('EPAS1 moved most');
    const point = await at(line, 'moved');
    await tab.mouse.click(point.x, point.y, { clickCount: 3 });
    await tab.mouse.click(point.x, point.y, { button: 'right' });
    await tab.getByRole('menuitem', { name: 'Copy', exact: true }).waitFor();
    expect(await items()).toEqual([['Copy', MENU_KEYS.copy]]);
    expect(await copied()).toBe('EPAS1 moved most in the hypoxia arm.');
  }, 60_000);

  describe('leaves the rest alone', () => {
    it('selects nothing in chrome with a double click or a drag', async () => {
      for (const [target, words] of [
        ['#chat-row', 'conversation'],
        ['#nav-heading', 'Conversations'],
        ['#tab', 'Hypoxia'],
        ['#composer-label', 'sends'],
        ['#details-button', 'Install'],
      ]) {
        const point = await at(tab.locator(target), words);
        await tab.mouse.dblclick(point.x + 4, point.y);
        expect(await selected(), target).toBe('');
      }
      const from = await at(tab.locator('#nav-heading'), 'Conversations');
      await drag(from, await at(tab.locator('#chat-row'), 'title', 'end'));
      expect(await selected()).toBe('');
    });

    it('selects the conversation and the content with Cmd+A, not the chrome', async () => {
      const line = answer('EPAS1 moved most');
      await line.click();
      await tab.keyboard.press('ControlOrMeta+a');
      const all = await selected();
      for (const words of [
        'Which genes moved',
        'The second paragraph',
        'counts.tsv',
        'The last answer',
        'Detail text',
      ])
        expect(all).toContain(words);
      for (const words of [
        'Conversations',
        'saved conversation title',
        'Hypoxia analysis',
        'Enter sends',
        'Install this skill',
        'Copy message',
      ])
        expect(all).not.toContain(words);
    });

    it('lets a field select and keep the system menu', async () => {
      const field = tab.locator('#field');
      await field.dblclick({ position: { x: 20, y: 12 } });
      expect(
        await field.evaluate((node) => {
          const area = node as HTMLTextAreaElement;
          return area.value.slice(area.selectionStart, area.selectionEnd).trim();
        })
      ).toBe('Words');
      await field.click({ button: 'right', position: { x: 20, y: 12 } });
      expect(await taken()).toBe(false);
      expect(await tab.getByRole('menu').count()).toBe(0);
    });
  });

  it.runIf(SHOTS)(
    'draws the menu in every family and mode',
    async () => {
      for (const family of ['', 'alma-mater', 'roche-limit'])
        for (const mode of ['light', 'dark']) {
          await tab.close();
          await open('', `class="${mode}"${family && ` data-theme="${family}"`}`);
          const line = answer('key is');
          const point = await at(line, 'key is');
          await tab.mouse.click(point.x, point.y, { clickCount: 3 });
          await menuAt(point);
          await tab.waitForTimeout(300);
          await tab.screenshot({
            path: resolve(SHOTS!, `menu-${family || 'parchment'}-${mode}.png`),
          });
        }
    },
    120_000
  );
});
