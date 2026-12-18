import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * What can be selected.
 *
 * The base layer makes the whole app unselectable and then names what is
 * content, so a drag, a double click or Cmd+A across chrome takes nothing and a
 * new screen is chrome until somebody says otherwise. A conversation is content
 * whole, its controls included: the head of an expandable tool row, an artifact
 * card with its title and path, the rows of the Chat summary. A range copy or a
 * Cmd+A copy of it must carry that text.
 *
 * Asserted at the SOURCE, for the reason `composerFocus.test.ts` gives: jsdom
 * computes no selection and never evaluates the cascade layers, so a component
 * test reads the same thing whether any rule exists or not. What can drift is
 * the order of the rules, the list, and a hook renamed in a component while the
 * stylesheet still names the old one. `userSelect.browser.test.tsx` drags and
 * double-clicks through the compiled rules.
 */
const SRC = join(__dirname, '..');
const read = (rel: string) => readFileSync(join(SRC, rel), 'utf8');

const CSS = read('styles/main.css');
// Comments blanked to spaces, so offsets still line up with the source.
const CODE = CSS.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ' '));

const CONTROLS =
  "button, [role='button'], [role='tab'], [role='switch'], [role='option'], [role^='menuitem'], [data-slot='tooltip-content']";
const CONVERSATION =
  '[data-preview-transcript]:not(.biorouter-clean-conversation), .br-summary__body';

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
const firstIndex = RULES.findIndex((rule) => rule.selector === ':where(body)');
/** The block: every rule from the one on `body` while they set `user-select`. */
const BLOCK = RULES.slice(firstIndex).slice(
  0,
  RULES.slice(firstIndex).findIndex((rule) => !/user-select:/.test(rule.body))
);
const [chrome, surfaces, kinds, controls, inConversation, notOnThePage, fields] = BLOCK;

describe('what can be selected', () => {
  it('starts from nothing and is settled by the order of seven rules', () => {
    expect(BLOCK.map((rule) => rule.body.trim())).toEqual([
      'user-select: none;',
      'user-select: text;',
      'user-select: text;',
      'user-select: none;',
      'user-select: text;',
      'user-select: none;',
      'user-select: text;',
    ]);
    expect(chrome.selector).toBe(':where(body)');
  });

  /**
   * Both halves matter. Zero specificity is what lets a later rule here win over
   * an earlier one by order alone, and what lets a component's own rule win; the
   * layer is what lets a utility win.
   */
  it('has no specificity and sits in one base layer, so a local rule or a utility wins', () => {
    for (const rule of BLOCK) {
      expect(rule.selector).toMatch(/^:where\(.*\)$/);
      let depth = 0;
      const closesAt = [...rule.selector].findIndex((char) => {
        if (char === '(') depth += 1;
        if (char === ')') depth -= 1;
        return char === ')' && depth === 0;
      });
      expect(closesAt, rule.selector).toBe(rule.selector.length - 1);
      expect(rule.layer?.header).toBe('@layer base');
      expect(rule.layer).toEqual(chrome.layer);
    }
  });

  it('names the surfaces that are content whole', () => {
    expect(surfaces.selector).toBe(
      `:where(${CONVERSATION}, [role='log'], .br-paper, .br-preview-state__line, .biorouter-markdown, ` +
        '.br-library-card-scroll, .br-dh-detail__body, .br-graph-preview)'
    );
  });

  it('names the kinds of text that are content anywhere but in a control', () => {
    expect(kinds.selector).toBe(
      ':where(:is(pre, code, samp, td, dd, .font-mono, .break-words:not(h2, h3), ' +
        '.br-footer-card__value, .br-footer-card__detail, .br-settings-version, ' +
        "[role='alert'], [role='status'], [style*='--note-fade-ground'], " +
        ".br-model-check, .br-model-check__fix, [data-slot='dialog-description'], " +
        ":is([data-slot='dialog-content'], [data-slot='sheet-content'], .br-fill-surface) " +
        `p:not(.truncate, .text-label)):not(:is(${CONTROLS}) *))`
    );
  });

  it('keeps controls out of a selection, then gives a conversation its controls back', () => {
    expect(controls.selector).toBe(`:where(${CONTROLS})`);
    expect(inConversation.selector).toBe(`:where(:is(${CONVERSATION}) :is(${CONTROLS}))`);
  });

  it('leaves out what a conversation does not show as text, and never a field', () => {
    expect(notOnThePage.selector).toBe(
      ':where(.sr-only, .br-message-actions, .br-find-overlay, ' +
        ':is(.br-message-actions, .br-find-overlay) button)'
    );
    expect(fields.selector).toBe(
      ":where(input, textarea, [contenteditable]:not([contenteditable='false']))"
    );
  });
});

describe('the hooks a conversation is named by', () => {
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

describe('the hooks the other content is named by', () => {
  it.each([
    ['components/crew/timeline/Timeline.tsx', 'role="log"'],
    ['components/artifacts/viewers/TextFile.tsx', 'className="br-paper '],
    ['components/artifacts/NotebookPreview.tsx', 'className="br-paper '],
    ['components/artifacts/viewers/StateMessage.tsx', 'br-preview-state__line'],
    ['components/MarkdownContent.tsx', '`biorouter-markdown '],
    ['components/library/LibraryCard.tsx', 'className="br-library-card-scroll"'],
    ['components/decisions/DecisionHistory.tsx', 'className="br-dh-detail__body"'],
    ['components/knowledge/graph/NodePreview.tsx', 'className="br-graph-preview '],
    ['components/knowledge/graph/EdgePreview.tsx', 'className="br-graph-preview '],
    ['components/bottom_menu/FooterCard.tsx', 'br-footer-card__value'],
    ['components/bottom_menu/FooterCard.tsx', 'br-footer-card__detail'],
    ['components/settings/app/AppSettingsSection.tsx', 'className="br-settings-version"'],
    ['components/ui/note.tsx', "['--note-fade-ground' as string]"],
    ['components/models/ModelCheckList.tsx', 'className="br-model-check"'],
    ['components/models/ModelCheckToolSummary.tsx', 'className="br-model-check__fix"'],
    ['components/ui/dialog.tsx', 'data-slot="dialog-description"'],
    ['components/ui/dialog.tsx', 'data-slot="dialog-content"'],
    ['components/ui/sheet.tsx', 'data-slot="sheet-content"'],
    ['components/ui/Tooltip.tsx', 'data-slot="tooltip-content"'],
    ['components/MessageMeta.tsx', "'br-message-actions'"],
    ['components/conversation/SearchBar.tsx', 'className="br-find-overlay"'],
  ])('%s still carries %s', (file, hook) => {
    expect(read(file)).toContain(hook);
  });
});
