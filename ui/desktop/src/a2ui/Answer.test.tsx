import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { testAskPane } from '../test/askPane';
import { A2UIAnswer, A2UIResource, figureSurface } from './Answer';
import { MAX_BYTES } from './data';
import { MAX_SURFACES } from './engine';
import { CATALOG_ID, VERSION } from './protocol';

const renderText = (text: string) => <span>{text}</span>;
const base = { surfaceId: 'example', catalogId: CATALOG_ID };
const create = (component: Record<string, unknown>) =>
  JSON.stringify({
    version: VERSION,
    createSurface: { ...base, components: [{ id: 'root', ...component }] },
  });
const textView = create({ component: 'Text', text: 'First view' });
const field = create({ component: 'TextField', label: 'Series', value: 'Blue' });
const fence = (source: string) => '```a2ui\n' + source + '\n```\n';

describe('A2UIAnswer', () => {
  it('shows a verbatim standalone question once when the card is complete', () => {
    const heading = 'Keep the original counts?';
    const prose = `The backup is available.\r\n\r\n${heading}\r\n\r\n`;
    const body = `<a2ui>\nroot = Question("${heading}", ["Keep", "Replace"])\n`;
    const draw = (text: string) => <A2UIAnswer text={text} renderText={renderText} />;
    const { container, rerender } = render(draw(prose + body));
    expect(container.textContent).toContain(heading);
    rerender(draw(prose + body + '</a2ui>'));
    expect(container.textContent).toContain('The backup is available.');
    expect(container.textContent?.split(heading)).toHaveLength(2);
    expect(screen.getByText(heading)).toHaveClass('br-ask-title');
    rerender(draw(heading + '\n' + body + '</a2ui>'));
    expect(container.textContent?.split(heading)).toHaveLength(2);
    expect(screen.getByText(heading)).toHaveClass('br-ask-title');
  });

  it.each([
    'Open https://example.org?',
    'Contact a@example.org?',
    'Use $$x^2$$?',
    'A &amp; B?',
    'Area (m&sup2;)?',
  ])('preserves a matching paragraph with Markdown formatting (%s)', (heading) => {
    const view = `<a2ui>\nroot = Question("${heading}", ["Yes", "No"])\n</a2ui>`;
    const renderMarkdown = vi.fn(renderText);
    render(<A2UIAnswer text={heading + '\n' + view} renderText={renderMarkdown} />);
    expect(renderMarkdown.mock.calls[0][0]).toBe(heading + '\n');
  });

  it.each([
    'Before proceeding, keep the original counts?',
    'Check the backup first.\nKeep the original counts?',
    '    Keep the original counts?',
    '**Keep the original counts?**',
  ])('preserves distinct or formatted prose before a question (%s)', (words) => {
    const view =
      '<a2ui>\nroot = Question("Keep the original counts?", ["Keep", "Replace"])\n</a2ui>';
    const renderMarkdown = vi.fn(renderText);
    render(<A2UIAnswer text={words + '\n' + view} renderText={renderMarkdown} />);
    expect(renderMarkdown.mock.calls[0][0]).toBe(words + '\n');
  });

  it('preserves prose, isolates fences with repeated IDs and never folds across them', () => {
    const update = JSON.stringify({
      version: VERSION,
      updateComponents: {
        surfaceId: 'example',
        components: [{ id: 'root', component: 'Text', text: 'Second view' }],
      },
    });
    const source =
      'Before\n' +
      fence(textView) +
      'Between\n' +
      fence(update) +
      fence(textView + '\n' + update) +
      'After';
    const renderMarkdown = vi.fn(renderText);
    const { container } = render(<A2UIAnswer text={source} renderText={renderMarkdown} />);
    expect(renderMarkdown.mock.calls.map(([text]) => text)).toEqual([
      'Before\n',
      'Between\n',
      'After',
    ]);
    expect(container.textContent).toMatch(/Before\s+First viewBetween\s+.*Second viewAfter/);
    expect(screen.getByRole('status').textContent).toMatch(/create/i);
  });

  it('folds complete JSONL updates in order and removes a deleted preview', () => {
    const open =
      '```a2ui\n' +
      JSON.stringify({
        version: VERSION,
        createSurface: { ...base, dataModel: { name: 'Blue' } },
      }) +
      '\n';
    const update = JSON.stringify({
      version: VERSION,
      updateComponents: {
        surfaceId: 'example',
        components: [{ id: 'root', component: 'Text', text: { '@path': '/name' } }],
      },
    });
    const edit = JSON.stringify({
      version: VERSION,
      updateDataModel: { surfaceId: 'example', path: '/name', value: 'Green' },
    });
    const remove = JSON.stringify({ version: VERSION, deleteSurface: { surfaceId: 'example' } });
    const streaming = (text: string) => (
      <A2UIAnswer text={text} streaming renderText={renderText} />
    );
    const { rerender } = render(streaming(open + update));
    expect(screen.getByRole('status').textContent).toMatch(/Receiving/);
    rerender(streaming(open + update + '\n' + edit));
    expect(screen.getByText('Blue')).toBeTruthy();
    rerender(streaming(open + update + '\n' + edit + '\n'));
    expect(screen.getByText('Green')).toBeTruthy();
    rerender(streaming(open + update + '\n' + edit + '\n' + remove + '\n```\n'));
    expect(screen.queryByText('Green')).toBeNull();
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('takes what a person enters while the block and the reply stream, and sends nothing until both end', async () => {
    const chat = testAskPane();
    const answer = (text: string, streaming = false, key = 'message1') =>
      chat.inChat(
        <A2UIAnswer
          key={key}
          text={text}
          streaming={streaming}
          onPrompt={chat.parts.prompt}
          renderText={renderText}
        />,
        streaming ? 'soon' : 'open'
      );
    const prefix = '```a2ui\n' + field;
    const { rerender } = render(answer(prefix, true));
    expect(screen.queryByRole('textbox')).toBeNull();
    rerender(answer(prefix + '\r', true));
    const input = screen.getByRole('textbox', { name: 'Series' });
    fireEvent.change(input, { target: { value: 'Orange' } });
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    const closed = prefix + '\r\n\n```\n';
    rerender(answer(closed, true));
    rerender(answer(closed + 'Notes', true));
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    rerender(answer(closed + 'Notes'));
    expect(screen.getByDisplayValue('Orange')).toBe(input);
    await act(async () => void fireEvent.click(screen.getByRole('button', { name: 'Send' })));
    expect(chat.sent()).toEqual(['Series: Orange']);
    rerender(answer(fence(field), false, 'message2'));
    expect(screen.getByDisplayValue('Blue')).toBeEnabled();
    rerender(<A2UIAnswer text={fence(field)} renderText={renderText} />);
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('preserves a preview when another arrives and resets a recreated ID', () => {
    const chat = testAskPane();
    const answer = (text: string) =>
      chat.inChat(
        <A2UIAnswer text={text} streaming onPrompt={chat.parts.prompt} renderText={renderText} />,
        'soon'
      );
    const first = '```a2ui\n' + field + '\n';
    const second = first + textView.replace('"example"', '"another"') + '\n';
    const { rerender } = render(answer(first));
    const input = screen.getByRole('textbox');
    rerender(answer(second));
    expect(screen.getByDisplayValue('Blue')).toBe(input);
    expect(screen.getByText('First view')).toBeTruthy();
    const remove = JSON.stringify({ version: VERSION, deleteSurface: { surfaceId: 'example' } });
    rerender(answer(second + remove + '\n' + field + '\n```'));
    expect(screen.getByDisplayValue('Blue')).not.toBe(input);
    expect(chat.parts.prompt).not.toHaveBeenCalled();
  });

  it('never activates a valid prefix followed by an invalid message', () => {
    const onPrompt = vi.fn();
    const answer = (text: string) => (
      <A2UIAnswer text={text} streaming onPrompt={onPrompt} renderText={renderText} />
    );
    const prefix = '```a2ui\n' + field + '\n';
    const { rerender } = render(answer(prefix));
    expect(screen.queryByRole('button')).toBeNull();
    rerender(answer(prefix + '{"unsupported": true}\n'));
    expect(screen.queryByRole('button')).toBeNull();
    expect(screen.queryByRole('textbox')).toBeNull();
    rerender(answer(prefix + '{"unsupported": true}\n```\nAfter'));
    expect(screen.getByRole('status').textContent).toBeTruthy();
    expect(screen.getByText('After')).toBeTruthy();
    expect(screen.queryByRole('button')).toBeNull();
    expect(onPrompt).not.toHaveBeenCalled();
  });

  it('keeps exploration local until the block closes, even while later text streams', () => {
    const onPrompt = vi.fn();
    const points = ['North', 'South'].flatMap((series) =>
      [1, 2, 3].map((x) => ({ x, y: series === 'North' ? x : 4 - x, series }))
    );
    const chart = create({ component: 'LineChart', title: 'Desks', points });
    const prefix = '```a2ui\n' + chart + '\n';
    const answer = (text: string) => (
      <A2UIAnswer text={text} streaming onPrompt={onPrompt} renderText={renderText} />
    );
    const { rerender } = render(answer(prefix));
    const north = screen.getByRole('button', { name: 'North' });
    fireEvent.click(north);
    expect(north).toHaveAttribute('aria-pressed', 'true');
    expect(screen.queryByRole('button', { name: /ask|send|draft/i })).toBeNull();
    expect(onPrompt).not.toHaveBeenCalled();
    rerender(answer(prefix + '```\nMore'));
    expect(screen.getByRole('button', { name: 'North' })).toBe(north);
    expect(north).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: 'Ask about it' })).toBeEnabled();
    expect(onPrompt).not.toHaveBeenCalled();
  });

  it('does not activate an incomplete Express tree or leak nested source into Markdown', () => {
    const onPrompt = vi.fn();
    const answer = (text: string) => (
      <A2UIAnswer text={text} streaming onPrompt={onPrompt} renderText={renderText} />
    );
    const open = '<a2ui>\nroot = Card(field)\n';
    const { rerender, container } = render(answer(open));
    expect(screen.queryByRole('button')).toBeNull();
    const nested = open + '<a2ui>\nroot = TextField("Name")\n</a2ui>\nprivate.csv\n';
    rerender(answer(nested));
    expect(container.textContent).not.toContain('private.csv');
    rerender(answer(nested + '</a2ui>\nAfter'));
    expect(screen.getByText('After')).toBeTruthy();
    expect(container.textContent).not.toContain('private.csv');
    expect(screen.queryByRole('button')).toBeNull();
    expect(onPrompt).not.toHaveBeenCalled();
  });

  it('replaces a truncated final block with a diagnostic even when its prefix was valid', () => {
    render(
      <A2UIAnswer
        text={'Lead\n```a2ui\n' + field + '\n'}
        onPrompt={vi.fn()}
        renderText={renderText}
      />
    );
    expect(screen.getByText('Lead')).toBeTruthy();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.getByRole('status').textContent).toMatch(/cut off/);
  });

  it.each([
    '{"sensitive":',
    create({ component: 'Unknown', sensitive: true }),
    create({ component: 'Text', text: '<script>sensitive</script>' }),
  ])('contains invalid payloads without leaking parser text', (source) => {
    const { container } = render(
      <A2UIAnswer text={'Before\n' + fence(source) + 'After'} renderText={renderText} />
    );
    expect(screen.getByRole('status').textContent).toBeTruthy();
    expect(container.textContent).toMatch(/Before\s+.*After/);
    expect(container.textContent).not.toContain('sensitive');
    expect(container.querySelector('script')).toBeNull();
  });

  it('shares the byte and view limits across fences without losing trailing prose', () => {
    const padded = textView + ' '.repeat(MAX_BYTES / 2);
    const { rerender } = render(
      <A2UIAnswer text={fence(padded).repeat(2) + 'After'} renderText={renderText} />
    );
    expect(screen.getByText('First view')).toBeTruthy();
    expect(screen.getByRole('status').textContent).toMatch(/exceeds/);
    expect(screen.getByText('After')).toBeTruthy();
    rerender(
      <A2UIAnswer
        text={fence(textView).repeat(MAX_SURFACES + 10) + 'After'}
        renderText={renderText}
      />
    );
    expect(screen.getAllByText('First view')).toHaveLength(MAX_SURFACES);
    expect(screen.getAllByRole('status')).toHaveLength(1);
    expect(screen.getByText('After')).toBeTruthy();
  });
});

