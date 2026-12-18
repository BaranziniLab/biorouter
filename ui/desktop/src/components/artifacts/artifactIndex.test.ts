import { createElement, type ReactNode } from 'react';
import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Message } from '../../api';
import { defaultChatStreamRegistry } from '../../hooks/chatStreamStore';
import { ChatState } from '../../types/chatState';
import {
  ArtifactChatProvider,
  createArtifactIndexStore,
  useArtifactIndexStore,
  useArtifactStatus,
  useSavedArtifactChat,
} from './ArtifactChatContext';
import {
  EMPTY_ARTIFACT_INDEX,
  artifactSources,
  buildArtifactIndex,
  chatArtifactIndex,
  indexedSource,
  streamingAnswerIndex,
  type ArtifactIndex,
} from './artifactIndex';

let clock = 0;
const message = (role: 'user' | 'assistant' | 'tool', content: unknown[], visible = true) =>
  ({
    id: `m${(clock += 1)}`,
    role,
    created: clock,
    metadata: { userVisible: visible, agentVisible: true },
    content,
  }) as unknown as Message;
const said = (text: string) => message('assistant', [{ type: 'text', text }]);
const asked = (text = 'next') => message('user', [{ type: 'text', text }]);
const call = (id: string, name: string, args: unknown = {}) =>
  message('assistant', [
    { type: 'toolRequest', id, toolCall: { status: 'success', value: { name, arguments: args } } },
  ]);
const page = (html: string, meta?: Record<string, unknown>, uri = 'ui://bar/chart') => ({
  type: 'resource',
  resource: {
    uri,
    mimeType: 'text/html',
    text: html,
    ...(meta ? { _meta: { 'biorouter/artifact': meta } } : {}),
  },
});
const result = (id: string, content: unknown[], isError = false) =>
  message(
    'tool',
    [
      {
        type: 'toolResponse',
        id,
        toolResult: { status: 'success', value: { isError, content } },
      },
    ],
    false
  );

const FIGURE = 'a2ui__render_figure';
const DASHBOARD = 'a2ui__render_dashboard';
const draw = (
  callId: string,
  html: string,
  id?: string,
  { tool = FIGURE, uri, isError }: { tool?: string; uri?: string; isError?: boolean } = {}
) => [
  call(callId, tool),
  result(callId, [page(html, id ? { id, kind: 'chart', title: 'Dose' } : undefined, uri)], isError),
];
const html = (index: ArtifactIndex, key: string) => {
  const source = index.current(key)?.source();
  return source?.kind === 'html' ? source.html : undefined;
};

