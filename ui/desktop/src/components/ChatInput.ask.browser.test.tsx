// @vitest-environment node
/**
 * The answers above the composer, measured in Chromium with the app's own stylesheet: the real
 * `ChatInput`, the real question block and the real pane between them. With no question open the
 * composer is what it was; with one, the card stays where it is and the transcript never moves while
 * the person types. What the parts do is `ChatInput.ask.test.tsx`.
 *
 * `ASK_SHOTS_DIR=<folder>` also writes a picture of every scene.
 */
import { mkdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type Page } from 'playwright';
import postcss from 'postcss';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { fontScale } from '../../vite-plugins/fontScale.mjs';

const SRC = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const require = createRequire(import.meta.url);
const SHOTS = process.env.ASK_SHOTS_DIR;

/** What needs a daemon, replaced by path. Everything drawn is real. */
const API = `module.exports = Object.create(new Proxy({}, { get: (_, name) => name === '__esModule' ? true : async () => ({ data: null }) }));`;
const STUBS: Record<string, string> = {
  api: API,
  dictationApi: API,
  ConfigContext: `export const useConfig = () => ({ getProviders: async () => [], read: async () => null, providersList: [], extensionsList: [] });`,
  ModelAndProviderContext: `export const useModelAndProvider = () => ({ currentModel: 'model', currentProvider: 'openai', modelConfigStatus: 'ready', currentModelSupportsVision: true, currentModelSupportedInputMimeTypes: null, getCurrentModelAndProvider: async () => ({ model: 'model', provider: 'openai' }) });`,
  useDiverge: `export const useDiverge = () => ({ diverge() {} });`,
  userAction: `export const USER_ACTION_REFUSAL_MARKER = 'x'; export const userActionHeaders = async () => ({});`,
  liveContextWindow: `export const liveContextWindow = async () => null;`,
  toolsLists: `export const useToolsLists = () => ({ shown: null, clearQueries() {} }); export const ToolsListPanel = () => null;`,
  useSkillCatalog: `export const useSkillCatalog = () => ({});`,
  ModelEffortChip: `export const ModelEffortChip = () => null;`,
  useSessionWorkingDir: `export const useSessionWorkingDir = () => ({ workingDir: '/work/cohort', setWorkingDir() {}, locked: true });`,
  MentionPopover: `export default () => null;`,
  useDictationComposer: `const control = { key: 'k', available: true, activity: 'idle', holdsComposer: false, press() {}, stop() {}, cancel() {}, handleKeyDown: () => false, noteInterest() {} }; export const dictationContext = () => ''; export const useDictationComposer = () => control;`,
  useBoundProviderTier: `export const readResolvedProviderTier = async () => 'public'; export const useBoundProviderTier = () => 'public';`,
  chatStreamStore: `export const isRunningState = (state) => state !== 'idle';`,
  ChatCrewAccessBar: `export const useCrewComposerHold = () => null;`,
  DecisionComposer: `export const DecisionComposer = () => null; export const DECISION_CHAT_PLACEHOLDER = ''; export const settleDecisionQuestion = async () => {};`,
};

