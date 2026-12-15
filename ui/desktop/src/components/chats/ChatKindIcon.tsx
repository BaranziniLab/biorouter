import type { Ref } from 'react';
import { cn } from '../../utils';
import { usePrivacyTiersEnabled } from '../ConfigContext';
import type { SessionClassification } from '../../api/types.gen';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import {
  chatIconFor,
  chatKindHint,
  chatKindOf,
  chatPrivacyMark,
  type ChatKindSource,
} from './chatKind';

interface ChatKindIconProps {
  ref?: Ref<SVGSVGElement>;
  session: ChatKindSource;
  tier?: SessionClassification | null;
  className?: string;
  /**
   * Overrides the default `chat-kind-icon` test id. The sidebar keys its rows
   * by session (`recent-chat-glyph-<id>`) so a suite can assert about ONE row
   * in a list of many; a component that hard-coded one id for every instance
   * would take that away.
   */
  testId?: string;
  /** The active chat uses default ink for the glyph and its lock. */
  isActive?: boolean;
  /**
   * Explain the glyph on hover, for a row with no tooltip of its own. A row that
   * has one (a sidebar row, a tab) puts `useChatKindHint` in it instead, so two
   * never open at once.
   */
  explained?: boolean;
}

/**
 * The shared glyph for a chat's kind and privacy mark.
 *
 * ⚠ **This replaced the dense privacy dot on every chat list.** The dot was a
 * second mark sitting beside an icon that was identical for all six kinds, so a
 * list of chats carried one bit of differentiation (private or not) and none at
 * all about what any row was. Folding the tier into the glyph frees the row and
 * removes a mark the eye had to learn separately.
 *
 * A private chat carries a lock on the kind glyph, in that glyph's ink.
 *
 * ⚠ **It always draws in a 16px slot** (`--icon-row`, authored on
 * `.br-chat-kind-icon` in main.css), whatever size class a caller passes, so a
 * chat glyph never sits a size below the nav icons beside it.
 *
 * ⚠ **It honours the master privacy switch** for the same reason `PrivacyBadge`
 * does (issue #56, DR-15): when nothing is enforcing tiers, a padlocked bubble
 * claiming protection is a false statement. The KIND still renders — that fact
 * is true either way — and only the privacy treatment stands down, to
 * `data-privacy="off"`.
 *
 * ⚠ **A tier no source has read is drawn as NOT YET KNOWN, never as Public** —
 * the kind's unmarked shape, dimmed, with "privacy not yet known" in its name.
 * It rendered `tier ?? 'public'` until 2026-09-14, and a private chat's
 * subagent tabs said Public for seconds on every Settings round-trip and every
 * reload. `ChatPrivacyMark` records the measurement and why "private until
 * confirmed" is not the fix either. A caller with no tier passes none; it must
 * never pass `'public'` to fill the gap.
 */
export function ChatKindIcon({
  ref,
  session,
  tier,
  className,
  testId,
  isActive = false,
  explained = false,
}: ChatKindIconProps) {
  const mark = chatPrivacyMark(tier, usePrivacyTiersEnabled());
  const kind = chatKindOf(session);
  const { Icon, label } = chatIconFor(kind, mark);

  const hint = explained ? chatKindHint(kind, mark) : null;

  const glyph = (
    <Icon
      ref={ref}
      data-testid={testId ?? 'chat-kind-icon'}
      data-chat-kind={kind}
      // `private` | `public` | `unknown` | `off`. The dimming that makes
      // `unknown` look unlike `public` is AUTHORED CSS keyed on this attribute
      // (`.br-chat-kind-icon[data-privacy='unknown']` in main.css), not a
      // Tailwind class here: under BIOROUTER_NO_HMR a newly written utility
      // can silently fail to generate, and this state must not depend on
      // class-scanning having worked.
      data-privacy={mark}
      // `role="img"` + `aria-label`: a bare <svg> with a label is not announced
      // by every screen reader — the same trap the dense dot fell into.
      role="img"
      aria-label={label}
      // Precedence, left to right, last wins: base, body ink, caller.
      className={cn(
        'br-chat-kind-icon flex-none',
        isActive ? 'text-text-default' : 'text-text-muted',
        className
      )}
    />
  );
  if (!hint) return glyph;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{glyph}</TooltipTrigger>
      <TooltipContent side="bottom" align="start">
        {hint}
      </TooltipContent>
    </Tooltip>
  );
}