describe('buildArtifactIndex', () => {
  it('folds the same id into one entry, the last result current', () => {
    const messages = [
      asked(),
      ...draw('c1', '<p>one</p>', 'fig-a'),
      asked(),
      ...draw('c2', '<p>two</p>', 'fig-a'),
    ];
    const index = buildArtifactIndex(messages);
    expect(index.entries).toHaveLength(1);
    expect(index.entries[0]).toMatchObject({
      key: 'fig:fig-a',
      id: 'fig-a',
      kind: 'figure',
      title: 'Dose',
      version: 2,
      callId: 'c2',
      turn: 2,
      messageIndex: 5,
    });
    expect(html(index, 'fig:fig-a')).toBe('<p>two</p>');
    expect(index.byId('fig-a')).toBe(index.current('fig:fig-a'));
    expect(index.isCurrent('fig:fig-a', 'c1')).toBe(false);
    expect(index.isCurrent('fig:fig-a', 'c2')).toBe(true);
    expect(index.lastTurn).toBe(2);
  });

  it("reads an id from code execution and from the tool's old name, and from no other tool", () => {
    const ids = (tool: string) =>
      buildArtifactIndex(draw('c1', '<p>x</p>', 'fig-a', { tool })).entries.map((each) => each.key);
    expect(ids('code_execution__execute_code')).toEqual(['fig:fig-a']);
    expect(ids('autovisualiser__render_figure')).toEqual(['fig:fig-a']);
    expect(ids('autovisualizer__render_dashboard')).toEqual(['fig:fig-a']);
    for (const tool of ['a2ui__present_surface', 'spoke__render_figure', 'xa2ui__render_figure']) {
      expect(ids(tool)).toEqual(['call:c1']);
    }
  });

  it('ignores an id that is not one', () => {
    for (const id of ['', 'Fig-A', '-a', 'a b', 'a'.repeat(41), '../a']) {
      const index = buildArtifactIndex(draw('c1', '<p>x</p>', id));
      expect(index.entries.map((each) => each.key)).toEqual(['call:c1']);
    }
  });

  it('keeps the old version when a revision fails', () => {
    const first = draw('c1', '<p>one</p>', 'fig-a');
    const failedWithPage = draw('c2', '<p>broken</p>', 'fig-a', { isError: true });
    const refused = [
      call('c3', FIGURE),
      message(
        'tool',
        [{ type: 'toolResponse', id: 'c3', toolResult: { status: 'error', error: 'no' } }],
        false
      ),
    ];
    const index = buildArtifactIndex([...first, ...failedWithPage, ...refused]);
    expect(index.entries).toHaveLength(1);
    expect(html(index, 'fig:fig-a')).toBe('<p>one</p>');
    expect(index.current('fig:fig-a')?.version).toBe(1);
    expect(index.isCurrent('fig:fig-a', 'c1')).toBe(true);
    // A failed first try is not a version either.
    expect(buildArtifactIndex(failedWithPage).entries).toHaveLength(0);
  });

  it('folds nothing in an old chat, which has no ids', () => {
    const index = buildArtifactIndex([
      ...draw('c1', '<p>one</p>'),
      ...draw('c2', '<p>two</p>'),
      ...draw('c3', '<p>three</p>', undefined, { uri: 'ui://pie/chart' }),
    ]);
    expect(index.ordered.map((each) => each.key)).toEqual(['call:c1', 'call:c2', 'call:c3']);
    expect(index.entries.map((each) => each.key)).toEqual(['call:c3', 'call:c2', 'call:c1']);
    expect(index.ordered.every((each) => each.version === 1 && !each.id)).toBe(true);
  });

  it('keys a repeated request id and a second resource apart', () => {
    const index = buildArtifactIndex([
      call('c1', FIGURE),
      result('c1', [page('<p>one</p>'), page('<p>two</p>')]),
      call('c1', FIGURE),
      result('c1', [page('<p>three</p>')]),
    ]);
    expect(index.ordered.map((each) => each.key)).toEqual(['call:c1', 'call:c1:2', 'call:c1~2']);
  });

  it('keeps one report per address and turn, with or without ids', () => {
    const uri = 'ui://dashboard/orbit';
    const report = (callId: string, body: string, id?: string, isError = false) =>
      draw(callId, body, id, { tool: DASHBOARD, uri, isError });
    const index = buildArtifactIndex([
      asked(),
      ...report('d1', '<p>draft</p>'),
      ...report('d2', '<p>final</p>', 'fig-r'),
      ...report('d3', '<p>broken</p>', undefined, true),
      asked(),
      ...report('d4', '<p>later</p>'),
    ]);
    expect(index.ordered.map((each) => [each.key, each.kind, each.version])).toEqual([
      ['fig:fig-r', 'report', 2],
      ['call:d4', 'report', 1],
    ]);
    // A tab or a row still holding the draft finds what replaced it.
    expect(html(index, 'call:d1')).toBe('<p>final</p>');
    expect(index.isCurrent('call:d1', 'd1')).toBe(false);
    expect(index.isCurrent('fig:fig-r', 'd2')).toBe(true);
  });

  it('follows a report that takes the id of another entry', () => {
    const uri = (slug: string) => `ui://dashboard/${slug}`;
    const index = buildArtifactIndex([
      ...draw('d1', '<p>a</p>', 'fig-a', { tool: DASHBOARD, uri: uri('x') }),
      ...draw('d2', '<p>b</p>', 'fig-b', { tool: DASHBOARD, uri: uri('y') }),
      ...draw('d3', '<p>c</p>', 'fig-a', { tool: DASHBOARD, uri: uri('y') }),
      ...draw('d4', '<p>d</p>', undefined, { tool: DASHBOARD, uri: uri('x') }),
    ]);
    expect(index.entries).toHaveLength(1);
    expect(html(index, 'fig:fig-a')).toBe('<p>d</p>');
    expect(html(index, 'fig:fig-b')).toBe('<p>d</p>');
    expect(index.byId('fig-b')?.callId).toBe('d4');
  });

  it('keeps one entry per application', () => {
    const uri = 'ui://agent-drafter/dose-tool';
    const index = buildArtifactIndex([
      ...draw('a1', '<p>one</p>', undefined, { tool: 'agent_drafter__create_app', uri }),
      ...draw('a2', '<p>two</p>', undefined, { tool: 'agent_drafter__update_app', uri }),
    ]);
    expect(index.entries).toHaveLength(1);
    expect(index.entries[0]).toMatchObject({ key: 'app:dose-tool', kind: 'app', version: 2 });
  });

  it('names what a card opens by the key the chat knows it by', () => {
    const uri = 'ui://agent-drafter/dose-tool';
    const index = buildArtifactIndex([
      ...draw('a1', '<p>one</p>', undefined, { tool: 'agent_drafter__create_app', uri }),
      ...draw('a2', '<p>two</p>', undefined, { tool: 'agent_drafter__update_app', uri }),
      ...draw('f1', '<p>figure</p>'),
    ]);
    const opened = (body: string, sourceUri: string) => {
      const found = indexedSource(index, {
        kind: 'html',
        title: 'Page',
        html: body,
        sourceUri,
      });
      return found.kind === 'html' ? [found.key, found.html] : [];
    };
    // The card of an earlier build opens the application as it is now.
    expect(opened('<p>one</p>', uri)).toEqual(['app:dose-tool', '<p>two</p>']);
    expect(opened('<p>two</p>', uri)).toEqual(['app:dose-tool', '<p>two</p>']);
    expect(opened('<p>figure</p>', 'ui://bar/chart')).toEqual(['call:f1', '<p>figure</p>']);
    // What the chat does not hold, and what already has its key, open as they are.
    expect(opened('<p>other</p>', 'ui://bar/chart')).toEqual([undefined, '<p>other</p>']);
    expect(opened('<p>app</p>', 'ui://agent-drafter/unknown')).toEqual([undefined, '<p>app</p>']);
    const file = { kind: 'file', title: 'a.csv', path: '/work/a.csv' } as const;
    expect(indexedSource(index, file)).toBe(file);
  });

  it('takes no page of another tool for an application, whatever its address', () => {
    const uri = 'ui://agent-drafter/dose-tool';
    const index = buildArtifactIndex([
      ...draw('a1', '<p>one</p>', undefined, { tool: 'agent_drafter__create_app', uri }),
      ...draw('a2', '<p>two</p>', undefined, { tool: 'other__page', uri }),
      ...draw('a3', '<p>three</p>', undefined, {
        tool: 'agent_drafter__create_app',
        uri: `${uri}/extra`,
      }),
    ]);
    expect(index.ordered.map((entry) => [entry.key, entry.kind])).toEqual([
      ['app:dose-tool', 'app'],
      ['call:a2', 'figure'],
      ['call:a3', 'figure'],
    ]);
    expect(html(index, 'app:dose-tool')).toBe('<p>one</p>');
  });

  it('marks a path only the prose names, until a tool call writes it', () => {
    const named = [said('I wrote /work/report.md and [the guide](https://example.test/guide).')];
    const before = buildArtifactIndex(named, '/work');
    expect(before.current('file:/work/report.md')).toMatchObject({
      kind: 'file',
      mentionedOnly: true,
    });
    // The panel's list keeps the flag, so the existence check still asks about it...
    expect(artifactSources(before)).toEqual([
      { kind: 'file', title: 'report.md', path: '/work/report.md', mentionedOnly: true },
    ]);
    // ...and a link the assistant wrote is a page in the index, never a tab.
    expect(before.current('url:https://example.test/guide')).toMatchObject({
      kind: 'page',
      title: 'the guide',
      mentionedOnly: true,
    });

    const write = message('assistant', [
      {
        type: 'toolRequest',
        id: 'w1',
        toolCall: {
          status: 'success',
          value: {
            name: 'developer__text_editor',
            arguments: { command: 'write', path: '/work/report.md' },
          },
        },
      },
    ]);
    const wrote = message(
      'tool',
      [
        {
          type: 'toolResponse',
          id: 'w1',
          toolResult: {
            status: 'success',
            value: {
              _meta: { 'biorouter/file-preview-source': 'writer' },
              content: [{ type: 'text', text: 'ok' }],
            },
          },
        },
      ],
      false
    );
    const after = buildArtifactIndex([...named, write, wrote], '/work');
    expect(after.current('file:/work/report.md')?.mentionedOnly).toBeUndefined();
    expect(after.current('file:/work/report.md')?.messageIndex).toBe(2);
  });

  it('finds links in words, not in code, pictures or unsafe addresses', () => {
    const index = buildArtifactIndex([
      said(
        [
          'See https://a.test/x, and (https://b.test/y).',
          '`https://code.test/` ![plot](https://img.test/p.png)',
          '```\nhttps://fence.test/\n```',
          '[bad](https://user:pw@c.test/) <https://d.test/z>',
        ].join('\n')
      ),
    ]);
    expect(index.ordered.map((each) => [each.key, each.title])).toEqual([
      ['url:https://a.test/x', 'a.test'],
      ['url:https://b.test/y', 'b.test'],
      ['url:https://d.test/z', 'd.test'],
    ]);
  });

  it('gives the summary of a figure as its words', () => {
    const surface = {
      type: 'resource',
      resource: {
        uri: 'ui://biorouter/a2ui/0f8b3c52-6a1e-4d7c-9b2f-1c2d3e4f5a6b',
        mimeType: 'application/vnd.a2ui+json',
        text: JSON.stringify([
          {
            version: '1.0',
            createSurface: {
              components: [
                { id: 'root', component: 'Figure', title: 'Dose', summary: 'Six bars rise.' },
              ],
            },
          },
        ]),
      },
    };
    const index = buildArtifactIndex([
      call('c1', FIGURE),
      result('c1', [page('<p>x</p>', { id: 'fig-a', kind: 'bar', title: 'Dose' }), surface]),
    ]);
    expect(index.current('fig:fig-a')?.text()).toBe('Dose\nSix bars rise.');
  });

  it('decodes each result once while the chat grows', () => {
    const messages = [...draw('c1', '<p>one</p>', 'fig-a')];
    const first = buildArtifactIndex(messages).current('fig:fig-a')?.source();
    const again = buildArtifactIndex([...messages, said('More.')])
      .current('fig:fig-a')
      ?.source();
    expect(again).toEqual(first);
    expect(first?.kind === 'html' && again?.kind === 'html' && again.html === first.html).toBe(
      true
    );
  });
});

