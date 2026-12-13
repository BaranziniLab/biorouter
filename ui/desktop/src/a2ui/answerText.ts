export type Syntax = 'express' | 'json';

export type AnswerPart =
  | { kind: 'prose'; markdown: string }
  | { kind: 'view'; syntax: Syntax; source: string; closed: boolean };

type Fence = { marker: string; syntax: Syntax | 'code' };

const expressOpening = /^ {0,3}<a2ui>[ \t]*$/;
function openingFence(line: string): Fence | undefined {
  if (expressOpening.test(line)) return { marker: '<a2ui>', syntax: 'express' };
  const run = /^ {0,3}(`{3,}|~{3,})/.exec(line);
  if (!run) return;
  const info = line.slice(run[0].length);
  if (run[1][0] === '`' && info.includes('`')) return;
  return { marker: run[1], syntax: /^[ \t]*a2ui[ \t]*$/i.test(info) ? 'json' : 'code' };
}

function closes(fence: Fence, line: string) {
  if (fence.syntax === 'express') return /^ {0,3}<\/a2ui>[ \t]*$/.test(line);
  const run = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(line);
  return run?.[1].startsWith(fence.marker);
}

// Follow the text projector's line grammar. Keep the outer Markdown fence
// even for other languages so a quoted source example stays source code.
export function* answerParts(markdown: string, streaming = false): Generator<AnswerPart> {
  const newline = /\r\n?|\n/g;
  let fence: Fence | undefined;
  let nested = 0;
  let prose = 0;
  let content = 0;
  let start = 0;
  let complete = 0;
  while (start < markdown.length) {
    const end = newline.exec(markdown);
    const next = end ? newline.lastIndex : markdown.length;
    const line = markdown.slice(start, end?.index ?? next);
    if (!fence) {
      fence = openingFence(line);
      if (fence && fence.syntax !== 'code') {
        if (start > prose) yield { kind: 'prose', markdown: markdown.slice(prose, start) };
        content = next;
      }
    } else if (fence.syntax === 'express' && expressOpening.test(line)) {
      // A malformed nested block must not expose the rest of its parent as
      // Markdown, including to artifact scanners. The compiler rejects it.
      nested++;
    } else if ((!streaming || end) && closes(fence, line)) {
      // While streaming, even a complete-looking closing tag can still gain
      // a suffix. The line ending commits it before actions become available.
      if (nested) {
        nested--;
      } else {
        if (fence.syntax !== 'code') {
          yield {
            kind: 'view',
            syntax: fence.syntax,
            source: markdown.slice(content, start),
            closed: true,
          };
          prose = next;
        }
        fence = undefined;
      }
    }
    start = next;
    if (end) complete = next;
  }
  if (fence && fence.syntax !== 'code') {
    // A partial line may still be a syntactically valid prefix. Only complete
    // lines can contribute to a validated surface during a stream.
    yield {
      kind: 'view',
      syntax: fence.syntax,
      source: markdown.slice(content, complete),
      closed: false,
    };
  } else if (prose < markdown.length || !markdown) {
    yield { kind: 'prose', markdown: markdown.slice(prose) };
  }
}

// Artifact and reference scanners must never consume a component's fields.
export function proseOnly(markdown: string): string {
  if (!/a2ui/i.test(markdown)) return markdown;
  let prose = '';
  for (const part of answerParts(markdown)) {
    prose += part.kind === 'prose' ? part.markdown : '\n';
  }
  return prose;
}
