// @vitest-environment node
/**
 * A Waiting to join row, measured in a real layout engine (Q3-53).
 *
 * jsdom lays nothing out, so the component tests can only say which cell holds what. The defect
 * this file exists for was geometry: an expired row put "Invitation expired · Invite again…"
 * (about 204px) beside the username in a 208px row, and a `minmax(0, 1fr) auto` grid left
 * `@crew_gina` a column 0px wide, one letter per line. Every assertion in the suite passed.
 *
 * The real `AttentionSections` is rendered to markup (react-dom/server) and laid out in Chromium
 * with the real `crew-app.css` and `sidebar/crew-sidebar.css`, at the app's font stacks and text
 * sizes, inside the docked or overlaid 260px Crew column and a narrower stress case.
 * Tailwind does not run here. The utilities the row uses are written out at the values from
 * `main.css`. An unknown class fails the suite so a new layout utility cannot slip in unmeasured.
 */
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { renderToStaticMarkup } from 'react-dom/server';
import { chromium, type Browser, type Page } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type { Snapshot } from '../crewApi';
import { CrewControllerProvider } from '../state/CrewControllerContext';
import { AttentionSections } from './AttentionSections';
import { makeController, makeSnapshot } from './sidebarTestUtils';

const crewDir = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const STYLESHEETS = ['crew-app.css', 'sidebar/crew-sidebar.css'];

// The docked column has a 10px end gutter. The overlay gives that space to the row.
const widths = [
  { name: 'docked', viewport: 1440, column: 260, row: 234 },
  { name: 'overlay', viewport: 800, column: 260, row: 244 },
  { name: 'original 208px regression', viewport: 800, column: 224, row: 208 },
];

/** `main.css`'s font stacks and the text roles the row uses. */
const TOKENS = `:root {
  --font-body: 'Schibsted Grotesk', 'Helvetica Neue', Arial, sans-serif;
  --font-mono: 'JetBrains Mono', ui-monospace, Menlo, Consolas, monospace;
  --text-secondary: 14px;
  --text-supporting: 12px;
  --row-height: 32px;
  --radius-element: 8px;
  --sidebar-border: rgb(200, 200, 200);
  --dur-fast-min: 80ms;
  --ease-out: cubic-bezier(0.24, 1, 0.4, 1);
}
body { margin: 0; font: 14px/20px var(--font-body); }
* { box-sizing: border-box; }
p, h2 { margin: 0; }
button { margin: 0; border: 0; font: inherit; background: none; }`;

/**
 * The Tailwind utilities that move a box, at `main.css`'s values (spacing 4px; text-label 14/20
 * 500; text-secondary 14/20; text-supporting 12/16; text-caps 12/16 500 0.04em;
 * control-sm 28px).
 */
const UTILITIES: Record<string, string> = {
  flex: 'display: flex',
  'inline-flex': 'display: inline-flex',
  'flex-col': 'flex-direction: column',
  'items-center': 'align-items: center',
  'items-start': 'align-items: flex-start',
  'justify-center': 'justify-content: center',
  'gap-1': 'gap: 4px',
  'gap-1.5': 'gap: 6px',
  'px-2': 'padding-inline: 8px',
  'py-1.5': 'padding-block: 6px',
  'mt-0.5': 'margin-top: 2px',
  'size-3': 'width: 12px; height: 12px',
  'shrink-0': 'flex-shrink: 0',
  'whitespace-nowrap': 'white-space: nowrap',
  'h-control-sm': 'height: 28px',
  'tabular-nums': 'font-variant-numeric: tabular-nums',
  'font-mono': 'font-family: var(--font-mono)',
  'text-label': 'font-size: 14px; line-height: 20px; font-weight: 500',
  'text-secondary': 'font-size: 14px; line-height: 20px; font-weight: 400',
  'text-supporting': 'font-size: 12px; line-height: 16px; font-weight: 400',
  'text-caps':
    'font-size: 12px; line-height: 16px; font-weight: 500; letter-spacing: 0.04em; text-transform: uppercase',
  'sr-only':
    'position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border-width: 0',
};

