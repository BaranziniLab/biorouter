import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * D-15's focus surface, on a TAB TRIGGER — where it must not appear.
 *
 * D-15 makes focus a surface shift: `:where(a, button, …):focus-visible` paints
 * `--background-focus`. Radix `TabsTrigger` (`components/ui/tabs.tsx`) renders a
 * `<button role="tab">` and activates on focus, so the focused tab is ALWAYS the
 * active tab — the fill therefore parked itself permanently on the active tab as
 * a grey box around its accent underline. Reported 2026-09-08 ("that weird
 * shade") against the Settings strip, which `settings/providers/ProviderCatalog`
 * reuses.
 *
 * Measured in the running app (Parchment light, `#/settings`) before the fix:
 * a mouse click on `[data-testid="settings-app-tab"]` left
 * `backgroundColor: rgba(0, 0, 0, 0)` (Chrome withholds `:focus-visible` from a
 * mouse-clicked button), but one ArrowLeft inside the strip gave
 * `backgroundColor: rgb(224, 224, 220)` — `--background-focus` = `#e0e0dc` —
 * with `:focus-visible` matching, and the winning rule read off CDP's
 * `CSS.getMatchedStylesForNode` was the D-15 block in `@layer base`. After the
 * fix both paths read `rgba(0, 0, 0, 0)`.
 *
 * ⚠ **Asserted at the SOURCE, and it has to be** — the same reason
 * `composerFocus.test.ts` and `focusSurface.test.ts` give. jsdom has no layout
 * engine, never runs Tailwind, and does not evaluate `:focus-visible`; a
 * component test that focuses a trigger and reads `backgroundColor` sees the
 * resting value and passes whether the rule exists or not.
 *
 * ⚠ **Three arms of the D-15 list match one tab trigger**, which is why the
 * exemption is a `:not([role='tab'])` around the whole list rather than the
 * removal of `[role='tab']` from it: the trigger is a `<button>`, it carries
 * `role="tab"`, and Radix's roving tabindex gives the ACTIVE trigger
 * `tabindex="0"` so it also matches `[tabindex]:not([tabindex='-1'])` — all
 * three verified on the running app. Deleting only the obvious arm is the
 * plausible wrong fix, and it changes nothing on screen.
 */
const CSS = readFileSync(join(__dirname, 'main.css'), 'utf8');
const TABS = readFileSync(join(__dirname, '../components/ui/tabs.tsx'), 'utf8');
const GRAPH = readFileSync(
  join(__dirname, '../components/knowledge/graph/ForceGraphCanvas.tsx'),
  'utf8'
);
const CHAT_SUMMARY = readFileSync(join(__dirname, '../components/ChatSummary.tsx'), 'utf8');

/**
 * Every rule in the file that sets a background on a `:focus-visible` selector,
 * as `[selector, body]`. Comments are stripped first so the prose around the
 * rules — which quotes selectors — can neither satisfy nor trip an assertion.
 */
let cached: Array<[string, string]> | null = null;
function focusVisibleBackgroundRules(): Array<[string, string]> {
  if (cached) return cached;
  const withoutComments = CSS.replace(/\/\*[\s\S]*?\*\//g, '');
  const out: Array<[string, string]> = [];
  const re = /([^{}]*:focus-visible[^{}]*)\{([^}]*)\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(withoutComments))) {
    if (/background(-color)?\s*:/.test(m[2])) out.push([m[1].trim(), m[2].trim()]);
  }
  cached = out;
  return out;
}

/** The D-15 base rule: the one that paints `--background-focus` on a plain control. */
const d15 = focusVisibleBackgroundRules().find(
  ([selector, body]) =>
    body.includes('var(--background-focus)') &&
    /\bbutton\b/.test(selector) &&
    !/prefers-contrast/.test(selector)
);

/**
 * The selectors the D-15 rule excludes, read out of the `:not()` that closes
 * the alternation — `…):not([role='tab'], [role='tabpanel'], …)):focus-visible`.
 * Two roles and a class hook today; a role is what a Radix primitive already
 * carries, the class is what a region with no role opts out with.
 *
 * Read as a SET rather than matched as a literal string, so the assertions do
 * not care what order the entries are written in, but still care that the
 * `:not()` sits around the whole list inside the outer `:where()` (an anchored
 * match on `):not(…)):focus-visible`) rather than inside one alternative — the
 * distinction #182 turned on, and the one a later edit is most likely to lose.
 */