const ENTRY = `
  import { createRoot } from 'react-dom/client';
  import ChatInput from './ChatInput';
  import { AskBlock } from '../a2ui/ask/AskBlock';
  import { useNewAskPane } from '../a2ui/askPane';
  import { useAnswerDraft } from '../a2ui/composerDraft';
  window.electron = { platform: 'darwin', logInfo() {}, on() {}, off() {}, getPathForFile: () => '' };
  window.appConfig = { get: () => undefined };
  window.calls = [];
  const told = (name, answer) => async (...args) => { window.calls.push([name, ...args]); return answer; };
  const ask = { key: 'q', kind: 'question', title: 'Which patients next?', fields: [{
    name: 'next', label: 'Which patients next?', type: 'choice', required: true,
    options: ['Stage II', 'Stage III', 'All stages, side by side'],
  }] };
  function Pane({ state, canContinue, bare }) {
    const { editor, prompt } = useAnswerDraft('chat', undefined, true);
    const pane = useNewAskPane(!bare, 'chat', {
      prompt, answerWaiting: told('answer', 'taken'), steer: told('steer', true),
      draft: (words) => editor.current?.append(words) ?? false,
    });
    return (
      <div id="pane">
        <div id="transcript" className="mx-auto w-full max-w-measure-chat">
          <p id="words">The treated arm lives longer.</p>
          {state && <AskBlock ask={ask} state={state} host={pane?.host}
            send={(words, { values }) => state === 'waiting' ? pane.answer('q', values, words) : pane.send(words)}
            skip={() => pane.skip('q')} />}
        </div>
        <div className="biorouter-chat-composer-bar flex-shrink-0 pb-6 pt-7 bg-background-canvas">
          <div className="biorouter-chat-column mx-auto w-full max-w-measure-chat">
            <ChatInput sessionId="chat" answerEditor={editor} askPane={pane} canContinue={canContinue}
              handleSubmit={async (event) => told('send', true)(event.detail.value)}
              chatState={state === 'waiting' ? 'waitingForUserInput' : 'idle'} onStop={() => {}}
              onSteer={told('steer', true)} initialValue="" setView={() => {}} totalTokens={0}
              accumulatedInputTokens={0} accumulatedOutputTokens={0} droppedFiles={[]}
              onFilesProcessed={() => {}} messagesLength={2} toolCount={0} workingDirLocked
              onWorkingDirChange={() => {}} autoFocus={false} />
          </div>
        </div>
      </div>
    );
  }
  const root = createRoot(document.getElementById('root'));
  let turn = 0;
  window.show = (scene) => { window.calls = []; root.render(<Pane key={++turn} {...scene} />); };
`;

interface Scene {
  state?: 'open' | 'waiting';
  canContinue?: boolean;
  /** A chat where nothing can be answered. */
  bare?: boolean;
}
type Stage = Window & { calls: unknown[][]; show(scene: Scene): void };

async function bundle() {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: join(SRC, 'components') },
    bundle: true,
    write: false,
    format: 'iife',
    jsx: 'automatic',
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': '{}' },
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    logLevel: 'silent',
    plugins: [
      {
        name: 'no-daemon',
        setup(builder) {
          builder.onResolve({ filter: /\.worklet\.js\?/ }, () => ({
            path: 'worklet',
            namespace: 'stub',
          }));
          builder.onResolve({ filter: /^\./ }, ({ path }) => {
            const name = path.split('/').pop() ?? '';
            return name in STUBS ? { path: name, namespace: 'stub' } : undefined;
          });
          builder.onLoad({ filter: /.*/, namespace: 'stub' }, ({ path }) => ({
            contents: STUBS[path] ?? 'export default "";',
            loader: 'js',
          }));
        },
      },
    ],
  });
  const js = out.outputFiles[0].text;
  const { compile } = await import(require.resolve('@tailwindcss/node'));
  const { Scanner } = require('@tailwindcss/oxide');
  const compiler = await compile(readFileSync(join(SRC, 'styles/main.css'), 'utf8'), {
    base: join(SRC, 'styles'),
    onDependency() {},
  });
  const sheets = [
    'components/bottom_menu/pickers.css',
    'components/composer/composer.css',
    'a2ui/ask/ask.css',
  ].map((sheet) => readFileSync(join(SRC, sheet), 'utf8'));
  const classes = new Scanner({}).scanFiles([{ content: js, extension: 'js' }]);
  const css = [compiler.build(classes), ...sheets].join('\n');
  return { js, css: (await postcss([fontScale()]).process(css, { from: undefined })).css };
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
const browser = await launchChromium();
if (!browser) {
  // Say so out loud: a silently skipped browser test reads as a passing one.
  console.warn(
    'No Playwright Chromium build found, so the composer question tests are skipped. ' +
      'Run `npx playwright install chromium` to enable them.'
  );
}
let app = { js: '', css: '' };
beforeAll(async () => {
  if (browser) app = await bundle();
  if (SHOTS) mkdirSync(SHOTS, { recursive: true });
}, 120_000);
afterAll(async () => {
  await browser?.close();
}, 120_000);