/** Classes that only paint, or only act on something this row does not contain. */
const PAINT_ONLY = [
  /^crew-sidebar/,
  /^(bg|text-text|rounded)-/,
  /^(transition|cursor|tint|biorouter-focus|no-drag|lucide)/,
  /^(active|disabled|hover|focus-visible):/,
  /^\[&/,
  // The compact button's rung class sizes only a glyph that carries no size of its own
  // (`main.css`, `.br-button-xs`); this row's glyph is `size-3`, so it moves nothing here.
  /^br-button-xs$/,
  // The filled button's ground and its hover step (main.css, R-27): backgrounds only.
  /^br-fill-(rest|hover)$/,
];

const escapeClass = (name: string) => name.replace(/[.:[\]&]/g, (c) => `\\${c}`);
const UTILITY_CSS = Object.entries(UTILITIES)
  .map(([name, rule]) => `.${escapeClass(name)} { ${rule}; }`)
  .join('\n');

type Join = NonNullable<Snapshot['pending_joins']>[number];

function markup(joins: Join[]): string {
  const controller = makeController({ snapshot: makeSnapshot({ pending_joins: joins }) });
  return renderToStaticMarkup(
    <CrewControllerProvider controller={controller}>
      <AttentionSections />
    </CrewControllerProvider>
  );
}

/** Every class the markup carries that neither the table nor the paint-only list accounts for. */
function unmeasuredClasses(html: string): string[] {
  const names = new Set<string>();
  for (const match of html.matchAll(/class="([^"]*)"/g)) {
    for (const name of match[1]
      .replace(/&amp;/g, '&')
      .replace(/&#x27;/g, "'")
      .split(/\s+/)) {
      if (name) names.add(name);
    }
  }
  return [...names].filter(
    (name) => !(name in UTILITIES) && !PAINT_ONLY.some((pattern) => pattern.test(name))
  );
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

interface Box {
  top: number;
  bottom: number;
  left: number;
  right: number;
  width: number;
  height: number;
}

interface RowGeometry {
  head: Box;
  handle: Box;
  /** How many lines the username's text takes: one rect per line of an inline box. */
  handleLines: number;
  name: Box;
  state: string | null;
  action: Box | null;
  /** The button's text is wider than its box: it would be cut. */
  actionCut: boolean;
}

const EPSILON = 0.5;

let browser: Browser | null = null;
let css = '';

beforeAll(async () => {
  browser = await launchChromium();
  if (!browser) {
    console.warn(
      'No Chromium found (Playwright’s or Google Chrome) — skipping the Waiting to join row ' +
        'geometry tests. Run `npx playwright install chromium` to enable them.'
    );
  }
  css = STYLESHEETS.map((path) => readFileSync(resolve(crewDir, path), 'utf8')).join('\n');
}, 120_000);

afterAll(async () => {
  await browser?.close();
}, 120_000);

describe.each(widths)('Waiting to join ($name, Q3-53)', ({ viewport, column, row: rowWidth }) => {
  async function layOut(joins: Join[]): Promise<Record<string, RowGeometry>> {
    const html = markup(joins);
    expect(unmeasuredClasses(html), 'a class with no measured rule').toEqual([]);
    const tab: Page = await browser!.newPage({ viewport: { width: viewport, height: 900 } });
    try {
      await tab.setContent(
        '<!doctype html><html><head><style>' +
          TOKENS +
          UTILITY_CSS +
          css +
          `</style></head><body><div class="crew-sidebar-nav" style="width: ${column}px"><div class="crew-sidebar-scroll">` +
          html +
          '</div></div></body></html>'
      );
      return await tab.evaluate(() => {
        const box = (el: Element): Box => {
          const r = el.getBoundingClientRect();
          return {
            top: r.top,
            bottom: r.bottom,
            left: r.left,
            right: r.right,
            width: r.width,
            height: r.height,
          };
        };
        const out: Record<string, RowGeometry> = {};
        for (const row of Array.from(document.querySelectorAll('[data-crew-waiting]'))) {
          const handle = row.querySelector('[data-crew-waiting-handle]')!;
          const username = handle.querySelector('[data-person-part="username"]')!;
          const action = row.querySelector('.crew-sidebar-waiting-action');
          const button = action?.querySelector('button') ?? null;
          out[(row as HTMLElement).dataset.crewWaiting!] = {
            head: box(row.querySelector('.crew-sidebar-waiting-head')!),
            handle: box(handle),
            handleLines: username.getClientRects().length,
            name: box(row.querySelector('[data-crew-waiting-name]')!),
            state:
              row.querySelector<HTMLElement>('[data-crew-waiting-state]')?.dataset
                .crewWaitingState ?? null,
            action: action ? box(action) : null,
            actionCut: button ? button.scrollWidth > button.clientWidth : false,
          };
        }
        return out;
      });
    } finally {
      await tab.close();
    }
  }

  /** The username is whole on one line, and the button — if any — sits clear of it, uncut. */
  function expectUnsqueezed(row: RowGeometry, what: string) {
    expect(row.head.width, `${what}: row width`).toBeCloseTo(rowWidth, 0);
    expect(row.handleLines, `${what}: lines the username takes`).toBe(1);
    // The name and state have the whole row to themselves, under the username.
    expect(row.name.width, `${what}: name line width`).toBeCloseTo(rowWidth, 0);
    expect(row.name.top, `${what}: name line under the username`).toBeGreaterThanOrEqual(
      row.handle.bottom - EPSILON
    );
    if (!row.action) return;
    expect(row.action.height, `${what}: button height`).toBe(28);
    expect(row.actionCut, `${what}: button text cut`).toBe(false);
    expect(row.action.right, `${what}: button inside the row`).toBeLessThanOrEqual(
      row.head.right + EPSILON
    );
    const beside = row.action.left >= row.handle.right - EPSILON;
    const below = row.action.top >= row.handle.bottom - EPSILON;
    expect(beside || below, `${what}: button overlaps the username`).toBe(true);
  }

  it('keeps @crew_gina whole in every state, with only a button beside it', async (ctx) => {
    if (!browser) return ctx.skip();
    const rows = await layOut([
      { username: 'crew_gina', full_name: 'Gina Rossi', expired: true },
      {
        username: 'crew_gina2',
        full_name: 'Gina Rossi',
        approved: true,
        mismatched_attempts: 1,
      },
      { username: 'crew_gina3', full_name: 'Gina Rossi', approved: true },
      { username: 'crew_gina4', full_name: 'Gina Rossi' },
    ]);
    expect(rows.crew_gina.state).toBe('expired');
    expect(rows.crew_gina2.state).toBe('code-entered');
    expect(rows.crew_gina3.state).toBe('code-entered');
    expect(rows.crew_gina4.state).toBe('invited');
    for (const [username, row] of Object.entries(rows)) expectUnsqueezed(row, username);
    // A short username keeps its button beside it, on the first line.
    for (const username of ['crew_gina', 'crew_gina2', 'crew_gina4']) {
      const row = rows[username];
      expect(row.action, `${username}: has a button`).not.toBeNull();
      expect(row.action!.top, `${username}: button on the first line`).toBeLessThan(
        row.handle.bottom
      );
    }
    // A code entered with nothing to fix has no button at all.
    expect(rows.crew_gina3.action).toBeNull();
  });

  it('drops the button below a username too wide to share the line, never squeezing it', async (ctx) => {
    if (!browser) return ctx.skip();
    const rows = await layOut([
      // Fits the row alone, but not beside Invite again… or Let in….
      { username: 'crew_gina_rossi_lab01', full_name: 'Gina Rossi', expired: true },
      { username: 'crew_gina_rossi_lab02', full_name: 'Gina Rossi' },
    ]);
    for (const [username, row] of Object.entries(rows)) {
      expectUnsqueezed(row, username);
      expect(row.action!.top, `${username}: button below`).toBeGreaterThanOrEqual(
        row.handle.bottom - EPSILON
      );
    }
  });

  it('gives a username wider than the row the whole row, and wraps only then', async (ctx) => {
    if (!browser) return ctx.skip();
    const username = 'crew_gina_rossi_structural_biology_core';
    const rows = await layOut([{ username, full_name: 'Gina Rossi', expired: true }]);
    const row = rows[username];
    expect(row.handle.width).toBeCloseTo(rowWidth, 0);
    expect(row.handleLines).toBe(2);
    expect(row.actionCut).toBe(false);
    expect(row.action!.top).toBeGreaterThanOrEqual(row.handle.bottom - EPSILON);
  });
});
