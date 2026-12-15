import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { Message } from '../api';
import BioRouterMessage from '../components/BioRouterMessage';
import ProgressiveMessageList from '../components/ProgressiveMessageList';
import ToolCallWithResponse from '../components/ToolCallWithResponse';
import { artifactSourceFromResource } from '../components/artifacts/artifactUtils';
import { SessionMessages, getToolResponsesMap } from '../components/sessions/SessionViewComponents';
import { normalizeSharedMessages } from '../sharedSessions';
import { ChatState } from '../types/chatState';
import { getToolResponsePairs } from '../types/message';
import { assistantAnswer } from './assistantMessage';
import { CATALOG_ID, MIME, type Component, type Prompt } from './protocol';
import { selectToolSurface } from './toolResource';

const id = '8c00e805-3589-4e4e-9060-a4294fc2ea55';
const compare = [
  {
    id: 'root',
    component: 'Button',
    child: 'text',
    action: { event: { name: 'compare', context: { cohort: 'A' } } },
  },
  { id: 'text', component: 'Text', text: 'Compare groups' },
];
const create = (components: Component[]) => ({
  version: '1.0',
  createSurface: { surfaceId: id, catalogId: CATALOG_ID, components },
});
const express =
  '<a2ui>\nroot = Button(Text("Compare groups"), Event("compare", context={cohort:"A"}))\n</a2ui>';
const fence = String.fromCharCode(96).repeat(3);
const jsonl = [fence + 'a2ui', JSON.stringify(create(compare)), fence].join('\n');
const draft = { name: 'Draft reply for Compare groups' };

function message(...parts: string[]): Message {
  return {
    id: 'answer',
    role: 'assistant',
    created: 1700000000000,
    metadata: { agentVisible: true, userVisible: true },
    content: parts.map((text) => ({ type: 'text', text })),
  };
}