describe('A2UIResource', () => {
  const figure = {
    component: 'Figure',
    title: 'Sample',
    kind: 'chart',
    summary: 'Two lines',
  };

  it('draws a figure in words when no page came with it, and says so when it cannot be read', () => {
    const source = create(figure);
    const { rerender } = render(<A2UIResource source={'[' + source + ']'} />);
    expect(screen.getByRole('figure', { name: 'Sample' })).toHaveTextContent('Two lines');
    expect(screen.queryByRole('button', { name: 'Open in the side panel' })).toBeNull();
    rerender(<A2UIResource source="invalid" />);
    expect(screen.queryByRole('figure')).toBeNull();
    expect(screen.getByRole('status')).toBeTruthy();
  });

  it('opens a view in the side panel under a key of its own', () => {
    const open = vi.fn();
    render(<A2UIResource source={create(figure)} viewKey="call/0" onOpenArtifact={open} />);
    fireEvent.click(screen.getByRole('button', { name: 'Open in the side panel' }));
    expect(open).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        kind: 'view',
        key: 'view:call/0/' + base.surfaceId + '#root',
        title: 'Sample',
        componentId: 'root',
      })
    );
  });

  it('gives the words of one figure to the page that came with them, and of nothing else', () => {
    expect(figureSurface(create(figure))?.components.get('root')?.title).toBe('Sample');
    expect(figureSurface('[' + create(figure) + ']')).not.toBeNull();
    expect(figureSurface(textView)).toBeNull();
    expect(figureSurface('invalid')).toBeNull();
  });
});