describe('useArtifactStatus', () => {
  it('is current with no provider', () => {
    const { result: status } = renderHook(() => useArtifactStatus('fig:fig-a', 'c1'));
    expect(status.current).toBe('current');
  });

  it('re-renders only the rows whose answer a revision changes', () => {
    const one = draw('c1', '<p>one</p>', 'fig-a');
    const store = createArtifactIndexStore(buildArtifactIndex(one));
    const wrapper = ({ children }: { children: ReactNode }) =>
      createElement(ArtifactChatProvider, { value: { index: store } }, children);
    let renders = 0;
    const { result: status } = renderHook(
      () => {
        renders += 1;
        return useArtifactStatus('fig:fig-a', 'c1');
      },
      { wrapper }
    );
    expect(status.current).toBe('current');

    const other = [...one, ...draw('c2', '<p>other</p>', 'fig-b')];
    act(() => store.set(buildArtifactIndex(other)));
    expect(renders).toBe(1);

    act(() => store.set(buildArtifactIndex([...other, ...draw('c3', '<p>two</p>', 'fig-a')])));
    expect(status.current).toBe('earlier');
    expect(renders).toBe(2);

    act(() => store.set(EMPTY_ARTIFACT_INDEX));
    expect(status.current).toBe('current');
  });
});