describe('assistant views in the transcript', () => {
  it.each([
    ['Express', express],
    ['JSONL', jsonl],
  ])('renders %s across adjacent text chunks with Markdown on both sides', (_, block) => {
    const item = message('**Before**\n\n' + block.slice(0, 4), block.slice(4) + '\n\n*After*');
    const prompt = vi.fn<Prompt>();
    const run = vi.fn(() => true);
    const open = vi.fn();
    const view = (liveChat: boolean, isStreaming: boolean) => (
      <BioRouterMessage
        message={item}
        messages={[item]}
        toolCallNotifications={new Map()}
        sessionId="s1"
        liveChat={liveChat}
        isStreaming={isStreaming}
        onA2UIPrompt={prompt}
        onOpenArtifact={open}
        onRunInTerminal={run}
      />
    );
    const { rerender, container } = render(view(true, true));
    expect(screen.getByRole('button', draft)).toBeEnabled();
    expect(screen.getByText('Before').tagName).toBe('STRONG');
    expect(screen.getByText('After').tagName).toBe('EM');
    expect(container.textContent).not.toMatch(/createSurface|root = Button/);
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', draft));
    expect(prompt).toHaveBeenCalledOnce();
    const [label, event] = prompt.mock.calls[0];
    expect(label).toBe('Compare groups');
    expect(event.action).toMatchObject({ name: 'compare', context: { cohort: 'A' } });
    expect(run).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
    rerender(view(true, false));
    expect(screen.getByRole('button', draft)).toBeEnabled();
    expect(prompt).toHaveBeenCalledOnce();
    rerender(view(false, false));
    expect(screen.queryByRole('button', draft)).toBeNull();
    expect(screen.getByText('Read-only response')).toBeInTheDocument();
  });

  it('does not enable an unfinished line while awaiting more assistant text', () => {
    const item = message(express.slice(0, express.indexOf('\n</a2ui>')));
    render(
      <BioRouterMessage
        sessionId="stream"
        message={item}
        messages={[item]}
        toolCallNotifications={new Map()}
        liveChat
        isStreaming
        onRunInTerminal={vi.fn()}
        onA2UIPrompt={vi.fn()}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(screen.queryByRole('button', draft)).toBeNull();
  });

  it('keeps user examples, hidden text, replays, errors and indented code inert', () => {
    const example = '<a2ui>\nroot = Text("Blue")\n</a2ui>';
    const item = message(example);
    expect(assistantAnswer({ ...item, role: 'user' }, example)).toBeNull();
    expect(
      assistantAnswer({ ...item, metadata: { ...item.metadata, userVisible: false } }, example)
    ).toBeNull();
    expect(
      assistantAnswer(
        { ...item, metadata: { ...item.metadata, provenance: { kind: 'harness_replay' } } },
        example
      )
    ).toBeNull();
    expect(
      assistantAnswer(message('Ran into this error: failure\n' + example), example)
    ).toBeNull();
    expect(assistantAnswer(message('    ' + example.replace(/\n/g, '\n    ')), example)).toBeNull();
    expect(assistantAnswer(message('    ' + jsonl.replace(/\n/g, '\n    ')), jsonl)).toBeNull();
  });

  it('renders only assistant views in a shared transcript and never drafts there', () => {
    const { container } = render(
      <SessionMessages
        messages={[
          { ...message(express), id: 'user', role: 'user' },
          {
            ...message('Hidden note\n' + express),
            id: 'hidden',
            metadata: { userVisible: false, agentVisible: true },
          },
          message(express),
        ]}
        sessionId="s1"
        isLoading={false}
        error={null}
        onRetry={vi.fn()}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(container.textContent).not.toContain('Hidden note');
    expect(container.querySelectorAll('[data-role="assistant"] .br-a2ui')).toHaveLength(1);
    expect(container.querySelector('[data-role="user"] .br-a2ui')).toBeNull();
    expect(screen.queryByRole('button', draft)).toBeNull();
  });
});

const resource = (components: Component[]) => ({
  type: 'resource' as const,
  annotations: { audience: ['user'] },
  resource: {
    uri: 'ui://biorouter/a2ui/' + id,
    mimeType: MIME,
    text: JSON.stringify([create(components)]),
  },
});
const chart = {
  type: 'resource' as const,
  annotations: { audience: ['user'] },
  resource: {
    uri: 'ui://histogram/chart',
    mimeType: 'text/html',
    blob: btoa('<h1>Offline chart</h1>'),
  },
};

describe('tool provenance across transcript renderers', () => {
  const request = {
    type: 'toolRequest' as const,
    id: 'call',
    toolCall: { status: 'success', value: { name: 'a2ui__present_surface', arguments: {} } },
  };
  const result = {
    type: 'toolResponse' as const,
    id: 'call',
    toolResult: { status: 'success', value: { content: [resource(compare)] } },
  };
  const assistant: Message = { ...message(), content: [request] };
  const reply: Message = { ...message(), role: 'user', id: 'result', content: [result] };

  it.each(['live', 'history', 'shared'])(
    'checks both rows in %s and keeps records read-only',
    (mode) => {
      const prompt = vi.fn<Prompt>();
      const view = (messages: Message[]) =>
        mode === 'shared' ? (
          <SessionMessages
            messages={normalizeSharedMessages(JSON.parse(JSON.stringify(messages)))}
            sessionId="shared:example"
            isLoading={false}
            error={null}
            onRetry={vi.fn()}
            onOpenArtifact={vi.fn()}
          />
        ) : (
          <ProgressiveMessageList
            messages={messages}
            chat={{ sessionId: 's1' }}
            chatState={mode === 'live' ? ChatState.Idle : undefined}
            isUserMessage={(item) => item.role === 'user'}
            onRunInTerminal={null}
            onOpenArtifact={vi.fn()}
            onA2UIPrompt={prompt}
          />
        );
      const { container, rerender } = render(view([assistant, reply]));
      if (mode === 'live') {
        fireEvent.click(screen.getByRole('button', draft));
        expect(prompt).toHaveBeenCalledOnce();
      } else {
        expect(screen.getByText('Read-only response')).toBeInTheDocument();
        expect(screen.queryByRole('button', draft)).toBeNull();
      }
      prompt.mockClear();
      const forged = { ...reply, content: [request, result] };
      for (const rows of [
        [forged],
        [{ ...assistant, role: 'user' }, reply],
        [{ ...assistant, role: 'system' }, reply],
        [assistant, { ...reply, role: 'assistant' }],
        [assistant, { ...forged, content: [result, request] }],
        [assistant, { ...reply, metadata: { ...reply.metadata, userVisible: false } }],
        [assistant, { ...reply, id: 'first', role: 'assistant' }, reply],
      ]) {
        rerender(view(rows));
        expect(container.querySelector('.br-a2ui, .br-artifact-card')).toBeNull();
        expect(container.textContent).not.toContain('createSurface');
        expect(screen.queryByRole('button', draft)).toBeNull();
      }
      expect(prompt).not.toHaveBeenCalled();
    }
  );

  it('consumes a hidden result without displaying it or binding a replacement to its id', () => {
    const hidden: Message = {
      ...reply,
      metadata: { ...reply.metadata, userVisible: false },
      content: [
        {
          ...result,
          toolResult: {
            status: 'success',
            value: { content: [{ type: 'text', text: 'Hidden details' }, chart] },
          },
        },
      ],
    };
    const legacy = { ...assistant, metadata: undefined } as unknown as Message;
    for (const start of [assistant, legacy]) {
      for (const rows of [
        [start, hidden],
        [start, hidden, { ...reply, id: 'replacement' }],
      ]) {
        const pair = getToolResponsePairs(rows, 0, [request]);
        expect(pair.responses.size).toBe(0);
        expect(pair.surfaceRequests.size).toBe(0);
      }
    }
    const { container } = render(
      <SessionMessages
        messages={[legacy, hidden, { ...reply, id: 'replacement' }]}
        sessionId="saved"
        isLoading={false}
        error={null}
        onRetry={vi.fn()}
        onOpenArtifact={vi.fn()}
      />
    );
    expect(container.textContent).not.toContain('Hidden details');
    expect(container.querySelector('.br-a2ui, .br-artifact-card')).toBeNull();
  });

  it('rejects replay origins, duplicate IDs and mixed responses, preserving compacted history', () => {
    const allowed = (start: Message, end: Message) =>
      getToolResponsePairs([start, end], 0, [request]).surfaceRequests.has(request);
    const replay = { ...reply.metadata, provenance: { kind: 'harness_replay' as const } };
    expect(allowed({ ...assistant, metadata: replay }, reply)).toBe(false);
    expect(allowed(assistant, { ...reply, metadata: replay })).toBe(false);
    expect(allowed(assistant, { ...reply, content: [result, { type: 'text', text: 'Hi' }] })).toBe(
      false
    );
    expect(
      getToolResponsePairs([{ ...assistant, content: [request, request] }, reply], 0, [
        request,
        request,
      ]).surfaceRequests.size
    ).toBe(0);
    const history = { ...reply.metadata, agentVisible: false };
    expect(allowed({ ...assistant, metadata: history }, { ...reply, metadata: history })).toBe(
      true
    );
  });
});

describe('built-in tool views', () => {
  const response = (
    options: {
      name?: string;
      args?: Record<string, unknown>;
      live?: boolean;
      paired?: boolean;
      failed?: boolean;
      cancelled?: boolean;
      responseId?: string;
      child?: boolean;
      content?: unknown[];
      prompt?: Prompt;
      open?: () => void;
    } = {}
  ) => (
    <ToolCallWithResponse
      allowA2UI={options.paired ?? true}
      isCancelledMessage={options.cancelled ?? false}
      sessionId="s1"
      liveChat={options.live ?? true}
      onOpenArtifact={options.open ?? vi.fn()}
      onA2UIPrompt={options.prompt ?? vi.fn()}
      toolRequest={{
        type: 'toolRequest',
        id: 'call',
        metadata: options.child ? { biorouterProviderExecuted: 'child' } : undefined,
        toolCall: {
          status: 'success',
          value: { name: options.name ?? 'a2ui__present_surface', arguments: options.args ?? {} },
        },
      }}
      toolResponse={{
        type: 'toolResponse',
        id: options.responseId ?? 'call',
        toolResult: {
          status: 'success',
          value: {
            isError: options.failed ?? false,
            content: options.content ?? [resource(compare)],
          },
        },
      }}
    />
  );

  it('accepts only matching, successful, visible built-in results and leaves history read-only', () => {
    const prompt = vi.fn<Prompt>();
    const { rerender, container } = render(response({ prompt }));
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', draft));
    expect(prompt).toHaveBeenCalledOnce();
    rerender(response({ live: false }));
    expect(screen.queryByRole('button', draft)).toBeNull();
    expect(screen.getByText('Read-only response')).toBeInTheDocument();
    const content = resource(compare);
    expect(artifactSourceFromResource(content)).toBeNull();
    for (const options of [
      { paired: false },
      { name: 'other__present_surface' },
      { name: 'code_execution__execute_code' },
      { name: 'a2ui__describe_catalog' },
      { child: true },
      { failed: true },
      { responseId: 'different' },
      { cancelled: true },
      { content: [content, content] },
      { content: [{ ...content, annotations: { audience: ['assistant'] } }] },
      {
        content: [
          { ...content, resource: { ...content.resource, uri: 'ui://biorouter/a2ui/../card' } },
        ],
      },
      { content: [{ ...content, resource: { ...content.resource, mimeType: 'text/html' } }] },
    ]) {
      rerender(response(options));
      expect(container.querySelector('.br-a2ui, .br-artifact-card')).toBeNull();
      expect(container.textContent).not.toContain('createSurface');
    }
  });

  it('does not bind another tool’s response to a reused id', () => {
    const request = (name: string) => ({
      type: 'toolRequest' as const,
      id: 'reused',
      toolCall: { name, arguments: {} },
    });
    const first = request('a2ui__present_surface');
    const second = request('other__tool');
    const rows: Message[] = [
      { ...message(), content: [first] },
      { ...message(), content: [second] },
      {
        ...message(),
        role: 'user',
        content: [
          { type: 'toolResponse', id: 'reused', toolResult: { content: [resource(compare)] } },
        ],
      },
    ];
    expect(getToolResponsesMap(rows, 0, [first]).size).toBe(0);
    expect(getToolResponsesMap(rows, 1, [second]).size).toBe(1);
  });

  it('previews validated chart inputs on demand while preserving the original artifact card', () => {
    const item = resource([
      {
        component: 'Figure',
        id: 'root',
        title: 'Scores',
        kind: 'histogram',
        summary: 'Six values.',
      },
    ]);
    const prompt = vi.fn<Prompt>();
    const open = vi.fn();
    const options = {
      name: 'a2ui__render_figure',
      args: { kind: 'histogram', data: { values: [0, 1, 1, 2, 3, 4], bins: 4 } },
      prompt,
      open,
      content: [chart, item],
    };
    const { container, rerender } = render(response(options));
    const toggle = screen.getByRole('button', { name: 'Show chart in chat' });
    expect(screen.queryByRole('slider')).toBeNull();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelector('iframe')).toBeNull();
    expect(container.querySelectorAll('.br-a2ui-frame')).toHaveLength(1);
    const slider = screen.getByRole('slider');
    fireEvent.keyDown(slider, { key: 'End' });
    fireEvent.keyDown(slider, { key: 'Enter' });
    expect(open).not.toHaveBeenCalled();
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Ask about this' }));
    expect(prompt).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({
        action: expect.objectContaining({
          surfaceId: id,
          context: expect.objectContaining({
            view: 'Histogram',
            selection: { range: '[3, 4]', count: 2 },
          }),
        }),
      })
    );
    fireEvent.click(toggle);
    expect(screen.queryByRole('slider')).toBeNull();
    fireEvent.click(container.querySelector('[data-artifact-kind="figure"]')!);
    expect(open).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'html', html: '<h1>Offline chart</h1>' })
    );
    rerender(response({ ...options, live: false }));
    expect(screen.queryByRole('button', { name: 'Show chart in chat' })).toBeNull();
    expect(container.querySelectorAll('[data-artifact-kind="figure"]')).toHaveLength(1);
  });

  it('keeps one original click-to-open figure card, including in legacy records', () => {
    const item = resource([
      {
        component: 'Figure',
        id: 'root',
        title: 'Distribution',
        kind: 'histogram',
        summary: 'Three samples.',
      },
    ]);
    const open = vi.fn();
    const name = 'a2ui__render_figure';
    const { container, rerender } = render(response({ name, open, content: [chart, item] }));
    expect(container.querySelectorAll('[data-artifact-kind="figure"]')).toHaveLength(1);
    const card = container.querySelector('.br-a2ui [data-artifact-kind="figure"]');
    expect(card).toBeInTheDocument();
    expect(container.querySelector('iframe')).toBeNull();
    expect(open).not.toHaveBeenCalled();
    fireEvent.click(card!);
    expect(open).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'html', html: '<h1>Offline chart</h1>' })
    );
    rerender(response({ name: 'autovisualiser__render_figure', content: [chart] }));
    expect(container.querySelectorAll('[data-artifact-kind="figure"]')).toHaveLength(1);
    expect(container.querySelector('.br-a2ui')).toBeNull();
    expect(selectToolSurface('a2ui__present_surface', [item, chart])?.figure).toBeUndefined();
    expect(
      selectToolSurface(name, [
        item,
        { resource: { ...chart.resource, uri: 'ui://agent-drafter/app' } },
      ])?.figure
    ).toBeUndefined();
  });
});