function exemptions(): string[] {
  const match = d15![0].replace(/\s+/g, '').match(/\):not\(([^)]*)\)\):focus-visible$/);
  expect(match, `the D-15 rule's trailing :not() is unrecognisable: ${d15![0]}`).toBeTruthy();
  return match![1].split(',');
}

/**
 * The body of the OS-requested focus-ring block: `@media (prefers-contrast:
 * more), (forced-colors: active) { … }`, brace-matched rather than cut at the
 * first two-space `}`. It is UNLAYERED and sits at the end of main.css (live QA
 * 2026-09-24, P0-5 — inside `@layer base` it lost to every unlayered
 * `outline: none`); `focusFallback.test.ts` asserts where it lives and how it
 * wins. The tests here only ask what it still REACHES. The LAST block with that
 * head is the one: a primitive may adjust its own ring under the same query
 * earlier in the file (the InfoTip's, V4-R3-1).
 */
function osRingBlock(): string {
  const stripped = CSS.replace(/\/\*[\s\S]*?\*\//g, '');
  const head = '@media (prefers-contrast: more), (forced-colors: active) {';
  const start = stripped.lastIndexOf(head);
  expect(start, 'the prefers-contrast block is unrecognisable').toBeGreaterThan(-1);
  let depth = 1;
  let i = start + head.length;
  for (; i < stripped.length && depth > 0; i++) {
    if (stripped[i] === '{') depth++;
    else if (stripped[i] === '}') depth--;
  }
  return stripped.slice(start + head.length, i - 1);
}

describe('a tab trigger takes no focus fill', () => {
  it('still exists, and still fills everything that is not a tab', () => {
    expect(d15, 'the D-15 focus-visible fill rule is no longer recognisable').toBeTruthy();
    expect(d15![1]).toContain('var(--background-focus)');
    expect(exemptions()).toContain("[role='tab']");
  });

  /**
   * The exemption has to survive the two arms that are NOT `[role='tab']`.
   * `button` and `[tabindex]:not([tabindex='-1'])` each match a Radix trigger on
   * their own, so an exemption that merely drops `[role='tab']` from the list
   * leaves the grey box exactly where it was.
   */
  it('exempts them by excluding the whole list, not by dropping one arm', () => {
    const selector = d15![0].replace(/\s+/g, '');
    expect(selector).toMatch(/\bbutton\b/);
    expect(selector).toContain("[tabindex]:not([tabindex='-1'])");
    // The `:not()` closes the alternation and sits inside the outer `:where()`,
    // so it applies to every arm rather than to one alternative within it.
    expect(exemptions()).toContain("[role='tab']");
  });

  /** Specificity 0 is D-15's contract: any component can still opt out. */
  it('keeps the rule at specificity 0 by nesting the :not() inside :where()', () => {
    expect(d15![0].replace(/\s+/g, '').startsWith(':where(')).toBe(true);
  });

  /**
   * The operator's requirement, stated as a property of the whole stylesheet
   * rather than of one rule. Pseudo-element rules are exempt: the underline
   * indicator below paints `::after`, which is the tab's own bar, not a box
   * around the label.
   */
  it('has no rule anywhere that paints a background on a focused tab', () => {
    const offenders = focusVisibleBackgroundRules().filter(([selector]) => {
      if (!/\[role=['"]tab['"]\]/.test(selector)) return false;
      if (/::(after|before)/.test(selector)) return false;
      // A selector that mentions tabs only in order to exclude them is fine —
      // including one that excludes a LIST of roles, which is what the D-15
      // rule became once the panel joined the trigger.
      return !/:not\([^)]*\[role='tab'\][^)]*\)/.test(selector.replace(/\s+/g, ''));
    });
    expect(offenders, `these rules fill a focused tab: ${JSON.stringify(offenders)}`).toEqual([]);
  });

  it('leaves the opt-in focus surface untouched for other controls', () => {
    const filled = focusVisibleBackgroundRules().map(([selector]) => selector);
    expect(filled.some((s) => s.includes('.biorouter-focus-surface:focus-visible'))).toBe(true);
  });
});

describe('a focused tab shows its underline firming instead', () => {
  const UNDERLINE_SELECTOR = ":where([role='tab']:not(.br-tab)):focus-visible::after";
  const LABEL_SELECTOR = ":where([role='tab']:not(.br-tab)):focus-visible";

  function body(selector: string): string {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const match = CSS.match(new RegExp(`${escaped}\\s*\\{([^}]*)\\}`));
    expect(match, `no rule for ${selector}`).toBeTruthy();
    return match![1];
  }

  it('thickens the accent bar and firms the label', () => {
    const bar = body(UNDERLINE_SELECTOR);
    expect(bar).toMatch(/height:\s*3px/);
    expect(bar).toContain('var(--accent-bar)');
    expect(body(LABEL_SELECTOR)).toContain('var(--text-default)');
  });

  /**
   * Never a fill. D-15 kept a tab's focus to the bar and an underline, but live
   * QA round 2 (Q2-49) read the grey underline over the accent bar as "a double
   * underline", so the label's focus mark is now a RING in the neutral focus
   * token — a different shape from the selection bar. The bar itself draws no
   * ring. `focusFallback.test.ts` pins the ring's geometry.
   */
  it('rings the label in the focus token, and never paints a fill', () => {
    for (const selector of [UNDERLINE_SELECTOR, LABEL_SELECTOR]) {
      expect(body(selector)).not.toMatch(/box-shadow/);
      expect(body(selector)).not.toContain('--background-focus');
    }
    expect(body(UNDERLINE_SELECTOR)).not.toMatch(/outline/);
    expect(body(LABEL_SELECTOR)).toContain('outline: 2px solid var(--border-focus)');
    expect(body(LABEL_SELECTOR)).not.toMatch(/text-decoration/);
  });

  /**
   * ⚠ **Unlayered, and that is the whole mechanism** — the same structural check
   * `focusSurface.test.ts` runs. The bar's height and colour come from Tailwind
   * utilities (`after:h-0.5`, `data-[state=active]:after:bg-accent-bar`), and
   * every layered utility beats every `@layer base` rule whatever the
   * specificity. Inside `@layer base` this rule would lose silently, the bar
   * would stay 2px, and nothing here would fail.
   */
  it('is unlayered, so it can reach past the utilities layer', () => {
    const index = CSS.indexOf(UNDERLINE_SELECTOR + ' {');
    expect(index).toBeGreaterThan(-1);
    const before = CSS.slice(0, index);
    let depth = 0;
    const layerStarts: number[] = [];
    for (let i = 0; i < before.length; i++) {
      if (before[i] === '{') {
        if (/@layer\s+[\w\s,-]*$/.test(before.slice(Math.max(0, i - 40), i))) {
          layerStarts.push(depth);
        }
        depth++;
      } else if (before[i] === '}') {
        depth--;
        if (layerStarts.length && layerStarts[layerStarts.length - 1] === depth) {
          layerStarts.pop();
        }
      }
    }
    expect(layerStarts).toHaveLength(0);
  });

  /**
   * The underline half must not reach `.br-tab` (chat header / artifact panel /
   * dock). That component also carries `role="tab"`, draws no underline, and
   * already owns its `::after` — `.br-tab[data-dropbefore='true']::after` is the
   * drag insertion hairline, sized by `top`/`bottom` with no `height`, which a
   * `height: 3px` would over-constrain into a stub.
   */
  it('does not reach .br-tab, which owns its ::after for the drop hairline', () => {
    expect(UNDERLINE_SELECTOR).toContain(':not(.br-tab)');
    expect(CSS).toContain(".br-tab[data-dropbefore='true']::after");
  });

  /**
   * The rule matches nothing without its hook, and the hook is the `after:` bar
   * Radix's trigger draws — so the two are asserted together or they can drift
   * apart silently.
   */
  it('has its hook on the TabsTrigger primitive', () => {
    expect(TABS).toContain('TabsPrimitive.Trigger');
    expect(TABS).toContain("after:content-['']");
    expect(TABS).toContain('data-[state=active]:after:bg-accent-bar');
  });
});

/**
 * The same fill, on the tab PANEL — a bigger instance of the bug #182 fixed, on
 * the same page, found while verifying it.
 *
 * #182 exempted the tab TRIGGER. The panel is a different element and was still
 * matched, by the one arm that cannot tell a control from a page: Radix's
 * `TabsContent` (`components/ui/tabs.tsx`) renders `role="tabpanel"` with
 * `tabindex="0"`, so `[tabindex]:not([tabindex='-1'])` reached it.
 *
 * Measured in the running app before this change (Parchment light, `#/settings`,
 * click a tab then one Tab so focus leaves the strip): the panel had
 * `:focus-visible` matching and `backgroundColor: rgb(224, 224, 220)` —
 * `--background-focus` = `#e0e0dc` — over a **712 × 2676 px** box, i.e. the
 * whole Settings body. CDP's `CSS.getMatchedStylesForNode` named the D-15
 * `@layer base` rule as the one that painted it. The Knowledge view's panel is
 * the same element (772 × 744 px). After the change both read
 * `rgba(0, 0, 0, 0)`.
 *
 * The principle, and the reason this is not just "one more selector": D-15 is
 * written for CONTROLS. A control deepens its own fill because the fill is the
 * size of the thing about to be operated. A region is entered, not operated,
 * and its fill is the size of the page.
 *
 * ⚠ **Asserted at the SOURCE for the reason the block above gives** — jsdom
 * never evaluates `:focus-visible`, so a component test that focuses a panel
 * and reads `backgroundColor` passes whether the rule exists or not.
 */
describe('a tab panel takes no focus fill either', () => {
  it('excludes the panel in the same :not(), around the whole list', () => {
    expect(exemptions()).toContain("[role='tabpanel']");
  });

  /**
   * The plausible wrong fix, and the one that would silently un-focus half the
   * app: the panel is reached ONLY by the `[tabindex]` arm, so deleting that arm
   * also removes the focus surface from every custom control that earns its tab
   * stop with `tabIndex={0}` — the mode radios, the ingest dropzone, the
   * composer's threshold slider. The arm stays; the role is excluded.
   */
  it('keeps the [tabindex] arm that every custom control depends on', () => {
    expect(d15![0].replace(/\s+/g, '')).toContain("[tabindex]:not([tabindex='-1'])");
  });

  /**
   * ⚠ **The trap this fix has, which the trigger fix did not.** Exempting the
   * panel drops the block's `outline: none` along with its fill, and Chrome's
   * UA `:focus-visible { outline: auto 1px -webkit-focus-ring-color }` is
   * underneath it — it was in the same `getMatchedStylesForNode` dump. Without
   * a rule restoring the suppression the grey box is traded for a focus ring
   * drawn around the same 712 × 2676 px body, which is the louder half of what
   * D-15 exists to prevent. Nothing else in the tree sets an outline on a
   * `TabsContent`.
   */
  it('still suppresses the UA focus ring on the panel', () => {
    const match = CSS.replace(/\/\*[\s\S]*?\*\//g, '').match(
      /:where\(\[role='tabpanel'\][^)]*\):focus-visible\s*\{([^}]*)\}/
    );
    expect(match, 'nothing restores `outline: none` on a focused tabpanel').toBeTruthy();
    expect(match![1]).toMatch(/outline:\s*none/);
    // A region gets NO treatment — a fill here would reintroduce the bug under
    // a different selector, and a ring would violate D-15 outright.
    expect(match![1]).not.toContain('--background-focus');
    expect(match![1]).not.toMatch(/box-shadow|background/);
  });

  /** Specificity 0 is D-15's contract; the restoration must not out-rank a component. */
  it('keeps the restoration at specificity 0', () => {
    expect(CSS).toMatch(/:where\(\[role='tabpanel'\][^)]*\):focus-visible/);
  });

  /**
   * The safety valve must NOT be narrowed with the rest. A user who has asked
   * their OS for a stronger signal keeps the ring on the panel, reached through
   * the same `[tabindex]` arm — so the exemption costs a keyboard user nothing
   * they did not opt out of.
   */
  it('leaves the prefers-contrast ring reaching the panel', () => {
    const block = osRingBlock();
    // A bare `[tabindex]` arm reaches the panel's `tabindex="0"` (and, since
    // P0-5, a `tabindex="-1"` row too).
    expect(block.replace(/\s+/g, '')).toContain(',[tabindex]):focus-visible');
    // The panel may be NAMED in the block (it takes the inset offset) but never
    // excluded from it.
    expect(block.replace(/\s+/g, '')).not.toMatch(/:not\([^)]*tabpanel/);
    expect(block).toMatch(/outline:\s*2px solid var\(--ring\)/);
  });

  /**
   * The app's one `role="application"` is the knowledge graph canvas
   * (`knowledge/graph/ForceGraphCanvas.tsx`), a region for the same reason —
   * WAI-ARIA files `application` as a structure role, not a widget one. Measured
   * `rgb(224, 224, 220)` on the same probe. It is exempted from the fill only:
   * it draws its own `outline-none` plus a 2px inset `--border-accent` ring as
   * utilities (measured `rgb(184, 90, 50) 0px 0px 0px 2px inset`), so focus
   * stays visible there without a rule here.
   */
  it('exempts the one other region role, and leaves its own ring in place', () => {
    expect(exemptions()).toContain("[role='application']");
    expect(GRAPH).toContain('role="application"');
    expect(GRAPH).toContain('focus-visible:ring-2');
    expect(GRAPH).toContain('focus-visible:ring-border-accent');
  });

  /**
   * ⚠ **`[role='tablist']` is deliberately NOT here.** Radix's roving-focus
   * group gives the LIST `tabindex="0"` while focus is outside it, so it matches
   * the D-15 arm — but focusing it was measured to redirect into the active
   * trigger within the same event, so it never holds `:focus-visible` and the
   * rule never paints it. Exempting it would assert something no measurement
   * can falsify, which is how a selector list rots.
   */
  it('does not exempt the tablist, which never holds focus', () => {
    expect(exemptions()).not.toContain("[role='tablist']");
  });

  /** The rule matches nothing without its hook, so the two are asserted together. */
  it('has its hook on the TabsContent primitive', () => {
    expect(TABS).toContain('TabsPrimitive.Content');
  });

  /**
   * Stated as a property of the whole stylesheet rather than of one rule: no
   * selector anywhere may paint a background on a focused panel.
   */
  it('has no rule anywhere that paints a background on a focused panel', () => {
    const offenders = focusVisibleBackgroundRules().filter(([selector]) => {
      if (!/\[role=['"]tabpanel['"]\]/.test(selector)) return false;
      // A selector that mentions panels only in order to exclude them is fine.
      return !/:not\([^)]*\[role='tabpanel'\][^)]*\)/.test(selector.replace(/\s+/g, ''));
    });
    expect(offenders, `these rules fill a focused panel: ${JSON.stringify(offenders)}`).toEqual([]);
  });
});

