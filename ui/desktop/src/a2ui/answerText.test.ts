import { describe, expect, it } from 'vitest';
import fixtures from '../../../../crates/biorouter-mcp/tests/fixtures/a2ui/express.json';
import { answerParts, proseOnly } from './answerText';

describe('assistant Markdown fences', () => {
  it.each(fixtures.markup)('matches the shared Express framing case $name', ({ text, views }) => {
    const blocks = [...answerParts(text)].flatMap((part) =>
      part.kind === 'view'
        ? [{ syntax: part.syntax, source: part.source.trimEnd(), closed: part.closed }]
        : []
    );
    expect(blocks).toEqual(
      views.map((name) => ({
        syntax: 'express',
        source: fixtures.valid.find((entry) => entry.name === name)?.source.trimEnd(),
        closed: true,
      }))
    );
  });

  it('preserves prose exactly and recognizes matching or longer closing markers', () => {
    const source = 'A\r\n   ~~~~ \tA2UI\t\r\n{}\r\n~~~\r\n  ~~~~~\t\r\nB\n```a2ui\n[]\n```';
    expect([...answerParts(source)]).toEqual([
      { kind: 'prose', markdown: 'A\r\n' },
      { kind: 'view', syntax: 'json', source: '{}\r\n~~~\r\n', closed: true },
      { kind: 'prose', markdown: 'B\n' },
      { kind: 'view', syntax: 'json', source: '[]\n', closed: true },
    ]);
    expect(proseOnly(source)).toBe('A\r\n\nB\n\n');
  });

  it('recognizes only standalone Express tags, tracking mixed formats in order', () => {
    const body = 'root = Text("Blue")\r\n';
    const text = 'Intro\r\n   <a2ui> \t\r\n' + body + ' </a2ui>\n~~~a2ui\n{}\n~~~\nEnd';
    expect([...answerParts(text)]).toEqual([
      { kind: 'prose', markdown: 'Intro\r\n' },
      { kind: 'view', syntax: 'express', source: body, closed: true },
      { kind: 'view', syntax: 'json', source: '{}\n', closed: true },
      { kind: 'prose', markdown: 'End' },
    ]);
    expect(proseOnly(text)).toBe('Intro\r\n\n\nEnd');
  });

  it.each([
    '<a2ui>root = Text("Blue")</a2ui>',
    '<a2ui attr="x">\nroot = Text("Blue")\n</a2ui>',
    '    <a2ui>\n    root = Text("Blue")\n    </a2ui>',
    '<A2UI>\nroot = Text("Blue")\n</A2UI>',
    '> <a2ui>\n> root = Text("Blue")\n> </a2ui>',
    '```text\n<a2ui>\nroot = Text("Blue")\n</a2ui>\n```',
    '~~~\n<a2ui>\nroot = Text("Blue")\n</a2ui>\n~~~',
    'inline ```a2ui\n{}\n```',
    '> ```a2ui\n> {}\n> ```',
    '    ```a2ui\n    {}\n    ```',
    '\t~~~a2ui\n\t{}\n\t~~~',
    '```a2ui preview\n{}\n```',
    '````markdown\n```a2ui\n{}\n```\n````',
    '~~~js\n```a2ui\n{}\n```\n~~~',
    '```json\n{"version":"1.0"}\n```',
    'before ordinary **Markdown**',
  ])('leaves code, examples and quotes intact in %j', (text) => {
    expect([...answerParts(text)]).toEqual([{ kind: 'prose', markdown: text }]);
    expect(proseOnly(text)).toBe(text);
  });

  it('does not release nested Express source to the artifact scanner', () => {
    const nested = 'Intro\n<a2ui>\n<a2ui>\n</a2ui>\nprivate.csv\n';
    expect(proseOnly(nested)).toBe('Intro\n\n');
    expect(proseOnly(nested + '</a2ui>\nEnd')).toBe('Intro\n\nEnd');
  });

  it('keeps partial fields out of artifact scans and waits for complete lines', () => {
    const opening = 'Intro\n```a2ui\n';
    const payload = '{"path":"./private.csv"}\n{"data":"[file](./hidden.png)"}';
    for (let i = 0; i <= payload.length; i++) {
      const text = opening + payload.slice(0, i);
      const complete = payload.slice(0, i).lastIndexOf('\n') + 1;
      expect(proseOnly(text)).toBe('Intro\n\n');
      expect([...answerParts(text)].pop()).toEqual({
        kind: 'view',
        syntax: 'json',
        source: payload.slice(0, complete),
        closed: false,
      });
    }
  });
});