describe('streamingAnswerIndex', () => {
  const messages = [asked(), said('Reading `/tmp/a.js`')];

  it('is the answer being written, while a turn runs', () => {
    expect(streamingAnswerIndex(ChatState.Streaming, messages)).toBe(1);
    expect(streamingAnswerIndex(ChatState.Thinking, messages)).toBe(1);
    expect(streamingAnswerIndex(ChatState.Streaming, [asked()])).toBeUndefined();
    expect(streamingAnswerIndex(ChatState.Streaming, [])).toBeUndefined();
  });

  it('is nothing in a chat at rest or still loading', () => {
    expect(streamingAnswerIndex(ChatState.Idle, messages)).toBeUndefined();
    expect(streamingAnswerIndex(ChatState.LoadingConversation, messages)).toBeUndefined();
  });
});

describe('chatArtifactIndex', () => {
  const snapshot = {
    messages: [asked(), said('See `./out/plot.png`.'), ...draw('c1', '<p>one</p>', 'fig-a')],
    session: { id: 'chat-1', working_dir: '/work' },
    chatState: ChatState.Idle,
  };
  const holding = (held: unknown) =>
    vi
      .spyOn(defaultChatStreamRegistry, 'peekController')
      .mockImplementation((id) =>
        id === 'chat-1' && held
          ? ({ getSnapshot: () => held } as unknown as ReturnType<
              typeof defaultChatStreamRegistry.peekController
            >)
          : undefined
      );
  afterEach(() => vi.restoreAllMocks());

  it('is built from the messages this window holds, on screen or not', () => {
    holding(snapshot);
    const index = chatArtifactIndex('chat-1');
    expect(index.ordered.map((entry) => entry.key)).toEqual([
      'file:/work/out/plot.png',
      'fig:fig-a',
    ]);
    expect(index.byId('fig-a')?.title).toBe('Dose');
  });

  it('is the same one until the transcript changes', () => {
    holding(snapshot);
    const first = chatArtifactIndex('chat-1');
    expect(chatArtifactIndex('chat-1')).toBe(first);
    vi.restoreAllMocks();
    holding({ ...snapshot, messages: [...snapshot.messages, ...draw('c2', '<p>b</p>', 'fig-b')] });
    expect(chatArtifactIndex('chat-1')).not.toBe(first);
    expect(chatArtifactIndex('chat-1').byId('fig-b')).toBeDefined();
  });

  it('leaves out what an answer still being written names', () => {
    const writing = [asked(), said('Writing `/work/a.js`')];
    holding({ ...snapshot, messages: writing, chatState: ChatState.Streaming });
    expect(chatArtifactIndex('chat-1').entries).toEqual([]);
    vi.restoreAllMocks();
    holding({ ...snapshot, messages: writing });
    expect(chatArtifactIndex('chat-1').entries).toHaveLength(1);
  });

  it('is empty for a chat this window has not loaded, and loads none', () => {
    holding(null);
    const load = vi.spyOn(defaultChatStreamRegistry, 'getController');
    expect(chatArtifactIndex('chat-1')).toBe(EMPTY_ARTIFACT_INDEX);
    expect(chatArtifactIndex('nobody')).toBe(EMPTY_ARTIFACT_INDEX);
    expect(load).not.toHaveBeenCalled();
  });
});