const still = (page: Page) =>
  page.evaluate(async () => {
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    await Promise.allSettled(document.getAnimations().map((motion) => motion.finished));
  });

async function stage(width: number, mode: 'light' | 'dark' = 'light') {
  const page = await browser!.newPage({
    viewport: { width, height: 420 },
    reducedMotion: 'reduce',
  });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  // Its own made up origin, so storage works and nothing reaches the network.
  await page.route('**/*', (route) => route.abort());
  await page.route('https://ask.test/**', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: `<!doctype html><html class="${mode}"><head><style>${app.css}
        body { margin: 0 }
        #pane { height: 420px; display: flex; flex-direction: column; background: var(--background-canvas) }
        #transcript { flex: 1; display: flex; flex-direction: column; justify-content: flex-end; gap: 16px }
        #pane > * { padding-inline: 28px; box-sizing: border-box }
      </style></head><body><div id="root"></div></body></html>`,
    })
  );
  await page.goto('https://ask.test/');
  await page.addScriptTag({ content: app.js });
  return {
    page,
    errors,
    async show(scene: Scene, name?: string) {
      await page.evaluate((it) => (window as unknown as Stage).show(it), scene);
      await page.waitForSelector('[data-testid="chat-input"]');
      await page.mouse.move(2, 2);
      await still(page);
      if (SHOTS && name)
        await page.screenshot({ path: join(SHOTS, `${name}-${width}-${mode}.png`) });
    },
    /** Where things stand, in CSS pixels. */
    places: () =>
      page.evaluate(() => {
        const box = (selector: string) => {
          const rect = document.querySelector(selector)?.getBoundingClientRect();
          return rect && { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right };
        };
        return {
          words: box('#words')!,
          answers: box('.br-answer-chips'),
          card: box('.biorouter-composer-card')!,
        };
      }),
    calls: () => page.evaluate(() => (window as unknown as Stage).calls),
    focused: () =>
      page.evaluate(() => {
        const at = document.activeElement;
        return at instanceof HTMLTextAreaElement ? 'field' : at?.textContent;
      }),
  };
}

const WIDTHS = [360, 760, 1180];

