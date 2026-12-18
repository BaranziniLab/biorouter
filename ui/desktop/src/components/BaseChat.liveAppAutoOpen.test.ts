import { readFileSync } from 'node:fs';
import * as ts from 'typescript';
import { describe, expect, it, vi } from 'vitest';
import type { Message } from '../api';
import { ChatState } from '../types/chatState';
import { createArtifactRenderRepairMessage, getTextContent } from '../types/message';
import * as BaseChat from './BaseChat';
import { buildArtifactIndex, indexedSource, type ArtifactIndex } from './artifacts/artifactIndex';
import type { ArtifactSource } from './artifacts/artifactTypes';
import { artifactSourceFromResource } from './artifacts/artifactUtils';

const source = readFileSync(`${process.cwd()}/src/components/BaseChat.tsx`, 'utf8');
const tree = ts.createSourceFile(
  'BaseChat.tsx',
  source,
  ts.ScriptTarget.Latest,
  true,
  ts.ScriptKind.TSX
);

function descendants(node: ts.Node, predicate: (node: ts.Node) => boolean): ts.Node[] {
  const found: ts.Node[] = [];
  const visit = (candidate: ts.Node) => {
    if (predicate(candidate)) found.push(candidate);
    ts.forEachChild(candidate, visit);
  };
  visit(node);
  return found;
}

/** The one hook of `name` whose callback calls `marker`, as BaseChat has it. */
function callbackOf(name: string, marker: string): ts.Node {
  const found = descendants(
    tree,
    (node) =>
      ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === name
  ).flatMap((node) => {
    const [callback] = (node as ts.CallExpression).arguments;
    const calls = descendants(
      callback,
      (candidate) =>
        ts.isCallExpression(candidate) &&
        ts.isIdentifier(candidate.expression) &&
        candidate.expression.text === marker
    );
    return calls.length > 0 ? [callback] : [];
  });
  if (found.length !== 1) throw new Error(`Expected one ${name} that calls ${marker}`);
  return found[0];
}

const autoOpen = callbackOf('useEffect', 'decideArtifactAutoOpen').getText(tree);
const repair = callbackOf('useCallback', 'artifactToRepair').getText(tree);
const submitRepair = callbackOf('useCallback', 'submitSystemMessage').getText(tree);

