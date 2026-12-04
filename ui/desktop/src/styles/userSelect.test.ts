import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Which controls keep their text out of a selection.
 *
 * The base layer makes buttons, tabs, menu items and options unselectable, so
 * a drag across the sidebar, a tab strip or a menu does not select its labels.
 * A conversation holds buttons too: the head of an expandable tool row, an
 * artifact card with its title and path, the rows of the Chat summary. A range
 * copy or a Cmd+A copy of a conversation must still carry that text, so a
 * second rule puts those controls back to `auto` inside the transcript and the
 * summary's body.
 *
 * Asserted at the SOURCE, for the reason `composerFocus.test.ts` gives: jsdom
 * computes no selection and never evaluates the cascade layers, so a component
 * test reads the same thing whether either rule exists or not. What can drift
 * is the pairing, a hook renamed in a component while the stylesheet still
 * names the old one, and that is what the last group pins.
 */
const SRC = join(__dirname, '..');
const read = (rel: string) => readFileSync(join(SRC, rel), 'utf8');

const CSS = read('styles/main.css');
// Comments blanked to spaces, so offsets still line up with the source.
const CODE = CSS.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ' '));

const CONTROLS =
  ":where(button, [role='tab'], [role='menuitem'], [role='menuitemcheckbox'], [role='menuitemradio'], [role='option'])";

interface Layer {
  header: string;
  opensAt: number;
}

interface Rule {
  selector: string;
  body: string;
  start: number;
  /** The innermost `@layer` block the rule sits in. */
  layer: Layer | null;
}

/** One selector text, whatever line breaks Prettier gives it. */
function normalise(selector: string): string {
  return selector.replace(/\s+/g, ' ').replace(/\(\s+/g, '(').replace(/\s+\)/g, ')').trim();
}

/**
 * Every innermost rule (a selector and a body holding no block of its own), in
 * source order. One linear scan rather than a regex: the stylesheet carries a
 * 64 KB inline font on one line, which a `[^{};]+\{` pattern would backtrack
 * across from every offset.
 */
function allRules(): Rule[] {
  const rules: Rule[] = [];
  const open: (Layer & { headerAt: number; nested: boolean })[] = [];
  let headerStart = 0;
  for (let i = 0; i < CODE.length; i++) {
    const char = CODE[i];
    if (char === '{') {
      if (open.length > 0) open[open.length - 1].nested = true;
      const raw = CODE.slice(headerStart, i);
      const headerAt = headerStart + raw.length - raw.trimStart().length;
      open.push({ header: raw.trim(), opensAt: i, headerAt, nested: false });
      headerStart = i + 1;
    } else if (char === '}') {
      const block = open.pop();
      if (block && !block.nested && !block.header.startsWith('@')) {
        const layer = [...open].reverse().find((outer) => outer.header.startsWith('@layer'));
        rules.push({
          selector: normalise(block.header),
          body: CODE.slice(block.opensAt + 1, i),
          start: block.headerAt,
          layer: layer ? { header: layer.header, opensAt: layer.opensAt } : null,
        });
      }
      headerStart = i + 1;
    } else if (char === ';') {
      headerStart = i + 1;
    }
  }
  return rules;
}

const RULES = allRules();
const chromeIndex = RULES.findIndex((rule) => rule.selector === CONTROLS);
const chromeRule = RULES[chromeIndex];
const exceptionRule = RULES[chromeIndex + 1];

describe('controls in app chrome', () => {
  it('are unselectable through one zero-specificity rule', () => {
    expect(chromeRule, `no rule whose selector is ${CONTROLS}`).toBeTruthy();
    expect(chromeRule.body).toMatch(/user-select:\s*none\s*;/);
  });

  it('sit in the base layer, so any utility can still override them', () => {
    expect(chromeRule.layer?.header).toBe('@layer base');
  });
});

describe('controls inside a conversation', () => {
  it('go back to auto in the rule directly after the chrome rule', () => {
    expect(exceptionRule).toBeTruthy();
    expect(exceptionRule.body).toMatch(/user-select:\s*auto\s*;/);
    expect(exceptionRule.body).not.toMatch(/user-select:\s*none/);
  });

  it('cover the transcript and the summary body, with the same control list', () => {
    expect(exceptionRule.selector.split(/,\s*(?![^()]*\))/)).toEqual([
      `[data-preview-transcript]:not(.biorouter-clean-conversation) ${CONTROLS}`,
      `.br-summary__body ${CONTROLS}`,
    ]);
  });

  /**
   * Both rules are layered in the same block, so specificity decides: the
   * exception's container (0,1,0 or more) beats `:where()`'s zero, and it comes
   * later as well. Moved into another layer, or out of every layer, the order
   * between the two would be decided by the layers instead.
   */
  it('come after the chrome rule inside the same layer block', () => {
    expect(exceptionRule.start).toBeGreaterThan(chromeRule.start);
    expect(exceptionRule.layer).not.toBeNull();
    expect(exceptionRule.layer).toEqual(chromeRule.layer);
  });
});

describe('the hooks the exception names', () => {
  const BASE_CHAT = read('components/BaseChat.tsx');
  const HISTORY = read('components/sessions/SessionHistoryView.tsx');
  const REPLAY = read('components/sessions/SessionViewComponents.tsx');
  const SHARED = read('components/sessions/SharedSessionView.tsx');
  const SUMMARY = read('components/ChatSummary.tsx');
  const RAIL = read('components/summary/ChatSummaryRail.tsx');
  const SUMMARY_BUTTON = read('components/summary/SummaryHeaderButton.tsx');
  const TRANSCRIPT_ROW = read('components/TranscriptRow.tsx');
  const ARTIFACT_CARD = read('components/MCPUIResourceRenderer.tsx');

  it('mark the transcript on the live chat, History and a shared chat', () => {
    // Two boxes, one or the other rendered: the empty chat and the transcript.
    expect(BASE_CHAT.match(/data-preview-transcript=""/g) ?? []).toHaveLength(2);
    expect(HISTORY).toContain('data-preview-transcript=""');
    expect(HISTORY).toContain('<ProgressiveMessageList');
    expect(REPLAY).toContain('data-preview-transcript=""');
    // A shared chat renders the replay's transcript component.
    expect(SHARED).toMatch(/import \{ SessionMessages \} from '\.\/SessionViewComponents'/);
    expect(SHARED).toContain('<SessionMessages');
  });

  it('leave out the empty chat box by the class that box really carries', () => {
    expect(BASE_CHAT).toMatch(
      /<div\s+className="biorouter-clean-conversation\s[^"]*"[^>]*data-preview-transcript=""/
    );
  });

  it('mark the summary body that holds its rows, in the rail and the popover', () => {
    const body = SUMMARY.indexOf('className="br-summary__body');
    const footer = SUMMARY.indexOf('className="br-summary__footer"');
    expect(body).toBeGreaterThan(-1);
    expect(footer).toBeGreaterThan(body);
    const inBody = SUMMARY.slice(body, footer);
    expect(inBody).toContain('<SummarySubagents');
    expect(inBody).toContain('<SummaryDecisions');
    expect(RAIL).toContain('<ChatSummary');
    expect(SUMMARY_BUTTON).toContain('<ChatSummary');
  });

  it('are needed because transcript content really is a button', () => {
    expect(TRANSCRIPT_ROW).toMatch(/<button[^>]*className=\{cn\('br-transcript-row-head'/);
    expect(ARTIFACT_CARD).toMatch(/<button[^>]*className="br-artifact-card"/);
  });
});