/**
 * The same fill, on a region that has NO role to exempt — the third instance,
 * measured but deliberately left by #185 because its `:not()` keys on roles.
 *
 * The chat summary's scrolling body (`components/ChatSummary.tsx`, the
 * `data-summary-body` div that holds the To do list and the statistics) is
 * given `tabIndex={0}` so a keyboard user can scroll it. That makes it a
 * REGION by #185's argument — entered, not operated — and the `[tabindex]`
 * arm reaches it exactly as it reached the panel. Measured on the real popover
 * (Parchment light, a 15-row list opened with the keyboard so `:focus-visible`
 * was Chrome's own verdict): `backgroundColor: rgb(224, 224, 220)` =
 * `--background-focus` (`#e0e0dc`) over the whole 334 × 240 px list, with the
 * D-15 rule named by CDP's `CSS.getMatchedStylesForNode`. After the change,
 * `rgba(0, 0, 0, 0)` with outline and box-shadow `none`; stripping the class
 * from the live element brought the grey straight back.
 *
 * ⚠ **It cannot take a role, and that is why the hook is a class.** An `<ol>`
 * is a list, and its implicit `list` role is what makes its `<li>` rows list
 * items to a screen reader; `role="region"` would orphan them, and an explicit
 * `role="list"` would be a redundant attribute carried only so a stylesheet
 * could see it. So the region opts out with `.biorouter-focus-region` — an
 * authored selector hook in the same `:not()`, NOT a `focus-visible:bg-*`
 * utility at the call site, for the reason `focusSurface.test.ts` gives: a
 * newly written Tailwind class can silently fail to generate, and a hook that
 * needs nothing generated cannot.
 *
 * ⚠ **Asserted at the SOURCE, like the two blocks above** — jsdom never
 * evaluates `:focus-visible`.
 */