function executeSource(code: string, bindings: Record<string, unknown>): unknown {
  const js = ts.transpileModule(code, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText;
  return new Function(...Object.keys(bindings), js)(...Object.values(bindings));
}

const liveApp: ArtifactSource = {
  kind: 'externalUrl',
  title: 'Queue workbench',
  url: 'http://127.0.0.1:64005/apps/qa/',
};
function card(
  uri = 'ui://agent-drafter/qa',
  html = '<main>Rebuilt queue workbench with new controls</main>'
): ArtifactSource {
  const artifact = artifactSourceFromResource({
    type: 'resource',
    resource: { uri, mimeType: 'text/html', blob: btoa(html) },
  });
  if (!artifact) throw new Error('Fixture resource should produce an artifact');
  return artifact;
}

let made = 0;
const message = (role: 'user' | 'assistant' | 'tool', content: unknown[], visible = true) =>
  ({
    id: `m${(made += 1)}`,
    role,
    created: made,
    metadata: { userVisible: visible, agentVisible: true },
    content,
  }) as unknown as Message;
const asked = (text = 'next') => message('user', [{ type: 'text', text }]);
const said = (text: string) => message('assistant', [{ type: 'text', text }]);
const gave = (tool: string, uri: string, html: string, meta?: Record<string, unknown>) => {
  const id = `c${(made += 1)}`;
  return [
    message('assistant', [
      {
        type: 'toolRequest',
        id,
        toolCall: { status: 'success', value: { name: tool, arguments: {} } },
      },
    ]),
    message(
      'tool',
      [
        {
          type: 'toolResponse',
          id,
          toolResult: {
            status: 'success',
            value: {
              isError: false,
              content: [
                {
                  type: 'resource',
                  resource: {
                    uri,
                    mimeType: 'text/html',
                    text: html,
                    ...(meta ? { _meta: { 'biorouter/artifact': meta } } : {}),
                  },
                },
              ],
            },
          },
        },
      ],
      false
    ),
  ];
};
const builtApp = (id: string, html = `<main>${id}</main>`) =>
  gave('agent_drafter__build_app', `ui://agent-drafter/${id}`, html);
const figure = (title: string, id?: string) =>
  gave('a2ui__render_figure', 'ui://bar/chart', `<p>${title}</p>`, { title, kind: 'bar', id });

/** A chat that has loaded, and then goes on. */
function harness(
  loaded: Message[] = [],
  options: { chatState?: ChatState; current?: ArtifactSource } = {}
) {
  const state = {
    messages: loaded,
    chatState: options.chatState ?? ChatState.Streaming,
    session: { message_count: loaded.length },
    presentedArtifact: options.current ?? null,
    artifactIndex: undefined as unknown as ArtifactIndex,
    lastAgentActiveAtRef: { current: 0 },
    artifactInitialScanDoneRef: { current: false },
    knownArtifactKeysRef: { current: new Set<string>() },
    handleOpenArtifact: vi.fn(),
  };
  const run = () => {
    state.artifactIndex = buildArtifactIndex(state.messages, '/work');
    executeSource(`(${autoOpen})();`, {
      ...state,
      appsToOpen: BaseChat.appsToOpen,
      decideArtifactAutoOpen: BaseChat.decideArtifactAutoOpen,
      keepCurrentLiveAppPreview: BaseChat.keepCurrentLiveAppPreview,
      shouldAutoRepairArtifact: BaseChat.shouldAutoRepairArtifact,
    });
  };
  const add = (...more: Message[]) => {
    state.messages = [...state.messages, ...more];
    run();
  };
  const opened = () =>
    state.handleOpenArtifact.mock.calls.map(([source]) => (source as { key?: string }).key);
  run();
  return { state, run, add, opened };
}

// Executes the parsed production effects with synthetic React state. This is not GUI evidence.
describe('what opens the side panel by itself (actual-effect static harness)', () => {
  it('opens an app the chat has just built', () => {
    const { add, opened, state } = harness([asked()]);
    add(...builtApp('dose'));
    expect(opened()).toEqual(['app:dose']);
    expect(state.handleOpenArtifact.mock.calls[0][0]).toMatchObject({
      kind: 'html',
      sourceUri: 'ui://agent-drafter/dose',
    });
  });

  it('opens it in the tab its card opens', () => {
    const html = '<main>dose</main>';
    const { add, opened, state } = harness([asked()]);
    add(...builtApp('dose', html));
    const clicked = indexedSource(state.artifactIndex, card('ui://agent-drafter/dose', html));
    expect([(clicked as { key?: string }).key]).toEqual(opened());
    expect(source).toContain('useOpenFromTranscript(artifactIndexStore, handleOpenArtifact)');
  });

  it('opens nothing for a figure, a report, a file, a folder or a website', () => {
    const { add, opened } = harness([asked()]);
    add(...figure('Dose', 'fig-a'));
    add(...figure('No id'));
    add(...gave('a2ui__render_dashboard', 'ui://dashboard/dose', '<p>report</p>'));
    add(...gave('other__page', 'ui://anything/else', '<p>page</p>'));
    add(...gave('other__page', 'https://example.com/', ''));
    add(...gave('other__page', 'file:///work/report.html', '<p>Report</p>'));
    add(
      said('Wrote /work/report.docx, /work/data.xlsx, /work/debug.log and /work/out/.'),
      said('Read https://example.com/docs first.')
    );
    expect(opened()).toEqual([]);
  });

  it('opens nothing when a saved chat is opened, whatever it holds', () => {
    const saved = [
      asked(),
      ...builtApp('dose'),
      ...figure('Dose', 'fig-a'),
      said('Wrote /work/report.docx.'),
    ];
    const { run, opened, state } = harness(saved, { chatState: ChatState.Idle });
    state.chatState = ChatState.LoadingConversation;
    run();
    state.chatState = ChatState.Idle;
    run();
    expect(opened()).toEqual([]);
  });

  it('opens nothing while the messages of a saved chat are still to come', () => {
    const { state, add, opened } = harness([], { chatState: ChatState.LoadingConversation });
    state.artifactInitialScanDoneRef.current = false;
    state.session = { message_count: 4 };
    add();
    add(asked(), ...builtApp('dose'));
    state.chatState = ChatState.Idle;
    add(said('Done.'));
    expect(opened()).toEqual([]);
  });

  it('opens nothing that arrives while no turn runs, then or later', () => {
    const { state, add, opened } = harness([asked()], { chatState: ChatState.Idle });
    add(...builtApp('dose'));
    state.chatState = ChatState.Streaming;
    add(said('More.'));
    expect(opened()).toEqual([]);
  });

  it('opens an app once for a turn: closed, it stays closed until the next message', () => {
    const { add, opened } = harness([asked()]);
    add(...builtApp('dose', '<p>one</p>'));
    add(...builtApp('dose', '<p>two</p>'));
    expect(opened()).toEqual(['app:dose']);
    add(asked('Make it wider.'), ...builtApp('dose', '<p>three</p>'));
    expect(opened()).toEqual(['app:dose', 'app:dose']);
  });

  it('leaves an app already live in the panel where it is', () => {
    const { add, opened, state } = harness([asked()], { current: liveApp });
    add(...builtApp('qa'));
    expect(opened()).toEqual([]);
    // Closed afterwards, it does not come back by itself.
    state.presentedArtifact = null;
    add(said('Done.'));
    expect(opened()).toEqual([]);
  });

  it.each([
    ['a file', { kind: 'file', title: 'report.docx', path: '/work/report.docx' }],
    ['a remote same-path URL', { ...liveApp, url: 'https://example.com/apps/qa/' }],
    ['another local app', { ...liveApp, url: 'http://127.0.0.1:64005/apps/other/' }],
    ['an unrelated local route', { ...liveApp, url: 'http://127.0.0.1:64005/other/qa/' }],
    ['a selected static card', card()],
  ] as [string, ArtifactSource][])('opens a new app beside %s', (_name, current) => {
    const { add, opened } = harness([asked()], { current });
    add(...builtApp('qa'));
    expect(opened()).toEqual(['app:qa']);
  });

  it('opens the newest of two apps that arrive together', () => {
    const { add, opened, state } = harness([asked()], { current: liveApp });
    add(...builtApp('dose'), ...builtApp('queue'), ...builtApp('qa'));
    expect(opened()).toEqual(['app:queue']);
    expect([...state.knownArtifactKeysRef.current]).toEqual([
      'app:dose@1',
      'app:queue@1',
      'app:qa@1',
    ]);
  });
});

describe('a figure that fails to draw (actual-callback static harness)', () => {
  function chat(messages: Message[], chatState = ChatState.Streaming) {
    const state = {
      chatState,
      lastAgentActiveAtRef: { current: 0 },
      pendingArtifactRenderFeedbackRef: { current: null as Message | null },
      reportedArtifactRenderErrorsRef: { current: new Set<string>() },
      refuseWhileCrewHeld: () => false,
      submitSystemMessage: vi.fn(),
      presentedArtifact: null as ArtifactSource | null,
      artifactIndexRef: { current: buildArtifactIndex(messages) },
    };
    const report = (error: Record<string, unknown>) =>
      executeSource(`(${repair})(error);`, {
        ...state,
        error: { message: 'boom', ...error },
        artifactToRepair: BaseChat.artifactToRepair,
        artifactRepairMessage: BaseChat.artifactRepairMessage,
        submitArtifactRepairMessage: executeSource(`return (${submitRepair});`, {
          ...state,
          ChatState,
          shouldAutoRepairArtifact: BaseChat.shouldAutoRepairArtifact,
        }),
      });
    /** What the agent is asked, at once or when the turn ends. */
    const sent = () =>
      state.pendingArtifactRenderFeedbackRef.current ??
      state.submitSystemMessage.mock.calls[0]?.[0];
    return { state, report, sent };
  }

  it('sends nothing for an old one scrolled into view during a turn', () => {
    const messages = [asked(), ...figure('Dose', 'fig-old'), ...figure('Old plot'), asked()];
    const index = buildArtifactIndex(messages);
    const { state, report, sent } = chat(messages);
    for (const entry of index.entries) {
      const row = { artifactTitle: entry.title, artifactKey: entry.key, callId: entry.callId };
      report(row);
      report({ artifactTitle: entry.title });
      // The same, with the old figure open in the side panel.
      state.presentedArtifact = entry.source();
      report({ artifactTitle: entry.title });
      state.presentedArtifact = null;
    }
    expect(sent()).toBeUndefined();
    expect(state.reportedArtifactRenderErrorsRef.current.size).toBe(0);
  });

  it('asks for one the turn made, once, and by its id', () => {
    const { state, report, sent } = chat([asked(), ...figure('Dose', 'fig-a')]);
    report({ artifactTitle: 'Dose', artifactKey: 'fig:fig-a' });
    expect(getTextContent(sent())).toMatch(/Render it again with id "fig-a"\.$/);
    expect(sent().metadata).toEqual({ userVisible: false, agentVisible: true });
    state.pendingArtifactRenderFeedbackRef.current = null;
    report({ artifactTitle: 'Dose', artifactKey: 'fig:fig-a', message: 'another' });
    expect(sent()).toBeUndefined();
  });

  it('keeps today’s words for a figure with no id', () => {
    const { report, sent } = chat([asked(), ...figure('Dose')]);
    report({ artifactTitle: 'Dose' });
    const error = { artifactTitle: 'Dose', message: 'boom' };
    expect(getTextContent(sent())).toBe(getTextContent(createArtifactRenderRepairMessage(error)));
  });

  it('sends nothing once the chat has been quiet, and may still ask in a later turn', () => {
    const { state, report, sent } = chat([asked(), ...figure('Dose', 'fig-a')], ChatState.Idle);
    report({ artifactTitle: 'Dose', artifactKey: 'fig:fig-a' });
    expect(sent()).toBeUndefined();
    state.chatState = ChatState.Streaming;
    report({ artifactTitle: 'Dose', artifactKey: 'fig:fig-a' });
    expect(sent()).toBeDefined();
  });
});

describe('what a resource becomes', () => {
  it('retains the exact resource URI when decoding the HTML card', () => {
    const artifact = card();
    expect(artifact.kind).toBe('html');
    expect(Reflect.get(artifact, 'sourceUri')).toBe('ui://agent-drafter/qa');
    expect(artifact.kind === 'html' && artifact.html).toBe(
      '<main>Rebuilt queue workbench with new controls</main>'
    );
  });

  it('also retains resource identity for text-backed HTML', () => {
    const artifact = artifactSourceFromResource({
      type: 'resource',
      resource: {
        uri: 'ui://agent-drafter/text-backed',
        mimeType: 'text/html',
        text: '<main>Text-backed resource</main>',
      },
    });
    expect(artifact).toMatchObject({
      kind: 'html',
      html: '<main>Text-backed resource</main>',
      sourceUri: 'ui://agent-drafter/text-backed',
    });
  });

  it.each([
    'file://remote.test/work/report.txt',
    'file:///work/report.txt?',
    'file:///work/report.txt#L2',
    'file:///work/subdir/../report.txt',
    'file:///work/%2e%2e/report.txt',
    'file:///work/report%2Fname.txt',
    'file:///work/report%ZZ.txt',
    'file:////work/report.txt',
  ])('rejects an unsafe file resource URI: %s', (uri) => {
    expect(
      artifactSourceFromResource({
        type: 'resource',
        resource: { uri, mimeType: 'text/html', text: '<p>Untrusted bytes</p>' },
      })
    ).toBeNull();
  });
});
