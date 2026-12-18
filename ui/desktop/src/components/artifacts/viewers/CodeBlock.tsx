import { useEffect, useMemo, useRef } from 'react';
import { Prism as SyntaxHighlighter } from 'react-syntax-highlighter';
import { useThemeFamily } from '../../../contexts/ThemeContext';
import { artifactCodeTheme, CODE_FONT_FAMILY } from '../../../styles/codeTheme';
import { PAPER_GUTTER_EM } from '../artifactUtils';
import { useOpening } from './viewerEntry';

// Enough rows to see the shape of the data; a 200k-row CSV must not lock up the
// renderer just because the agent wrote it.
export const MAX_TABLE_ROWS = 500;

// Line numbers stop helping once a file is long enough that nobody is counting.
export const MAX_LINE_NUMBERED_LINES = 5_000;

// Text files conventionally end with a newline. Left in, it renders a phantom
// last line — numbered, empty, and one more than the file actually has.
export function stripTrailingNewline(text: string): string {
  return text.replace(/\r?\n$/, '');
}

export function countLines(text: string): number {
  const body = stripTrailingNewline(text);
  return body === '' ? 0 : body.split('\n').length;
}

/** The one mono stack (design.md §3.2), shared with chat code blocks and the terminal. */
const CODE_FONT = CODE_FONT_FAMILY;

// The artifact preview shares the chat renderer's palette rather than maintaining
// a second, divergent one. Both come from styles/codeTheme.ts (design.md §5.1),
// selected by the active theme family + mode via codeThemesByFamily.
export function CodeBlock({
  text,
  language,
  resolvedTheme,
  sourceLine,
}: {
  text: string;
  language: string;
  resolvedTheme: 'light' | 'dark';
  sourceLine?: number;
}) {
  const lineCount = countLines(text);
  const family = useThemeFamily();
  const codeStyle = useMemo(
    () => artifactCodeTheme(family, resolvedTheme),
    [family, resolvedTheme]
  );
  const codeRef = useRef<HTMLDivElement>(null);
  const numbered = lineCount > 1 && lineCount <= MAX_LINE_NUMBERED_LINES;
  const selectedLine =
    typeof sourceLine === 'number' &&
    Number.isSafeInteger(sourceLine) &&
    sourceLine > 0 &&
    sourceLine <= lineCount &&
    lineCount <= MAX_LINE_NUMBERED_LINES
      ? sourceLine
      : undefined;
  // Once for each opening that names the line. New content in the same file, and a tab that is
  // shown again, keep the reader's own place.
  const { openedAt, fresh } = useOpening();
  useEffect(() => {
    if (!selectedLine || !fresh) return;
    codeRef.current
      ?.querySelector(`[data-source-line="${selectedLine}"]`)
      ?.scrollIntoView?.({ block: 'center' });
  }, [selectedLine, openedAt, fresh]);
  return (
    <div
      ref={codeRef}
      className="br-paper-code min-h-full"
      data-numbered={numbered || undefined}
      data-preview-intrinsic="code"
    >
      <SyntaxHighlighter
        style={codeStyle}
        language={language}
        PreTag="div"
        showLineNumbers={numbered}
        // Every numbered line is its own element (`[data-source-line]`), so the
        // gutter can stick while long lines scroll under it and a requested source
        // line paints its whole row. Still no `wrapLongLines`: combined with
        // `showLineNumbers` the highlighter makes every line `display: flex`
        // (highlight.js:106), which turns each token into a flex item and shreds
        // the line across the panel's width. Long lines scroll horizontally
        // instead, which is what a code viewer should do anyway — and it keeps
        // indentation honest.
        wrapLines={numbered || selectedLine !== undefined}
        lineProps={(lineNumber) => ({
          'data-source-line': lineNumber,
          ...(lineNumber === selectedLine
            ? {
                'aria-current': 'location' as const,
                style: { background: 'var(--background-medium)' },
              }
            : {}),
        })}
        lineNumberStyle={{
          // The gutter is the lead plus a FIXED-width number (not the library's
          // digits-based width); the margin before it is the line's own padding
          // (main.css, `.br-paper-code[data-numbered] [data-source-line]`). The
          // three add up to the paper column's edge, so code text lands exactly
          // there and aligns with a report's prose at every panel width. Only
          // this box sticks (main.css `.linenumber`), so a long line scrolled
          // sideways loses ~56px under the numbers, not the whole margin. 3.5em
          // holds four digits, and MAX_LINE_NUMBERED_LINES stops numbering
          // before a fifth is needed.
          minWidth: `calc(var(--paper-lead) + ${PAPER_GUTTER_EM})`,
          boxSizing: 'border-box',
          paddingLeft: 'var(--paper-lead)',
          paddingRight: '1.35em',
          textAlign: 'right',
          userSelect: 'none',
          // A gutter is the one place where digit alignment is the whole job.
          fontVariantNumeric: 'tabular-nums',
        }}
        customStyle={{
          margin: 0,
          // The inline edges come from the paper CSS variables (main.css,
          // `.br-paper`): unnumbered code starts on the column edge; numbered code
          // starts at the scroller's edge because each line carries the margin.
          // 16px under the bar and 32px of run-out (spec 3.8): the bar already
          // separates the code from the strip, so it needs no deep top margin.
          padding: numbered
            ? '16px var(--paper-gutter) 32px 0'
            : '16px var(--paper-gutter) 32px var(--paper-inset)',
          minHeight: '100%',
          width: 'max-content',
          minWidth: '100%',
          boxSizing: 'border-box',
          // The panel's code size (13/21, preview-panel.css), not the chat
          // fence's 12/20 the theme carries; the code element inherits it.
          fontSize: 'var(--panel-code)',
          lineHeight: 'var(--panel-code--line-height)',
          background: 'transparent',
          // ⚠ Load-bearing. The theme's `pre` entry sets `overflow: auto`, which
          // makes this div a scroll container that never scrolls — and a sticky
          // gutter sticks to its NEAREST scroll container, so it would ride along
          // with the text. The paper scroller is the one that scrolls.
          overflow: 'visible',
        }}
        codeTagProps={{
          style: {
            fontFamily: CODE_FONT,
            whiteSpace: 'pre',
          },
        }}
      >
        {stripTrailingNewline(text)}
      </SyntaxHighlighter>
    </div>
  );
}
