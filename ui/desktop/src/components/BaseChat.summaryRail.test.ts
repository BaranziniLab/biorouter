import { readFileSync } from 'node:fs';
import path from 'node:path';
import { renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { createArtifactIndexStore, useOpenFromTranscript } from './artifacts/ArtifactChatContext';

/**
 * Rung 0's wiring in BaseChat (spec 3.5).
 *
 * BaseChat cannot be mounted in jsdom (see `BaseChat.privacy.test.tsx`), so the
 * pieces are exercised on their own (`summary/SummaryHeaderButton.test.tsx`,
 * `hooks/useSummaryRail.test.tsx`, `hooks/useSessionTodos.test.tsx`) and what
 * only BaseChat can get wrong, how they are joined, is pinned at its source.
 */
const source = readFileSync(path.join(process.cwd(), 'src', 'components', 'BaseChat.tsx'), 'utf8');

/** The code without comments, so a sentence about a pattern is not the pattern. */
const code = source.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');

describe('BaseChat: the summary button and the rail', () => {
  it('renders one header button, driven by rung 0 in both of its modes', () => {
    expect(code.match(/<SummaryHeaderButton\b/g) ?? []).toHaveLength(1);
    const start = code.indexOf('<SummaryHeaderButton');
    const element = code.slice(start, code.indexOf('/>', start));
    expect(element).toContain('mode={summaryRail.mode}');
    expect(element).toContain('railShown={summaryRail.shown}');
    expect(element).toContain('railRendered={summaryRail.rendered}');
    expect(element).toContain('onToggleRail={summaryRail.toggle}');
    expect(element).toContain('popoverOpen={reviewOpen}');
    // The button's aria-controls and the rail's id are one value.
    expect(element).toContain('railId={summaryRailId}');
    expect(code).toMatch(/<ChatSummaryRail[\s\S]*?id=\{summaryRailId\}/);
  });

  it('keeps the to-do list live while the popover OR the rail is shown', () => {
    const call = code.slice(
      code.indexOf('useSessionTodos('),
      code.indexOf(');', code.indexOf('useSessionTodos('))
    );
    expect(call).toMatch(/reviewOpen \|\| summaryRail\.shown/);
  });

  it('calls the to-do hook below the rail and above the early return', () => {
    const rail = code.indexOf('useSummaryRail({');
    const todos = code.indexOf('useSessionTodos(');
    const earlyReturn = code.indexOf('if (sessionLoadError)');
    expect(rail).toBeGreaterThan(-1);
    expect(todos).toBeGreaterThan(rail);
    expect(earlyReturn).toBeGreaterThan(todos);
  });

  it('closes the popover when the rail takes its place, or the button turns into the rail’s', () => {
    expect(code).toMatch(
      /if \(summaryRail\.shown \|\| summaryRail\.mode === 'rail'\) setReviewOpen\(false\)/
    );
  });

  it('tells the rail whether a turn is running, so a loaded history appears at rest', () => {
    const call = code.slice(
      code.indexOf('useSummaryRail({'),
      code.indexOf('});', code.indexOf('useSummaryRail({'))
    );
    expect(call).toMatch(/active: summaryActive,/);
    expect(call).toMatch(/chatPhase: summaryRailChatState\.chatPhase,/);
    const state = code.slice(
      code.indexOf('summaryRailChat({'),
      code.indexOf('});', code.indexOf('summaryRailChat({'))
    );
    expect(state).toContain('clean: isCleanConversation,');
    // `LoadingConversation` and the commit before it (summary/useLoadingChat.ts).
    expect(state).toContain('loading: chatLoading,');
    expect(state).toContain('running: isRunningState(chatState),');
    expect(code).toMatch(/const summaryActive = summaryRailChatState\.active;/);
  });

  it('starts a new chat’s first turn in the commit that creates it, with the composer’s FLIP (V2-08)', () => {
    const state = code.slice(
      code.indexOf('summaryRailChat({'),
      code.indexOf('});', code.indexOf('summaryRailChat({'))
    );
    // The commit that sets `isCreatingSession` is the one whose composer FLIP
    // leaves the empty state; the rail must already be in the grid then.
    expect(state).toContain('creatingChat: isCreatingSession,');
    // And the FLIP's layout effect runs first, so the rail's glide finds the
    // composer moving and leaves it alone (useColumnGlide's isAnimating).
    const flip = code.indexOf('translate3d(${deltaX}px, ${deltaY}px, 0)');
    expect(flip).toBeGreaterThan(-1);
    expect(flip).toBeLessThan(code.indexOf('useSummaryRail({'));
  });

  it('merges the two split-box styles after both spreads', () => {
    const spreads = code.indexOf('{...summaryRail.splitPaneProps}');
    expect(code.indexOf('{...artifactPanel.splitPaneProps}')).toBeLessThan(spreads);
    expect(code.indexOf('...summaryRail.splitPaneProps.style')).toBeGreaterThan(spreads);
  });
});

/**
 * The values `summary/summaryRailGeometry.browser.test.ts` stands in for, which
 * Chromium then measures: the composer and the subagent line take the
 * transcript's own chrome, so their edges are the column's at every width.
 */
describe('BaseChat: one left edge for the column, the composer and the subagent line', () => {
  /** The opening tag of the one element carrying `data-preview-area="<area>"`. */
  const openingTag = (area: string) => {
    const marker = `data-preview-area="${area}"`;
    expect(code.split(marker), area).toHaveLength(2);
    const at = code.indexOf(marker);
    return code.slice(code.lastIndexOf('<', at), code.indexOf('>', at) + 1);
  };

  it('gives the composer bar half the column chrome a side, from the constant (V2-R2-1)', () => {
    const bar = openingTag('composer');
    expect(bar).toContain('style={{ paddingInline: CHAT_COLUMN_CHROME / 2, ...chatPendingStyle }}');
    // No utility can override or race it: a responsive `px-4 sm:px-6` made the
    // composer 8px wider than the column below an 816px cell.
    expect(bar).not.toMatch(/\bp[xlr]-|\bsm:p[xlr]-/);
    expect(code).toMatch(
      /import \{\s*CHAT_COLUMN_CHROME\s*(?:,[^}]*)?\} from '\.\/Layout\/yieldLadder';/
    );
  });

  it('wraps the subagent line in the scroll root’s px-1 around its own px-6 (V2-R2-3)', () => {
    expect(openingTag('subheader')).toMatch(/className="flex-shrink-0 px-1"/);
    // The other half lives in SubagentTabHeader: its root takes the viewport's 24px.
    const header = readFileSync(
      path.join(process.cwd(), 'src', 'components', 'subagent', 'SubagentTabHeader.tsx'),
      'utf8'
    );
    expect(header).toMatch(/<Collapsible[\s\S]*?className="px-6"\s*>/);
  });
});

