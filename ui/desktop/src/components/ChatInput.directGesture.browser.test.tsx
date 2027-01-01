// @vitest-environment node
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium, type Browser, type LaunchOptions } from 'playwright';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const components = dirname(fileURLToPath(import.meta.url));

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
  import ChatInput, { takeDirectComposerSubmit } from './ChatInput';
  window.electron = { platform: 'darwin', logInfo() {}, on() {}, off() {}, getPathForFile: () => '' };
  window.appConfig = { get: () => undefined };
  window.sent = [];
  const editor = { current: null };
  window.requestSubmit = (text) => editor.current?.requestSubmit(text);
  window.mountComposer = ({ seed = '', file = false } = {}) => {
    const droppedFiles = file
      ? [{ id: 'csv', path: '/work/example.csv', name: 'example.csv', type: 'text/csv', isImage: false }]
      : [];
    createRoot(document.getElementById('root')).render(
      <ChatInput sessionId="chat" answerEditor={editor} initialValue={seed} droppedFiles={droppedFiles}
        handleSubmit={async (event) => {
          const direct = takeDirectComposerSubmit(event);
          window.sent.push([event.detail.value, direct, takeDirectComposerSubmit(event)]);
          return true;
        }}
        chatState="idle" onStop={() => {}} setView={() => {}} totalTokens={0}
        accumulatedInputTokens={0} accumulatedOutputTokens={0} onFilesProcessed={() => {}}
        messagesLength={2} toolCount={0} workingDirLocked onWorkingDirChange={() => {}} autoFocus={false} />
    );
  };
`;

type Scene = { seed?: string; file?: boolean };
type Stage = Window & {
  sent: Array<[string, boolean, boolean]>;
  mountComposer(scene: Scene): void;
  requestSubmit(text: string): boolean;
};

async function bundle() {
  const out = await build({
    stdin: { contents: ENTRY, loader: 'tsx', resolveDir: components },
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
  return out.outputFiles[0].text;
}

const launchChromium = async (): Promise<Browser | null> => {
  const channels: LaunchOptions['channel'][] = [undefined, 'chromium', 'chrome'];
  for (const channel of channels) {
    try {
      return await chromium.launch({ channel, args: ['--use-mock-keychain'] });
    } catch {
      // try the next build
    }
  }
  return null;
};
const browser = await launchChromium();
if (!browser) {
  console.warn(
    'Could not launch Playwright Chromium or Google Chrome. Run npx playwright install chromium to enable this test.'
  );
}
let bundleSource: string;
beforeAll(async () => {
  if (browser) bundleSource = await bundle();
}, 120_000);
afterAll(async () => {
  await browser?.close();
});

describe.skipIf(!browser)('direct composer submission', () => {
  const message = 'Review the report';
  type Send = 'enter' | 'click' | 'request' | 'synthetic click';
  const scenarios: Array<{
    name: string;
    scene?: Scene;
    edit?: 'native' | 'synthetic';
    send: Send;
    expected: Stage['sent'];
  }> = [
    {
      name: 'admits fresh text sent by Enter',
      edit: 'native',
      send: 'enter',
      expected: [[message, true, false]],
    },
    {
      name: 'admits fresh text sent by clicking Send',
      edit: 'native',
      send: 'click',
      expected: [[message, true, false]],
    },
    {
      name: 'denies a programmatic requestSubmit of freshly typed text',
      edit: 'native',
      send: 'request',
      expected: [[message, false, false]],
    },
    {
      name: 'denies script activation of Send',
      edit: 'native',
      send: 'synthetic click',
      expected: [[message, false, false]],
    },
    {
      name: 'denies synthetic text even with a native send',
      edit: 'synthetic',
      send: 'enter',
      expected: [[message, false, false]],
    },
    {
      name: 'denies a prefilled draft even with a native send',
      scene: { seed: message },
      send: 'click',
      expected: [[message, false, false]],
    },
    {
      name: 'denies a message with a file path',
      scene: { file: true },
      edit: 'native',
      send: 'enter',
      expected: [[`${message} /work/example.csv`, false, false]],
    },
    { name: 'ignores an empty native send', send: 'enter', expected: [] },
  ];

  it.each(scenarios)('$name', async ({ scene = {}, edit, send, expected }) => {
    const page = await browser!.newPage({ serviceWorkers: 'block' });
    try {
      await page.route('**/*', (route) => route.abort());
      await page.route('https://composer.test/', (route) =>
        route.fulfill({ contentType: 'text/html', body: '<!doctype html><div id="root"></div>' })
      );
      await page.goto('https://composer.test/');
      await page.addScriptTag({ content: bundleSource });
      await page.evaluate((scene) => (window as unknown as Stage).mountComposer(scene), scene);

      const field = page.getByTestId('chat-input');
      if (edit === 'native') await field.pressSequentially(message);
      if (edit === 'synthetic') {
        await field.evaluate((element, text) => {
          Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(
            element,
            text
          );
          element.dispatchEvent(new InputEvent('input', { bubbles: true }));
        }, message);
      }
      const button = page.getByRole('button', { name: 'Send message' });
      if (send === 'enter') await field.press('Enter');
      if (send === 'click') await button.click();
      if (send === 'synthetic click')
        await button.evaluate((element) => (element as HTMLButtonElement).click());
      if (send === 'request') {
        expect(
          await page.evaluate((text) => (window as unknown as Stage).requestSubmit(text), message)
        ).toBe(true);
      }

      expect(await page.evaluate(() => (window as unknown as Stage).sent)).toEqual(expected);
    } finally {
      await page.close();
    }
  });
});
