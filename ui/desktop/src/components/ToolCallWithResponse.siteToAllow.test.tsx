import { readFileSync } from 'node:fs';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { ToolRequestMessageContent, ToolResponseMessageContent } from '../types/message';
import { ToolCallRows } from './ToolCallRows';
import ToolCallWithResponse from './ToolCallWithResponse';

const SITE_ACCESS_REQUIRED = 'Site access was required';

/** What the agent is told, written by the side panel's tools and by the browser's. */
const SENTENCE =
  "The person has not allowed this site for this chat's model yet. They can press Allow above the page.";
const BROWSER = `Biorouter Browser could not do that: ${SENTENCE}\nTab p-1`;

const request = (name: string, args: object = {}, id = 'call') =>
  ({
    type: 'toolRequest',
    id,
    toolCall: { status: 'success', value: { name, arguments: args } },
  }) as ToolRequestMessageContent;
const answer = (text: string, isError = true, id = 'call', meta?: object) =>
  ({
    type: 'toolResponse',
    id,
    toolResult: {
      status: 'success',
      value: { content: [{ type: 'text', text }], isError, ...(meta ? { _meta: meta } : {}) },
    },
  }) as unknown as ToolResponseMessageContent;

const row = (
  name: string,
  response: ToolResponseMessageContent,
  live: boolean,
  toolRequest = request(name)
) => (
  <ToolCallWithResponse
    sessionId="chat"
    isCancelledMessage={false}
    toolRequest={toolRequest}
    toolResponse={response}
    turnActive={live}
    liveChat={live}
    onOpenArtifact={() => {}}
  />
);
const glyph = (within: Element) =>
  within.querySelector('[data-tool-glyph]')!.querySelector('svg')!.getAttribute('class') ?? '';

/** The failed glyph's own name, whichever shape the icons draw it in. */
const FAILED = /(?:circle|square)-x\b/;

describe('a call on a site the person has not allowed yet', () => {
  it.each([
    ['in a live chat', true],
    ['after a reload', false],
  ])('records the site access refusal: %s', (_, live) => {
    for (const [name, text] of [
      ['workspace__workspace_read_panel', SENTENCE],
      ['browser__browser_snapshot', BROWSER],
      ['mcp__biorouter__browser__browser_snapshot', BROWSER],
    ]) {
      const { container, unmount } = render(row(name, answer(text), live));
      const head = screen.getByRole('button', { name: new RegExp(SITE_ACCESS_REQUIRED) });
      expect(head.closest('[data-tone]')?.getAttribute('data-tone')).not.toBe('danger');
      expect(glyph(container)).not.toMatch(FAILED);
      expect(container).not.toHaveTextContent(/fail/i);
      expect(screen.getByLabelText('Tool status: site access required')).toBeInTheDocument();
      fireEvent.click(head);
      expect(container).not.toHaveTextContent('Press Allow above the page');
      expect(container).not.toHaveTextContent('Waiting for you to allow this site');
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
      unmount();
    }
  });

  it('keeps the recorded refusal when chat becomes idle and an unrelated turn starts', () => {
    const response = answer(SENTENCE);
    const name = 'workspace__workspace_read_panel';
    const transcript = (active: boolean, laterTurn = false) => (
      <>
        {row(name, response, active)}
        {laterTurn &&
          row(
            'developer__shell',
            answer('done', false, 'other'),
            active,
            request('developer__shell', { command: 'ls' }, 'other')
          )}
      </>
    );
    const { rerender } = render(transcript(true));
    const head = screen.getByRole('button', { name: new RegExp(SITE_ACCESS_REQUIRED) });
    fireEvent.click(head);
    rerender(transcript(false));
    expect(screen.getByLabelText('Tool status: site access required')).toBeInTheDocument();
    rerender(transcript(true, true));
    expect(screen.getAllByText(SITE_ACCESS_REQUIRED)).toHaveLength(1);
    expect(screen.getByText(/did not have permission to read this site/)).toBeInTheDocument();
    expect(screen.queryByLabelText('Tool status: waiting')).not.toBeInTheDocument();
    expect(screen.queryByText(/Press Allow above the page/)).not.toBeInTheDocument();
  });

  it('is told apart from every other refusal, and from another tool’s words', () => {
    for (const [name, text] of [
      ['workspace__workspace_read_panel', 'The side panel is closed.'],
      [
        'workspace__workspace_read_panel',
        "The person chose not to let this chat's model read this site. Go on without it.",
      ],
      ['browser__browser_click', `Biorouter Browser could not do that: covered by "${SENTENCE}"`],
      ['acme__read_page', SENTENCE],
    ]) {
      const { container, unmount } = render(row(name, answer(text), false));
      expect(container).not.toHaveTextContent(SITE_ACCESS_REQUIRED);
      expect(glyph(container)).toMatch(FAILED);
      unmount();
    }
  });

  it('says so between the reads a block folds', () => {
    const view = (id: string) =>
      request('developer__text_editor', { command: 'view', path: `${id}.ts` }, id);
    const calls = [
      view('a'),
      view('b'),
      request('workspace__workspace_read_panel', {}, 'panel'),
      view('c'),
      view('d'),
    ];
    const responses = new Map(
      calls.map(({ id }) => [
        id,
        id === 'panel' ? answer(SENTENCE, true, id) : answer('text', false, id),
      ])
    );
    const { container } = render(
      <ToolCallRows
        toolRequests={calls}
        toolResponses={responses}
        turnActive={false}
        renderCall={(call) => row('', responses.get(call.id)!, false, call)}
      />
    );
    expect(
      [...container.querySelectorAll('.br-transcript-row-label')].map((label) => label.textContent)
    ).toEqual(['Explored', SITE_ACCESS_REQUIRED, 'Explored']);
  });

  it('says so among the calls a script made', () => {
    const { container } = render(
      row(
        'code_execution__execute_code',
        answer('done', false, 'call', {
          'biorouter/tool-calls': [
            {
              tool: 'workspace__workspace_read_panel',
              args: '{}',
              status: 'error',
              error: SENTENCE,
            },
            { tool: 'developer__shell', args: '{"command":"ls"}', status: 'error', error: 'No' },
          ],
        }),
        false
      )
    );
    fireEvent.click(container.querySelector('button.br-transcript-row-head')!);
    const [waiting, other] = [...container.querySelectorAll('.br-transcript-row')].slice(1);
    expect(waiting).toHaveTextContent(SITE_ACCESS_REQUIRED);
    expect(glyph(waiting)).not.toMatch(FAILED);
    expect(other).toHaveTextContent('Failed to run ls');
    expect(glyph(other)).toMatch(FAILED);
  });

  // The words are the daemon's and the browser's own: neither may change without this row.
  it('reads the sentence both of them write', () => {
    const source = (path: string) => readFileSync(`${__dirname}/${path}`, 'utf8');
    expect(source('../browser/agent/driver.ts')).toContain(`"${SENTENCE}"`);
    expect(source('../../../../crates/biorouter/src/agents/panel_context.rs')).toContain(
      `SITE_NOT_ALLOWED: &str = "${SENTENCE}"`
    );
    expect(source('../../../../crates/biorouter/src/agents/browser_extension.rs')).toContain(
      '"Biorouter Browser could not do that: {detail}"'
    );
  });
});