describe.skipIf(!browser)('answers above the composer', () => {
  it.each(WIDTHS.flatMap((width) => [[width, 'light'] as const, [width, 'dark'] as const]))(
    'is the same to the pixel at %ipx in %s when nothing is asked',
    async (width, mode) => {
      const { page, show } = await stage(width, mode);
      await show({ bare: true });
      const without = await page.screenshot();
      await show({}, 'nothing-asked');
      expect((await page.screenshot()).equals(without)).toBe(true);
      await page.close();
    }
  );

  it.each(WIDTHS)('keeps the card and the transcript in place at %ipx', async (width) => {
    const { page, show, places, errors } = await stage(width);
    await show({});
    const { card } = await places();
    for (const [name, scene] of [
      ['open', { state: 'open' }],
      ['waiting', { state: 'waiting' }],
      ['continue', { canContinue: true }],
    ] as const) {
      await show(scene, name);
      const rest = await places();
      expect(rest.card, name).toEqual(card);
      // Above the card, on its own edge, with air between that a fill can be seen against.
      expect(rest.card.top - rest.answers!.bottom, name).toBe(8);
      expect(rest.answers!.left, name).toBe(card.left);
      expect(rest.answers!.right, name).toBeLessThanOrEqual(card.right);
      expect(rest.words.bottom, name).toBeLessThan(rest.answers!.top);

      await page.locator('[data-testid="chat-input"]').fill('N');
      await still(page);
      expect(await places(), `${name}, typing`).toEqual(rest);
      expect(await page.locator('.br-answer-chips').isVisible(), name).toBe(false);
      await page.locator('[data-testid="chat-input"]').fill('');
      await still(page);
      expect(await page.locator('.br-answer-chips').isVisible(), name).toBe(true);
    }
    expect(errors).toEqual([]);
    await page.close();
  });

  it('is worked from the keyboard, and typing on an answer types in the field', async () => {
    const { page, show, focused, calls } = await stage(760);
    const keys = page.keyboard;
    await show({ state: 'open' });
    await page.focus('[data-testid="chat-input"]');
    await keys.press('ArrowUp');
    await expect.poll(focused).toBe('Stage II');
    await keys.press('ArrowLeft');
    await expect.poll(focused).toBe('Skip');
    await keys.press('ArrowLeft');
    await expect.poll(focused).toBe('All stages, side by side');
    await keys.press('ArrowDown');
    await expect.poll(focused).toBe('field');
    // Past the `+`, the row is one stop: the answer last used.
    await keys.press('Shift+Tab');
    await keys.press('Shift+Tab');
    await expect.poll(focused).toBe('All stages, side by side');
    await page.focus('[data-testid="chat-input"]');
    await keys.press('ArrowUp');
    await keys.type('Neither');
    await expect.poll(() => page.inputValue('[data-testid="chat-input"]')).toBe('Neither');
    await keys.press('ControlOrMeta+A');
    await keys.press('Backspace');
    await page.waitForSelector('.br-answer-chips');
    await keys.press('ArrowUp');
    await expect.poll(focused).not.toBe('field');
    await page.waitForTimeout(320);
    await keys.press('1');
    await expect.poll(calls).toEqual([['send', 'Stage II']]);
    await expect.poll(focused).toBe('field');
    await page.close();
  });

  it('answers the agent that waits with typed words, and draws no work while it waits', async () => {
    const { page, show, focused, calls } = await stage(760);
    await show({ state: 'waiting' });
    const look = (selector: string) =>
      page.locator(selector).evaluate((node) => getComputedStyle(node).backgroundColor);
    // Stop rests on the same quiet fill as an answer.
    expect(await look('[data-testid="chat-stop-button"]')).toBe(
      await look('.br-answer-chips button:first-child')
    );
    expect(await page.locator('.biorouter-composer-card[data-working]').count()).toBe(0);
    await page.locator('[data-testid="chat-input"]').fill('No');
    await page.keyboard.press('Enter');
    await expect.poll(calls).toEqual([
      ['steer', 'No'],
      ['answer', 'q', null],
    ]);
    await expect.poll(focused).toBe('field');
    await page.close();
  });
});

// Chromium writes nothing of its own for Alt+Enter, so only a real keyboard shows what it does.
describe.skipIf(!browser)('a new line', () => {
  it.each(['Shift+Enter', 'Alt+Enter'])('%s breaks the line at the caret', async (chord) => {
    const { page, show, calls } = await stage(760);
    const field = page.locator('[data-testid="chat-input"]');
    const caret = () =>
      field.evaluate((node) => {
        const { selectionStart, selectionEnd } = node as HTMLTextAreaElement;
        return [selectionStart, selectionEnd];
      });
    await show({});
    await field.focus();
    await page.keyboard.type('abcd');
    await page.keyboard.press('ArrowLeft');
    await page.keyboard.press('ArrowLeft');
    await page.keyboard.press(chord);
    await expect.poll(() => field.inputValue()).toBe('ab\ncd');
    await still(page);
    expect(await caret()).toEqual([3, 3]);

    // Over a selection it takes its place, and one undo brings the words back.
    await page.keyboard.press('Shift+ArrowRight');
    await page.keyboard.press(chord);
    await expect.poll(() => field.inputValue()).toBe('ab\n\nd');
    await page.keyboard.press('ControlOrMeta+Z');
    await expect.poll(() => field.inputValue()).toBe('ab\ncd');
    expect(await calls()).toEqual([]);
    await page.close();
  });
});