describe('a scroll region with no role opts out of the focus fill by class', () => {
  const HOOK = '.biorouter-focus-region';

  it('excludes the class in the same :not(), around the whole list', () => {
    expect(exemptions()).toContain(HOOK);
    // Still beside the roles, not in place of them.
    expect(exemptions()).toContain("[role='tabpanel']");
  });

  /**
   * The rule matches nothing without its hook, so the two are asserted
   * together. The list keeps its tab stop (the whole reason it is reached), and
   * keeps NO role — the plausible wrong fix is `role="region"`, which would
   * silence the fill and take the rows' list semantics with it.
   */
  it('is carried by the summary body, and the To do list inside it stays a list', () => {
    const tag = CHAT_SUMMARY.match(/<QuotableBox\s[^>]*data-summary-body=""[^>]*>/);
    expect(tag, 'the summary body is no longer recognisable').toBeTruthy();
    expect(tag![0]).toContain('tabIndex={0}');
    expect(tag![0]).toMatch(/className="[^"]*\bbiorouter-focus-region\b/);
    expect(tag![0]).not.toMatch(/\brole=/);
    // A selector hook, never a utility that has to be generated.
    expect(tag![0]).not.toContain('focus-visible:');
    const list = CHAT_SUMMARY.match(/<ol\s[^>]*aria-label=\{summaryCopy\.todoListLabel\}[^>]*>/);
    expect(list, 'the To do list is no longer recognisable').toBeTruthy();
    expect(list![0]).not.toMatch(/\brole=/);
  });

  /**
   * ⚠ The trap #185 hit, again: leaving the D-15 block drops its
   * `outline: none`, and Chrome's UA `:focus-visible { outline: auto }` is
   * underneath. The restoration that covers the panel has to cover the class,
   * or the grey list becomes a ringed list.
   *
   * The suppression stays a suppression: it paints no fill of its own, and it
   * does not carry the edge either. The edge is the unlayered rule asserted
   * below, for the reason the tab underline is unlayered.
   */
  it('still suppresses the UA focus ring on the region', () => {
    const match = CSS.replace(/\/\*[\s\S]*?\*\//g, '').match(
      /:where\(([^)]*)\):focus-visible\s*\{([^}]*)\}/g
    );
    const restoring = (match ?? []).filter(
      (rule) => rule.includes(HOOK) && /outline:\s*none/.test(rule)
    );
    expect(restoring, `nothing restores \`outline: none\` on ${HOOK}`).toHaveLength(1);
    expect(restoring[0]).not.toContain('--background-focus');
    expect(restoring[0]).not.toMatch(/background/);
  });

  /**
   * ⚠ **The half #187 left out, and the reason this block exists twice.**
   * #187 put the class into BOTH arms — the fill exemption and the
   * `outline: none` restoration — so the UA ring was suppressed with nothing in
   * its place. Measured on the running app afterwards (Parchment dark, the real
   * popover, a 3-row list, focus reached with a real Tab so `:focus-visible`
   * was Chrome's own verdict): `backgroundColor`, `outline`, `boxShadow`,
   * `borderWidth` and every `<li>` were byte-identical focused and unfocused —
   * `rgba(0, 0, 0, 0)` / `rgb(244, 240, 230) none 0px` / `none` / `0px`. WCAG
   * 2.4.7 with no indicator at all.
   *
   * The argument recorded for the tabpanel — "the next Tab lands on the first
   * control inside, which has its own indicator" — does not reach here: the list
   * has ZERO focusable children (asserted on the running app) and is its own
   * scroll container, so it is genuinely operable and the tab stop is the whole
   * point. A PANEL is still treated as #185 decided; only the class arm moves.
   *
   * D-15's vocabulary gives the shape: focus is a surface shift, never a ring,
   * and the precedent for a region is the composer's own focus edge
   * (`.biorouter-composer-card:has(textarea:focus)` → `--border-accent`). So the
   * region takes a 1px INSET edge in the same token — no fill, no geometry
   * change, no border to add, and it does not scroll with the list's content.
   *
   * ⚠ **Unlayered, for the reason the tab underline is unlayered.** The D-15
   * block lives in `@layer base`, where a `:where()` rule sits at specificity 0
   * and every Tailwind utility in the `utilities` layer beats it whatever the
   * specificity. A copy of this rule inside `@layer base` would lose silently
   * the first time the `<ol>` gained a `shadow-*` utility, and a focus indicator
   * is the wrong place to depend on that not happening.
   */
  it('gives the region a quiet inset edge instead of nothing', () => {
    const stripped = CSS.replace(/\/\*[\s\S]*?\*\//g, '');
    const re = /([^{}]*:focus-visible[^{}]*)\{([^}]*)\}/g;
    const edges: Array<{ selector: string; body: string; depth: number }> = [];
    let m: RegExpExecArray | null;
    while ((m = re.exec(stripped))) {
      const selector = m[1].trim();
      if (!selector.includes(HOOK)) continue;
      // Naming the hook only in order to exclude it is not an indicator.
      if (new RegExp(`:not\\([^)]*\\${HOOK}[^)]*\\)`).test(selector.replace(/\s+/g, ''))) continue;
      if (!/box-shadow\s*:/.test(m[2])) continue;
      const before = stripped.slice(0, m.index);
      const depth = (before.match(/\{/g) ?? []).length - (before.match(/\}/g) ?? []).length;
      edges.push({ selector, body: m[2].trim(), depth });
    }
    expect(
      edges,
      `nothing draws a focus indicator on ${HOOK}: a keyboard user sees no change at all (WCAG 2.4.7)`
    ).toHaveLength(1);
    // One pixel, inset, in the accent — the composer's edge, not a ring.
    expect(edges[0].body.replace(/\s+/g, ' ')).toContain(
      'box-shadow: inset 0 0 0 1px var(--border-accent)'
    );
    // Still a surface shift, never a fill: D-15's rule for a region is unchanged.
    expect(edges[0].body).not.toMatch(/background/);
    // And never an outline — the suppression above must not be undone here.
    expect(edges[0].body).not.toMatch(/outline\s*:\s*(?!none)/);
    // ⚠ Top level, NOT inside `@layer base`: depth 0 counted in braces.
    expect(
      edges[0].depth,
      `the region's focus edge is inside a layer (depth ${edges[0].depth}); every ` +
        'Tailwind utility would beat it. Author it unlayered, like the tab underline.'
    ).toBe(0);
  });

  /**
   * The safety valve is not narrowed: a user who asked their OS for a stronger
   * signal still gets the ring on the list, through the same `[tabindex]` arm.
   */
  it('leaves the prefers-contrast ring reaching the region', () => {
    const block = osRingBlock();
    expect(block.replace(/\s+/g, '')).toContain(',[tabindex]):focus-visible');
    expect(block).not.toContain(HOOK);
  });

  /** Stated as a property of the whole stylesheet: nothing paints a fill on the hook. */
  it('has no rule anywhere that paints a background on the region', () => {
    const offenders = focusVisibleBackgroundRules().filter(([selector]) => {
      if (!selector.includes(HOOK)) return false;
      // Mentioning the hook only in order to exclude it is fine.
      return !new RegExp(`:not\\([^)]*\\${HOOK}[^)]*\\)`).test(selector.replace(/\s+/g, ''));
    });
    expect(offenders, `these rules fill a focused region: ${JSON.stringify(offenders)}`).toEqual(
      []
    );
  });
});