describe('A2UI Express', () => {
  it('keeps what was entered in an Express view as the words after it stream in', async () => {
    const chat = testAskPane();
    const answer = (text: string, streaming = true) =>
      chat.inChat(
        <A2UIAnswer
          text={text}
          streaming={streaming}
          onPrompt={chat.parts.prompt}
          renderText={renderText}
        />,
        streaming ? 'soon' : 'open'
      );
    const open = 'Intro\n<a2ui>\nroot = Card(input)\n';
    const body = open + 'input = TextField("Series", "Blue")';
    const closed = body + '\n</a2ui>\nEnd';
    const { rerender } = render(answer(open));
    expect(screen.getByRole('status').textContent).toMatch(/Receiving/);
    rerender(answer(body));
    expect(screen.queryByRole('textbox')).toBeNull();
    rerender(answer(body + '\n</a2ui>\n'));
    const input = screen.getByRole('textbox', { name: 'Series' });
    fireEvent.change(input, { target: { value: 'Amber' } });
    rerender(answer(closed));
    expect(screen.getByDisplayValue('Amber')).toBe(input);
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    rerender(answer(closed, false));
    expect(screen.getByText('Intro')).toBeTruthy();
    expect(screen.getByText('End')).toBeTruthy();
    expect(screen.getByDisplayValue('Amber')).toBe(input);
    expect(chat.parts.prompt).not.toHaveBeenCalled();
    await act(async () => void fireEvent.click(screen.getByRole('button', { name: 'Send' })));
    expect(chat.sent()).toEqual(['Series: Amber']);
  });

  it('keeps erroneous Express local to its block and validates compiled output', () => {
    const bad = '<a2ui>\nroot = Text("private <script>")\n</a2ui>\n';
    const unsupported = '<a2ui>\nroot = openUrl("https://secret.invalid")\n</a2ui>\n';
    const valid = '<a2ui>\nroot = Text("Local")\n</a2ui>\n';
    const { container } = render(
      <A2UIAnswer text={bad + valid + unsupported + fence(textView)} renderText={renderText} />
    );
    expect(screen.getAllByRole('status')).toHaveLength(2);
    expect(container.textContent).not.toMatch(/private|<script>|secret\.invalid|openUrl/);
    expect(screen.getByText('Local')).toBeTruthy();
    expect(screen.getByText('First view')).toBeTruthy();
    expect(container.querySelector('a,script,iframe')).toBeNull();
  });

  it('does not reinterpret a JSON fence payload from the preview cache as Express', () => {
    const { rerender } = render(<A2UIAnswer text={fence(textView)} renderText={renderText} />);
    expect(screen.getByText('First view')).toBeTruthy();
    rerender(<A2UIAnswer text={'<a2ui>\n' + textView + '\n</a2ui>'} renderText={renderText} />);
    expect(screen.queryByText('First view')).toBeNull();
    expect(screen.getByRole('status')).toBeTruthy();
  });
});
