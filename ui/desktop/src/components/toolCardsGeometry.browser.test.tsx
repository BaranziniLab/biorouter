// @vitest-environment node
/**
 * The cards of the transcript, measured in a real layout engine (spec 3.6, 5.7).
 *
 * jsdom lays nothing out and never evaluates `:hover`, `:focus-visible` or
 * `::before`, so a component test that reads a class passes whether the rule
 * behind it exists or not. The action card (approval, elicitation, secret
 * request) and the artifact card are rendered to markup and laid out in
 * Chromium with their own authored stylesheet (`tool-call.css`) at
 * `main.css`'s token values, inside the 760px chat column.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { renderToStaticMarkup } from 'react-dom/server';
import { chromium, type Browser } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import MCPUIResourceRenderer from './MCPUIResourceRenderer';
import { FolderAccessDetails, ToolCallPreview } from './ToolCallPreview';
import type { EmbeddedResource, ToolPreview } from '../api';

const here = dirname(fileURLToPath(import.meta.url));
const COLUMN = 760;

/** `main.css`'s values for the tokens the cards read. */
const TOKENS = `:root {
  --font-body: Arial, 'Helvetica Neue', Helvetica, ui-sans-serif, -apple-system, sans-serif;
  --text-supporting: 12px;
  --text-supporting--line-height: 16px;
  --radius-inner: 4px;
  --radius-element: 4px;
  --shape-block: 6px;
  --radius-container: var(--shape-block);
  --text-muted: #635c54;
  --text-default: #1c1b19;
  --overlay-hover: rgba(0, 0, 0, 0.05);
  --background-default: #ffffff;
  --background-fill: #f4f4f2;
  --background-fill-strong: #eaeae6;
  --background-focus: #e0e0dc;
  --border-subtle: #e4e3df;
  --border-focus: #6b6963;
  --dur-fast-min: 95ms;
  --dur-fast: 125ms;
  --dur-fast-max: 175ms;
  --ease-out: cubic-bezier(0.24, 1, 0.4, 1);
}
body { margin: 0; font: 14px/20px var(--font-body); }
* { box-sizing: border-box; }
.text-label { font-size: 14px; line-height: 20px; font-weight: 500; }
.text-supporting { font-size: 12px; line-height: 16px; }
.block { display: block; }
.truncate { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.min-w-0 { min-width: 0; }
.flex-1 { flex: 1 1 0%; }
/* The border utilities a hairline would be written with, layered as Tailwind's
   are, so a rule drawn by a utility on the preview shows up here too. */
@layer utilities {
  .border-b { border-bottom-style: solid; border-bottom-width: 1px; }
  .border-t { border-top-style: solid; border-top-width: 1px; }
  .border-border-subtle { border-color: var(--border-subtle); }
}
/* main.css's entrance: the card must be able to opt out of it. */
.br-enter { animation: br-enter 175ms cubic-bezier(0.24, 1, 0.4, 1) both; }
@keyframes br-enter { from { opacity: 0; } to { opacity: 1; } }`;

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

const artifact = {
  type: 'resource',
  resource: {
    uri: 'ui://autovisualiser/chart',
    mimeType: 'text/html',
    text: '<!doctype html><html><body><h1>Chart</h1></body></html>',
  },
} as unknown as EmbeddedResource & { type: 'resource' };