describe('BaseChat: the edits it applies for other areas', () => {
  it('moves the composer by translate only, on the motion tokens', () => {
    expect(code).not.toMatch(/scaleX/);
    expect(code).toMatch(/translate3d\(\$\{deltaX\}px, \$\{deltaY\}px, 0\)/);
    expect(code).toMatch(/\{ duration: DUR\.med, easing: EASE_OUT \}/);
  });

  it('draws the Stop & send banner as a neutral Note, with its sentence in an InfoTip', () => {
    expect(code).toMatch(/<Note\s+tone="neutral"/);
    expect(code).toMatch(/summaryCopy\.stopAndSend\.help\[pendingContinuation\.ownership\]/);
    // The classes it used named no token (`border-border`, `bg-muted`).
    expect(code).not.toMatch(/\bborder-border(?![-\w])|\bbg-muted(?![-\w])/);
  });

  it('has no hand-synced header class and no dead composer hook', () => {
    expect(code).not.toContain('HEADER_ACTION_BUTTON_CLASS');
    expect(code).not.toContain('biorouter-composer-view-transition');
    expect(code).not.toMatch(/\bcoherent\b/);
  });

  it('retries a failed load by mounting the chat again, and still offers the way home', () => {
    // The stream's loadSession runs on mount and clears the error first.
    expect(code).toMatch(/<BaseChatContent\s+key=\{loadAttempt\}/);
    expect(code).toMatch(/onRetryLoad=\{\(\) => setLoadAttempt\(/);
    const card = code.slice(code.indexOf('<EmptyState'), code.indexOf('</MainPanelLayout>'));
    expect(card).toMatch(/variant="secondary"\s+size="sm"\s+onClick=\{onRetryLoad\}/);
    expect(card).toContain('summaryCopy.loadError.retry');
    expect(card).toContain('summaryCopy.loadError.action');
  });

  it('stacks the notices above the composer 4px apart and passes ChatInput no animation flag', () => {
    // Spec 3.7: PrivacyTiersOffNote, PinnedModelNote and the crew access bar keep a 4px gap
    // (Home's Hub uses the same), so a notice reads as a quiet line over the card.
    for (const notice of ['PrivacyTiersOffNote', 'PinnedModelNote', 'ChatCrewAccessBar']) {
      const tag = code.match(new RegExp(`<${notice}\\b[^>]*?/>`))?.[0] ?? '';
      expect(tag, notice).toContain('mb-1');
      expect(tag, notice).not.toContain('mb-2');
    }
    // ChatInput ignores it (the route's one fade is useRouteFade), so BaseChat stops reading it.
    expect(code).not.toMatch(/disableAnimation=\{/);
    expect(code).not.toContain('location.state?.disableAnimation');
  });

  it('puts no titlebar padding on the scroll root: the header band already clears it (V2-13)', () => {
    expect(code).toContain("const contentClassName = 'px-1';");
    expect(code).not.toMatch(/'pt-11'/);
    // The band it relies on renders on every path through the chat.
    expect(code.match(/data-preview-area="header"/g) ?? []).toHaveLength(1);
  });

  it('renames through the one shared helper', () => {
    expect(code).toMatch(/await renameSessionOptimistically\(/);
  });
});

describe('BaseChat: the transcript does not re-render for the rail or the preview (V2-17)', () => {
  const memoStart = code.indexOf('const transcriptList = useMemo(');
  const memoEnd = code.indexOf(']\n  );', memoStart);
  const memo = code.slice(memoStart, memoEnd + 1);
  const element = memo.slice(memo.indexOf('<ProgressiveMessageList'), memo.indexOf('/>') + 2);
  const deps = new Set(
    (memo.slice(memo.lastIndexOf('[')).match(/\b[A-Za-z_]\w*\b/g) ?? []).filter(Boolean)
  );

  it('builds the message list once, inside the memo, and renders that element', () => {
    expect(memoStart).toBeGreaterThan(-1);
    expect(code.match(/<ProgressiveMessageList\b/g) ?? []).toHaveLength(1);
    expect(element.startsWith('<ProgressiveMessageList')).toBe(true);
    // Rendered once: in the transcript slot, unless a new chat's first message
    // is still on its way there (V2-R8-2). Its questions read the pane they are in, whose value is
    // one object per chat, so the list is not drawn again for it.
    expect(code.match(/\btranscriptList\b/g) ?? []).toHaveLength(2);
    expect(code).toMatch(
      /\{firstSend\.message \? \(\s*<FirstSendTranscript[\s\S]*?\/>\s*\) : \(\s*<AskPaneContext\.Provider value=\{askPane\}>\s*\{transcriptList\}\s*<\/AskPaneContext\.Provider>\s*\)\}/
    );
    // Above the early return, so the hook order never changes.
    expect(memoStart).toBeLessThan(code.indexOf('if (sessionLoadError)'));
  });

  it('lists every value the element reads as a dependency', () => {
    const expressions = [...element.matchAll(/=\{([^}]*)\}/g)].map((m) => m[1]).join(' ');
    // Identifiers not reached through a property access; module-level names are stable.
    const read = (expressions.match(/(?<![.\w])[A-Za-z_]\w*/g) ?? []).filter(
      (name) => !['undefined', 'ChatState', 'isUserRow'].includes(name)
    );
    expect(read.length).toBeGreaterThan(10);
    for (const name of read) expect(deps.has(name), name).toBe(true);
  });

  it('depends on nothing the rail, the popover or the preview changes', () => {
    for (const name of [
      'summaryRail',
      'reviewOpen',
      'presentedArtifact',
      'previewMode',
      'previewSideWidth',
      'handleOpenArtifact',
    ]) {
      expect(deps.has(name), name).toBe(false);
    }
  });

  it('opens an artifact through one stable function', () => {
    expect(element).toContain('onOpenArtifact={openArtifactFromTranscript}');
    expect(code).toContain(
      'const openArtifactFromTranscript = useOpenFromTranscript(artifactIndexStore, handleOpenArtifact);'
    );
    // The function is the same for as long as the store is, whatever it is given to call.
    const store = createArtifactIndexStore();
    const opens = [vi.fn(), vi.fn()];
    const { result, rerender } = renderHook(({ open }) => useOpenFromTranscript(store, open), {
      initialProps: { open: opens[0] },
    });
    const first = result.current;
    rerender({ open: opens[1] });
    expect(result.current).toBe(first);
    const file = { kind: 'file', title: 'a.csv', path: '/work/a.csv' } as const;
    first(file);
    expect(opens[0]).not.toHaveBeenCalled();
    expect(opens[1]).toHaveBeenCalledWith(file);
  });
});

/**
 * Vision round 5. The pieces are tested on their own (`useLoadingChatRow`,
 * `summaryRailChat`, `useCostTracking`'s `ledgerSettled`, `ChatSummary`'s empty
 * values, and `BaseChat.costLedger.test.tsx` end to end on the real footer);
 * this pins how BaseChat joins them.
 */
/** The `<ChatInput …>` element BaseChat renders, up to its props spread. */
const chatInputElement = () => {
  const start = code.indexOf('<ChatInput');
  return code.slice(start, code.indexOf('{...customChatInputProps}', start));
};
const summaryPropsBlock = () =>
  code.slice(
    code.indexOf('const summaryProps = {'),
    code.indexOf('};', code.indexOf('const summaryProps = {'))
  );

describe('BaseChat: a chat that is still loading looks like itself (V2-R5-6)', () => {
  it('reads the chat’s row while the transcript loads, above the early return', () => {
    // One hook decides loading, the row and the look (summary/useLoadingChat.ts).
    expect(code.match(/useLoadingChat\(/g) ?? []).toHaveLength(1);
    expect(code).not.toMatch(/useLoadingChatRow\(/);
    expect(code.indexOf('useLoadingChat(')).toBeLessThan(code.indexOf('if (sessionLoadError)'));
    expect(code).toMatch(/const chatLoading = loadingChat\.loading;/);
    expect(code).toMatch(/const loadingChatRow = loadingChat\.row;/);
    expect(code).toMatch(/const loadingChatKnownMessages = loadingChat\.knownMessages;/);
  });

  it('keeps the rail for a loading chat its row says has messages', () => {
    const state = code.slice(
      code.indexOf('summaryRailChat({'),
      code.indexOf('});', code.indexOf('summaryRailChat({'))
    );
    expect(state).toContain('knownToHaveMessages: loadingChatKnownMessages > 0,');
  });

  it('names the chat’s own model on the chip, never the new-chat default', () => {
    expect(code).toMatch(/usePinnedModel\(session \?\? loadingChatRow, pinnedModel\)/);
    expect(code.match(/usePinnedModel\(/g) ?? []).toHaveLength(1);
  });

  it('gives the composer the follow-up placeholder and the ring the chat’s own figure', () => {
    const element = chatInputElement();
    expect(element).toContain('messagesLength={messages.length || loadingChatKnownMessages}');
    // The placeholder follows every message on screen, the first send's row
    // included (summary/useFirstSend.test.tsx), through ChatInput's
    // placeholder-only prop; the row never reaches messagesLength.
    expect(element).toMatch(
      /followUp=\{composerFollowsUp\(\{\s*storedMessages: messages\.length,\s*firstSendShown: !!firstSend\.message,\s*knownMessages: loadingChatKnownMessages,\s*\}\)\}/
    );
    expect(element).not.toMatch(/messagesLength=\{[^}]*firstSend/);
    expect(element.match(/followUp=/g) ?? []).toHaveLength(1);
    expect(element).toMatch(
      /totalTokens=\{\s*loadingChatRow\s*\?\s*\(loadingChatRow\.total_tokens \?\? undefined\)\s*:\s*\(tokenState\?\.totalTokens \?\? session\?\.total_tokens \?\? undefined\)\s*\}/
    );
  });

  it('shows no figure while loading, and reads the to-do list only once the chat is in', () => {
    const props = summaryPropsBlock();
    // The four figures come from one helper (BaseChat.costLedger.test.tsx,
    // summary/useFirstSend.test.tsx), fed the loading state and the first send.
    expect(props).toMatch(
      /\.\.\.summaryFigures\(\{\s*loading: chatLoading,\s*newChat: firstSend\.creating,\s*hasSession: !!session,\s*ledgerSettled,\s*billed: totalSessionTokens,\s*toolCalls: sessionToolCallCount,\s*artifacts: sessionArtifacts\.length,\s*codeDelta,\s*\}\)/
    );
    expect(props).not.toMatch(
      /toolCalls: chatLoading|artifacts: chatLoading|codeDelta: chatLoading/
    );
    expect(props).toContain(
      'todos: chatLoading ? { ...sessionTodos, loading: true } : sessionTodos,'
    );
    expect(props).toContain('hasWorkflow: !!(workflow ?? loadingChatRow?.workflow),');
    const todos = code.slice(
      code.indexOf('useSessionTodos('),
      code.indexOf(');', code.indexOf('useSessionTodos('))
    );
    expect(todos).toMatch(/!chatLoading &&/);
  });
});

/**
 * Round 7: the first open after a reload. The look is decided in
 * `summary/useLoadingChat.ts` (tested there); this pins how BaseChat feeds it
 * and what it does with `pending`.
 */
describe('BaseChat: a chat with no row yet paints nothing, not a new chat (V2-R5-6, round 7)', () => {
  const hookCall = () =>
    code.slice(
      code.indexOf('useLoadingChat({'),
      code.indexOf('});', code.indexOf('useLoadingChat({'))
    );

  it('feeds the hook the store’s state and the cargo a new chat arrives with', () => {
    const call = hookCall();
    expect(call).toContain('sessionId,');
    expect(call).toContain('session,');
    expect(call).toContain('hasLoadError: !!sessionLoadError,');
    expect(call).toContain('chatState,');
    expect(call).toContain('messageCount: messages.length,');
    expect(call).toContain('creatingChat: isCreatingSession,');
    expect(call).toContain(
      'startingWithCargo: !!initialMessage || (initialAttachments?.length ?? 0) > 0,'
    );
    expect(code).toMatch(/const chatPending = loadingChat\.look === 'pending';/);
  });

  it('counts the commit before the load as loading, for the rail and the empty state', () => {
    const state = code.slice(
      code.indexOf('summaryRailChat({'),
      code.indexOf('});', code.indexOf('summaryRailChat({'))
    );
    expect(state).toContain('loading: chatLoading,');
    const clean = code.slice(
      code.indexOf('const isCleanConversation ='),
      code.indexOf(';', code.indexOf('const isCleanConversation ='))
    );
    expect(clean).toContain('!chatLoading &&');
  });

  it('holds the composer bar and the subagent line at opacity 0, reachable, while pending', () => {
    expect(code).toMatch(
      /const chatPendingStyle: React\.CSSProperties \| undefined = chatPending\s*\?\s*\{ opacity: 0, pointerEvents: 'none' \}\s*:\s*undefined;/
    );
    const tag = (area: string) => {
      const at = code.indexOf(`data-preview-area="${area}"`);
      return code.slice(code.lastIndexOf('<', at), code.indexOf('>', at) + 1);
    };
    expect(tag('composer')).toContain('...chatPendingStyle');
    expect(tag('composer')).toContain('aria-busy={chatPending || undefined}');
    expect(tag('subheader')).toContain('style={chatPendingStyle}');
    // Never hidden from the keyboard or a screen reader (spec principle 12).
    expect(code).not.toMatch(/chatPending[^;\n]*(inert|aria-hidden|visibility)/);
  });
});

describe('BaseChat: no figure the usage ledger then withdraws (V2-R5-5)', () => {
  it('waits for this chat’s ledger before the Tokens value', () => {
    // The live stream's counters ride along: in a live chat only `tokenState`
    // moves (a decision chat's reply moves it before the chat record is read
    // again), so keyed on the row alone the ledger went stale until a reload.
    expect(code).toMatch(
      /const \{\s*sessionCosts,\s*modelRows,\s*ledgerSettled,\s*reload: reloadCost,?\s*\} = useCostTracking\(\{\s*session,\s*liveTokens: tokenState,\s*turnRunning: isRunningState\(chatState\),\s*\}\);/
    );
    // The chat's own running state, so the ledger is read again after each turn ends: a side
    // call billed later (a background compaction) moves no counter (2026-11-13).
    expect(code).toContain("import { isRunningState } from '../hooks/chatStreamStore';");
    // The cost card re-reads the ledger when it opens, so a side call billed
    // after the turn (the chat title) is in its cost (#493).
    expect(chatInputElement()).toContain('reloadCost={reloadCost}');
    expect(summaryPropsBlock()).toMatch(/\.\.\.summaryFigures\(\{[\s\S]*?ledgerSettled,/);
    expect(summaryPropsBlock()).not.toContain('summaryTokensValue(');
  });

  it('hands the footer only what footerCostInputs allows, once the ledger is in', () => {
    expect(code).toMatch(
      /const footerCost = footerCostInputs\(\{\s*ready: !!session && ledgerSettled,/
    );
    const element = chatInputElement();
    expect(element).toContain('accumulatedInputTokens={footerCost.accumulatedInputTokens}');
    expect(element).toContain('accumulatedOutputTokens={footerCost.accumulatedOutputTokens}');
    expect(element).toContain('sessionCosts={footerCost.sessionCosts}');
    expect(element).toContain('modelCostRows={footerCost.modelCostRows}');
    // No second path to the counters or the rows.
    expect(element).not.toMatch(/accumulated_(input|output)_tokens/);
    expect(element).not.toMatch(/modelCostRows=\{modelRows\}/);
  });
});

describe('BaseChat: the transcript keeps its newest line through a resize (V2-R6-1)', () => {
  const scrollAreaElement = () =>
    code.slice(
      code.indexOf('<TranscriptScrollArea\n'),
      code.indexOf('>', code.indexOf('paddingY={0}'))
    );

  it('hands the live transcript the follow hook, with the stacked preview and the mount', () => {
    expect(code).toMatch(
      /const transcriptFollow = useTranscriptFollow\(\{\s*scrollRef,\s*isPreviewStacked: artifactPanel\.isStacked,\s*transcriptMounted: !isCleanConversation && !sessionLoadError,\s*\}\);/
    );
    const element = scrollAreaElement();
    expect(element).toContain('anchorBottomOnResize={transcriptFollow.anchorBottomOnResize}');
    expect(element).toContain('onScrollChange={transcriptFollow.onScrollChange}');
    // The stacked-only predicate is gone: it left every other resize unanchored.
    expect(code).not.toContain('anchorBottomOnResize={artifactPanel.isStacked}');
  });

  it('calls the hook above the load-error early return', () => {
    expect(code.indexOf('useTranscriptFollow(')).toBeGreaterThan(-1);
    expect(code.indexOf('useTranscriptFollow(')).toBeLessThan(
      code.indexOf('if (sessionLoadError) {')
    );
  });

  it('settles the list through useTranscriptSettle, with no first-settle force of its own', () => {
    // WS-TRANSCRIPT-1: the first settle used to land on the end whatever the
    // reader had done, which pulled a reader who scrolled up during a long
    // chat's load back to the end (transcriptSettle.browser.test.tsx).
    expect(code).toMatch(
      /const handleRenderingComplete = useTranscriptSettle\(\s*scrollRef,\s*messages\.length,\s*transcriptFollow\.isHolding\s*\);/
    );
    expect(code).toContain('onRenderingComplete={handleRenderingComplete}');
    expect(code).not.toContain('initialRenderRef');
    expect(code.indexOf('useTranscriptSettle(')).toBeLessThan(
      code.indexOf('if (sessionLoadError) {')
    );
    // The settle asks the follow hook, so it is declared after it.
    expect(code.indexOf('useTranscriptSettle(')).toBeGreaterThan(
      code.indexOf('const transcriptFollow = useTranscriptFollow(')
    );
  });

  it('holds a late restore failure below the fold instead of following it (V2-R9-2)', () => {
    // summary/lateRowHold.browser.test.tsx measures it; here, the joins.
    // One failure draws once: the live row only when no stored notice shows it
    // (`placeTurnError`, conversation/turnErrorOnce.test.tsx).
    expect(code).toContain('const turnErrorRow = turnErrorPlacement.row;');
    expect(code).toContain('placeTurnError(turnError, messages)');
    const call = code.slice(
      code.indexOf('useLateRowHold({'),
      code.indexOf('});', code.indexOf('useLateRowHold({'))
    );
    expect(call).toContain('sessionId,');
    expect(call).toContain(
      'transcriptShown: !isCleanConversation && !sessionLoadError && messages.length > 0,'
    );
    expect(call).toContain('row: turnErrorRow,');
    expect(call).toContain('turnRunning: isRunningState(chatState),');
    expect(call).toContain('follow: transcriptFollow,');
    expect(code.indexOf('useLateRowHold({')).toBeLessThan(code.indexOf('if (sessionLoadError) {'));
    // The hold reaches ScrollArea's own growth follow, not only the settle.
    expect(scrollAreaElement()).toContain('followGrowth={transcriptFollow.followGrowth}');
    // The row drawn is the one the hook decided about, and there is one.
    expect(code.match(/<ChatTurnError\b/g) ?? []).toHaveLength(1);
    expect(code).toContain('<ChatTurnError error={turnErrorRow} onRetry={heldRetryTurn} />');
  });

  it('lets a clicked card’s restore win over the end for that one width change', () => {
    const effect = code.slice(
      code.indexOf('const restore = scrollAnchorRestoreRef.current;'),
      code.indexOf('}, [previewMounted, columnGlide, transcriptFollow]);')
    );
    expect(effect).toMatch(
      /if \(restore\) \{\s*transcriptFollow\.keepPlaceForWidthChange\(\);\s*restore\(\);\s*\}/
    );
  });
});

/**
 * Vision V2-R8-2: a new chat's first send. The hook and the rail's figures are
 * exercised in `summary/useFirstSend.test.tsx` on the real list and summary;
 * this pins how BaseChat starts, binds and ends the send.
 */
describe('BaseChat: a new chat’s first message is on screen from the send (V2-R8-2)', () => {
  const creation = () => {
    const start = code.indexOf('setIsCreatingSession(true);');
    return code.slice(start, code.indexOf('if (workflow && textValue.trim())', start));
  };

  it('reads the first send from the store’s messages and what is on screen, above the early return', () => {
    expect(code).toMatch(
      /const firstSend = useFirstSend\(\{\s*sessionId,\s*messageCount: messages\.length,\s*failed: !!turnError \|\| !!sessionLoadError,\s*\}\);/
    );
    expect(code.indexOf('useFirstSend(')).toBeLessThan(code.indexOf('if (sessionLoadError) {'));
  });

  it('starts it in the commit that starts creating the chat, and names the chat once created', () => {
    const block = creation();
    expect(block).toMatch(/^setIsCreatingSession\(true\);\s*firstSend\.begin\(textValue\);/);
    expect(block).toMatch(
      /const newSession = await createSession\([\s\S]*?\);\s*firstSend\.created\(newSession\.id\);/
    );
  });

  it('ends it wherever the composer gets the text back', () => {
    const block = creation();
    // A refused bind and a failed start: both hand the text to the composer.
    expect(block).toMatch(/setIsCreatingSession\(false\);\s*firstSend\.end\(\);\s*return false;/);
    expect(block).toMatch(
      /catch \(err\) \{\s*setIsCreatingSession\(false\);\s*firstSend\.end\(\);\s*return handleCreateSessionError\(err\);/
    );
    expect(block.match(/setIsCreatingSession\(false\)/g)).toHaveLength(2);
    expect(block.match(/firstSend\.end\(\)/g)).toHaveLength(2);
    // A refused first submit gives the text back to the composer.
    expect(code).toMatch(
      /onRefused: \(message, attachments\) => \{\s*endFirstSend\(\);\s*returnInitialMessageToComposer\(/
    );
  });

  it('draws the row in the transcript slot, from the same list as the stored row', () => {
    expect(code).toContain(
      '{messages.length > 0 || workflow || turnError || firstSend.message ? ('
    );
    const element = code.slice(
      code.indexOf('<FirstSendTranscript'),
      code.indexOf('/>', code.indexOf('<FirstSendTranscript')) + 2
    );
    expect(element).toContain('message={firstSend.message}');
    expect(element).toContain('onOpenArtifact={openArtifactFromTranscript}');
  });
});

describe('BaseChat: the composer keeps one identity through a new chat’s first send (WS-COMPOSER-8)', () => {
  // The first send leaves the empty state in the commit that starts creating the
  // chat, so `renderChatInput()` moves from the centred slot to the bar and React
  // mounts a new ChatInput. `composer/composerHandOff.ts` carries the chips'
  // settled state across that remount under `reasoningDraftKey`, so the key must
  // not change on the null to id step.
  it('derives reasoningDraftKey from the tab alone, never from the chat id', () => {
    expect(code).toMatch(
      /const composerDraftKey = terminalKey \? composerDraftKeyForTab\(terminalKey\) : undefined;/
    );
    expect(code).toMatch(
      /const \[anonymousReasoningDraftKey\] = useState\(\(\) => crypto\.randomUUID\(\)\);/
    );
    expect(code).toMatch(
      /const reasoningDraftKey = composerDraftKey \?\? anonymousReasoningDraftKey;/
    );
  });

  it('hands that key to the composer it renders', () => {
    const start = code.indexOf('<ChatInput', code.indexOf('const renderChatInput = () => ('));
    const element = code.slice(start, code.indexOf('/>', start));
    expect(code.match(/<ChatInput\b/g) ?? []).toHaveLength(1);
    expect(element).toContain('reasoningDraftKey={reasoningDraftKey}');
  });
});