describe('what a host provides', () => {
  it('keeps one store for its life and gives it each newer index', () => {
    const first = buildArtifactIndex(draw('c1', '<p>one</p>', 'fig-a'));
    const { result: store, rerender } = renderHook(({ index }) => useArtifactIndexStore(index), {
      initialProps: { index: first },
    });
    const held = store.current;
    const told = vi.fn();
    held.subscribe(told);
    rerender({ index: first });
    expect(told).not.toHaveBeenCalled();
    const second = buildArtifactIndex(draw('c2', '<p>two</p>', 'fig-b'));
    rerender({ index: second });
    expect(store.current).toBe(held);
    expect(held.get()).toBe(second);
    expect(told).toHaveBeenCalledTimes(1);
  });

  it('gives a saved chat its index and nothing to repair with', () => {
    const messages = [
      ...draw('c1', '<p>one</p>', 'fig-a'),
      ...draw('c2', '<p>two</p>', 'fig-a'),
      said('See `./plot.png`.'),
    ];
    const { result: chat, rerender } = renderHook(() => useSavedArtifactChat(messages, '/work'));
    const value = chat.current;
    expect(value.onRenderError).toBeUndefined();
    expect(value.index.get().isCurrent('fig:fig-a', 'c1')).toBe(false);
    expect(value.index.get().current('file:/work/plot.png')).toBeDefined();
    rerender();
    expect(chat.current).toBe(value);
  });
});