describe('the transcript cards in a real layout engine', () => {
  let browser: Browser | null = null;
  let css = '';

  beforeAll(async () => {
    browser = await launchChromium();
    if (!browser) {
      console.warn(
        'No Chromium found (Playwright’s or Google Chrome): skipping the transcript card ' +
          'geometry tests. Run `npx playwright install chromium` to enable them.'
      );
    }
    css = readFileSync(resolve(here, 'tool-call.css'), 'utf8');
  }, 120_000);

  afterAll(async () => {
    await browser?.close();
  }, 120_000);

  async function open(html: string) {
    const tab = await browser!.newPage({ viewport: { width: 1000, height: 600 } });
    await tab.setContent(
      `<!doctype html><html><head><style>${TOKENS}${css}</style></head><body>` +
        `<div id="column" style="width:${COLUMN}px;margin-left:100px">${html}</div></body></html>`
    );
    return tab;
  }

  it('draws an action card at radius 6 on the subtle fill with no outline, 16px in, actions at the bottom right', async () => {
    if (!browser) return;
    const tab = await open(
      `<div class="biorouter-message-content br-action-card br-enter" id="card">` +
        `<div class="text-label">Run Shell?</div>` +
        `<div id="actions" style="display:flex;justify-content:flex-end"><button id="go">Allow once</button></div>` +
        `</div>`
    );
    try {
      const m = await tab.evaluate(() => {
        const card = document.getElementById('card')!;
        const style = getComputedStyle(card);
        const box = card.getBoundingClientRect();
        const go = document.getElementById('go')!.getBoundingClientRect();
        return {
          width: box.width,
          radius: style.borderTopLeftRadius,
          border: `${style.borderTopWidth} ${style.borderTopStyle}`,
          borderColor: style.borderTopColor,
          padding: style.padding,
          gap: style.rowGap,
          shadow: style.boxShadow,
          ground: style.backgroundColor,
          // The button's right edge sits on the card's content edge: 16px in.
          buttonInset: box.right - go.right,
        };
      });
      expect(m.width).toBe(COLUMN);
      expect(m.radius).toBe('6px');
      // Fills before lines (R-27): the 1px border stays, transparent, so no
      // geometry moves and forced colours still draw it.
      expect(m.border).toBe('1px solid');
      expect(m.borderColor).toBe('rgba(0, 0, 0, 0)');
      expect(m.padding).toBe('16px');
      expect(m.gap).toBe('12px');
      expect(m.shadow).toBe('none');
      expect(m.ground).toBe('rgb(244, 244, 242)');
      expect(m.buttonInset).toBe(17);
    } finally {
      await tab.close();
    }
  });

  it("steps the call's preview back to the page ground inside the filled card", async () => {
    if (!browser) return;
    const tab = await open(
      `<div class="br-action-card"><div class="br-tool-preview" id="inside">x</div></div>` +
        `<div class="br-tool-preview" id="alone">y</div>`
    );
    try {
      const ground = (id: string) =>
        tab.evaluate((target) => {
          const style = getComputedStyle(document.getElementById(target)!);
          return [style.backgroundColor, style.borderTopLeftRadius];
        }, id);
      expect(await ground('inside')).toEqual(['rgb(255, 255, 255)', '6px']);
      expect(await ground('alone')).toEqual(['rgb(244, 244, 242)', '6px']);
    } finally {
      await tab.close();
    }
  });

  it('draws the preview as one box with no visible line: no rule under its head or over the Truncated note (R-27)', async () => {
    if (!browser) return;
    const preview = {
      kind: 'fileEdit',
      path: '/work/design.R',
      added: 1,
      removed: 1,
      lines: [
        { kind: 'removed', text: 'fit <- DESeq(dds)' },
        { kind: 'added', text: 'fit <- DESeq(dds, test = "LRT")' },
      ],
      truncated: true,
    } as unknown as ToolPreview;
    // Tailwind's preflight zeroes every border (the InfoTip is a <button>, which
    // the browser would otherwise frame).
    const tab = await open(
      `<style>@layer base { *, ::before, ::after { border: 0 solid; } }</style>` +
        `<div class="br-action-card">${renderToStaticMarkup(<ToolCallPreview preview={preview} />)}</div>`
    );
    try {
      const m = await tab.evaluate(() => {
        const box = document.querySelector('.br-tool-preview') as HTMLElement;
        const style = getComputedStyle(box);
        // Every edge drawn inside the preview, the box included: width, style
        // and a colour that is not transparent.
        const visible = [box, ...box.querySelectorAll('*')].flatMap((node) => {
          const s = getComputedStyle(node);
          return (['Top', 'Right', 'Bottom', 'Left'] as const)
            .filter(
              (side) =>
                parseFloat(s.getPropertyValue(`border-${side.toLowerCase()}-width`)) > 0 &&
                s.getPropertyValue(`border-${side.toLowerCase()}-style`) !== 'none' &&
                s.getPropertyValue(`border-${side.toLowerCase()}-color`) !== 'rgba(0, 0, 0, 0)'
            )
            .map((side) => `${(node as HTMLElement).className || node.tagName} ${side}`);
        });
        const edge = (selector: string, side: 'top' | 'bottom') => {
          const s = getComputedStyle(box.querySelector(selector)!);
          return `${s.getPropertyValue(`border-${side}-width`)} ${s.getPropertyValue(`border-${side}-style`)}`;
        };
        return {
          box: `${style.borderTopWidth} ${style.borderTopStyle} ${style.borderTopColor}`,
          ground: style.backgroundColor,
          head: edge('.br-tool-preview-head', 'bottom'),
          note: edge('.br-tool-preview-note', 'top'),
          visible,
        };
      });
      // The edges stay, transparent, so forced colours still draw the box and
      // the head's division; nothing shows at rest.
      expect(m.box).toBe('1px solid rgba(0, 0, 0, 0)');
      expect(m.ground).toBe('rgb(255, 255, 255)');
      expect(m.head).toBe('1px solid');
      expect(m.note).toBe('1px solid');
      expect(m.visible).toEqual([]);
    } finally {
      await tab.close();
    }
  });

  /**
   * Final check, /bug (2026-10-12). The report body is the text that becomes a
   * public issue, and it arrived as one escaped JSON line: scrollWidth 61,600px
   * against a 724px box, about 90 characters visible. Measured here, in a real
   * layout engine, because jsdom lays nothing out and a class test passes
   * whether the wrapping rule exists or not.
   */
  it('wraps a long argument value inside the card instead of scrolling it sideways (the /bug body)', async () => {
    if (!browser) return;
    const body =
      '**Describe the bug**\n\nIn this chat, the assistant created a new markdown file.\n\n' +
      'The summary rail kept saying +0 -0 after the file was written. '.repeat(120) +
      'https://github.com/BaranziniLab/biorouter/' +
      'a-very-long-path-segment-'.repeat(20);
    const args = { repository: 'github.com/BaranziniLab/biorouter', title: 'Code delta', body };
    const preview = {
      kind: 'arguments',
      json: JSON.stringify(args, null, 2),
      truncated: false,
    } as unknown as ToolPreview;
    // The private card's width (the 760 column) and the public card's (a chat
    // narrowed by an open side panel).
    for (const width of [COLUMN, 580]) {
      const tab = await open(
        `<div style="width:${width}px"><div class="br-action-card">` +
          `${renderToStaticMarkup(<ToolCallPreview preview={preview} />)}</div></div>`
      );
      try {
        const m = await tab.evaluate(() => {
          const frame = document.querySelector('[data-testid="tool-preview-body"]') as HTMLElement;
          const value = document.querySelector(
            '[data-testid="tool-preview-value-body"]'
          ) as HTMLElement | null;
          const box = (
            document.querySelector('.br-tool-preview') as HTMLElement
          ).getBoundingClientRect();
          const shown = value?.getBoundingClientRect();
          return {
            scrollWidth: frame.scrollWidth,
            clientWidth: frame.clientWidth,
            found: Boolean(value),
            insideBox: shown ? shown.right <= box.right : false,
            lines: shown
              ? Math.round(shown.height / parseFloat(getComputedStyle(value!).lineHeight))
              : 0,
          };
        });
        // Nothing to scroll sideways: every character is on screen.
        expect(m.scrollWidth).toBeLessThanOrEqual(m.clientWidth);
        expect(m.found).toBe(true);
        expect(m.insideBox).toBe(true);
        // Wrapped onto many lines, the long URL included.
        expect(m.lines).toBeGreaterThan(40);
      } finally {
        await tab.close();
      }
    }
  });

  /**
   * A card narrow enough that every path below takes two lines or more in the mono face, and wide
   * enough that each of its names fits a line by itself, so none may break inside (at 300px
   * `multiple-sclerosis-progression-cohort` could not, and broke at its hyphens, as it should).
   */
  const APPROVAL_WIDTH = 400;

  /**
   * The folder-access approval's exact folder and files (under its Details) stay absolute (the
   * exact argument of the decision), in sans since R2-1, and wrap like a path: right after a separator, never inside a name that fits a
   * line. `break-all` split `results` into `resu` / `lts`; drawn as plain text, Chromium took no
   * break after a backslash before a letter, nor after "/" before a digit, and broke after a hyphen
   * and at a space inside a name (`biorouter-` / `workflows-and-skills`, `single cell ` / `atlas`)
   * where a break at the separator before it would have fitted. `PathSegments` draws each name
   * with the separator after it as one atomic piece, so a line breaks only between pieces. The
   * folder is drawn in a paragraph and again as the one file, in a list item narrower than it.
   */
  it.for([
    ['slashes', '/Volumes/shared/research/projects/alpha/beta/gamma/delta/epsilon/zeta/results'],
    ['backslashes', 'C:\\Users\\other\\Documents\\research\\projects\\alpha\\beta\\gamma'],
    [
      'names that start with a digit',
      '/Volumes/shared/2021/2022/2023/2024/2025/2026/0001/0002/0003',
    ],
    [
      'names with hyphens',
      '/Users/someone/Developer/baranzini-lab/biorouter-workflows-and-skills/scripts',
    ],
    [
      'hyphenated names on another volume',
      '/Volumes/lab-share/projects/multiple-sclerosis-progression-cohort/2026',
    ],
    [
      'names with spaces',
      '/Users/someone/Documents/UCSF Baranzini Lab/single cell atlas/analysis notebooks',
    ],
    [
      'right-to-left names',
      '/Users/someone/מסמכים משותפים/نتائج التحليل النهائية/ניסוי-שני/analysis notebooks',
    ],
  ] as const)(
    'breaks a folder-access approval’s long path (%s) only after a separator, in sans',
    async ([, folder], ctx) => {
      if (!browser) return ctx.skip();
      const preview = {
        kind: 'folderAccess',
        folder,
        access: 'Read-only',
        files: [folder],
        descendants: true,
        onceDescendants: false,
        actionId: 'action-1',
      } as unknown as Extract<ToolPreview, { kind: 'folderAccess' }>;
      // `folderAccessLifetime()` reads `window.appConfig`; this file renders in node.
      const scope = globalThis as unknown as { window?: unknown };
      scope.window = {};
      let markup = '';
      try {
        markup = renderToStaticMarkup(<FolderAccessDetails preview={preview} />);
      } finally {
        delete scope.window;
      }
      const tab = await open(
        `<style>.font-mono { font-family: ui-monospace, Menlo, Consolas, monospace; }` +
          `.space-y-2 > * + * { margin-top: 8px; }</style>` +
          `<div style="width:${APPROVAL_WIDTH}px"><div class="br-action-card">${markup}</div></div>`
      );
      try {
        const drawn = await tab.evaluate(() =>
          [...document.querySelectorAll<HTMLElement>('[data-path]')].map((value) => {
            const chars: { ch: string; top: number; right: number }[] = [];
            const range = document.createRange();
            const walker = document.createTreeWalker(value, NodeFilter.SHOW_TEXT);
            for (let text = walker.nextNode(); text; text = walker.nextNode()) {
              const content = text.textContent ?? '';
              for (let i = 0; i < content.length; i++) {
                range.setStart(text, i);
                range.setEnd(text, i + 1);
                const rect = range.getBoundingClientRect();
                chars.push({ ch: content[i], top: rect.top, right: rect.right });
              }
            }
            // Every line break, as the characters either side of it, read from each character's
            // own box: where the drawing breaks, whatever the markup says.
            const breaks: string[] = [];
            for (let i = 1; i < chars.length; i++) {
              if (chars[i].top > chars[i - 1].top + 4) breaks.push(chars[i - 1].ch + chars[i].ch);
            }
            const names = [...value.querySelectorAll('bdi')];
            // The names drawn on more than one line: a name split inside itself.
            const split = names
              .filter((name) => {
                range.selectNodeContents(name);
                const tops = [...range.getClientRects()]
                  .filter((rect) => rect.width > 0)
                  .map((rect) => Math.round(rect.top));
                return new Set(tops).size > 1;
              })
              .map((name) => name.textContent);
            // The names wider than the line on their own, with the separators drawn beside them.
            const probe = document.createElement('span');
            probe.style.cssText = 'position: absolute; visibility: hidden; white-space: nowrap';
            value.appendChild(probe);
            const wide = names
              .filter((name) => {
                probe.textContent = (name.closest('.br-path-piece') ?? name).textContent;
                return probe.getBoundingClientRect().width > value.clientWidth + 0.5;
              })
              .map((name) => name.textContent);
            probe.remove();
            // Each name (its `<bdi>`) and each separator in document order, drawn after the one
            // before it: left to right on the same line, or on a later line.
            const leaves: { text: string | null; left: number; right: number; top: number }[] = [];
            const nodes = document.createTreeWalker(
              value,
              NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT
            );
            for (let node = nodes.nextNode(); node; node = nodes.nextNode()) {
              const isName = node.nodeName === 'BDI';
              const isSeparator =
                node.nodeType === Node.TEXT_NODE && !node.parentElement?.closest('bdi');
              if (!isName && !isSeparator) continue;
              range.selectNodeContents(node);
              const rect = range.getBoundingClientRect();
              leaves.push({
                text: node.textContent,
                left: rect.left,
                right: rect.right,
                top: rect.top,
              });
            }
            const misplaced: string[] = [];
            for (let i = 1; i < leaves.length; i++) {
              const [before, after] = [leaves[i - 1], leaves[i]];
              const sameLine = Math.abs(after.top - before.top) < 4;
              if (sameLine ? after.left < before.right - 0.5 : after.top < before.top)
                misplaced.push(`"${after.text}" drawn before "${before.text}"`);
            }
            // What a selection of the whole drawn path copies, line breaks and all.
            const selection = getSelection()!;
            const whole = document.createRange();
            whole.selectNodeContents(value);
            selection.removeAllRanges();
            selection.addRange(whole);
            const copied = selection.toString();
            selection.removeAllRanges();
            const style = getComputedStyle(value);
            return {
              text: value.textContent,
              family: style.fontFamily,
              wordBreak: style.wordBreak,
              breaks,
              split,
              wide,
              misplaced,
              copied,
              right: Math.max(...chars.map((c) => c.right)),
              boxRight: value.getBoundingClientRect().right,
            };
          })
        );
        expect(drawn).toHaveLength(2);
        for (const path of drawn) {
          expect(path.text).toBe(folder);
          expect(path.family).not.toMatch(/mono/i);
          expect(path.wordBreak).toBe('normal');
          expect(path.wide, 'every name fits a line by itself').toEqual([]);
          expect(path.breaks.length, 'it needed more than one line').toBeGreaterThan(0);
          for (const at of path.breaks) expect(at, `a break at "${at}"`).toMatch(/^[\\/][^\\/]$/);
          expect(path.split, 'no name split inside itself').toEqual([]);
          expect(path.misplaced, 'names and separators in the order written').toEqual([]);
          expect(path.copied, 'a selection copies the exact path, nothing added').toBe(folder);
          expect(path.right, 'every line ends inside the card').toBeLessThanOrEqual(
            path.boxRight + 0.5
          );
        }
      } finally {
        await tab.close();
      }
    }
  );

  /**
   * The approval shows the exact folder being granted, and a model chooses it. A name that starts
   * with a space begins its piece, and so a line of the piece's own (an atomic box), where a
   * collapsible space is dropped: "/Users/me/ .ssh" was drawn and copied as "/Users/me/.ssh",
   * another folder than the one the decision grants. A name of spaces alone lost all of them
   * ("/tmp//x"), and a run of spaces inside a name drew as one. `textContent` keeps every one of
   * them, so only what is drawn and what a selection copies show the loss.
   */
  it('draws and copies a folder-access approval’s paths with every space they are written with', async (ctx) => {
    if (!browser) return ctx.skip();
    const folder = '/Users/me/ .ssh';
    const files = [folder, '/Volumes/share/ Lab/data', '/tmp/ /x', '/Users/me/two  spaces/x'];
    const preview = {
      kind: 'folderAccess',
      folder,
      access: 'Read-only',
      files,
      descendants: true,
      onceDescendants: false,
      actionId: 'action-1',
    } as unknown as Extract<ToolPreview, { kind: 'folderAccess' }>;
    // `folderAccessLifetime()` reads `window.appConfig`; this file renders in node.
    const scope = globalThis as unknown as { window?: unknown };
    scope.window = {};
    let markup = '';
    try {
      markup = renderToStaticMarkup(<FolderAccessDetails preview={preview} />);
    } finally {
      delete scope.window;
    }
    const tab = await open(
      `<style>.font-mono { font-family: ui-monospace, Menlo, Consolas, monospace; }</style>` +
        `<div style="width:${APPROVAL_WIDTH}px"><div class="br-action-card">${markup}</div></div>`
    );
    try {
      const drawn = await tab.evaluate(() =>
        [...document.querySelectorAll<HTMLElement>('[data-path]')].map((value) => {
          const selection = getSelection()!;
          const whole = document.createRange();
          whole.selectNodeContents(value);
          selection.removeAllRanges();
          selection.addRange(whole);
          const copied = selection.toString();
          selection.removeAllRanges();
          return {
            path: value.dataset.path,
            text: value.textContent,
            innerText: value.innerText,
            copied,
          };
        })
      );
      expect(drawn.map((value) => value.path)).toEqual([folder, ...files]);
      for (const value of drawn) {
        expect(value.text).toBe(value.path);
        expect(value.innerText, `"${value.path}" drawn as written`).toBe(value.path);
        expect(value.copied, `"${value.path}" copied as written`).toBe(value.path);
      }
    } finally {
      await tab.close();
    }
  });

  it('plays the entrance for a card that arrives live and not for one that mounts at rest', async () => {
    if (!browser) return;
    const card = `<div class="br-action-card br-enter">Run Shell?</div>`;
    const live = await open(card);
    const still = await open(`<div data-motion-still="">${card}</div>`);
    try {
      const nameOf = (page: typeof live) =>
        page.evaluate(
          () => getComputedStyle(document.querySelector('.br-action-card')!).animationName
        );
      expect(await nameOf(live)).toBe('br-enter');
      expect(await nameOf(still)).toBe('none');
    } finally {
      await live.close();
      await still.close();
    }
  });

  it('draws the artifact card across the 760 column on the fill: a 32px tile, the title over its kind, no shadow', async () => {
    if (!browser) return;
    const tab = await open(
      renderToStaticMarkup(<MCPUIResourceRenderer content={artifact} onOpenArtifact={() => {}} />)
    );
    try {
      const m = await tab.evaluate(() => {
        const card = document.querySelector('.br-artifact-card') as HTMLElement;
        const style = getComputedStyle(card);
        const box = card.getBoundingClientRect();
        const tileNode = card.querySelector('.br-artifact-card-tile')!;
        const tile = tileNode.getBoundingClientRect();
        const lines = [...card.querySelectorAll('.block')].map((node) =>
          node.getBoundingClientRect()
        );
        return {
          width: box.width,
          radius: style.borderTopLeftRadius,
          border: `${style.borderTopWidth} ${style.borderTopStyle}`,
          borderColor: style.borderTopColor,
          ground: style.backgroundColor,
          shadow: style.boxShadow,
          tile: { width: tile.width, height: tile.height },
          tileGround: getComputedStyle(tileNode).backgroundColor,
          titleAboveKind: lines.length === 2 && lines[0].bottom <= lines[1].top,
          kind: card.getAttribute('data-artifact-kind'),
          kindText: card.querySelectorAll('.block')[1]?.textContent,
        };
      });
      expect(m.width).toBe(COLUMN);
      expect(m.radius).toBe('6px');
      expect(m.border).toBe('1px solid');
      expect(m.borderColor).toBe('rgba(0, 0, 0, 0)');
      expect(m.ground).toBe('rgb(244, 244, 242)');
      expect(m.shadow).toBe('none');
      expect(m.tile).toEqual({ width: 32, height: 32 });
      // A fill never sits on a fill: the tile steps back to the page ground.
      expect(m.tileGround).toBe('rgb(255, 255, 255)');
      expect(m.titleAboveKind).toBe(true);
      expect(m.kind).toBe('figure');
      expect(m.kindText).toBe('Figure');
    } finally {
      await tab.close();
    }
  });

  it('steps the artifact card to the strong fill on hover and draws the row focus on a Tab', async () => {
    if (!browser) return;
    const tab = await open(
      renderToStaticMarkup(<MCPUIResourceRenderer content={artifact} onOpenArtifact={() => {}} />)
    );
    try {
      const ground = () =>
        tab.evaluate(
          () => getComputedStyle(document.querySelector('.br-artifact-card')!).backgroundColor
        );
      expect(await ground()).toBe('rgb(244, 244, 242)');
      await tab.hover('.br-artifact-card');
      await tab.waitForTimeout(200);
      expect(await ground()).toBe('rgb(234, 234, 230)');

      await tab.mouse.move(900, 500);
      await tab.keyboard.press('Tab');
      // The ground transitions (95ms), so read it once it has settled.
      await tab.waitForTimeout(200);
      const focus = await tab.evaluate(() => {
        const style = getComputedStyle(document.querySelector('.br-artifact-card')!);
        return { ground: style.backgroundColor, shadow: style.boxShadow };
      });
      expect(focus.ground).toBe('rgb(224, 224, 220)');
      expect(focus.shadow).toContain('inset');
      expect(focus.shadow).toContain('2px');
    } finally {
      await tab.close();
    }
  });
});
