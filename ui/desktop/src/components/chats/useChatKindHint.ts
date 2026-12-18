import { usePrivacyTiersEnabled } from '../ConfigContext';
import type { SessionClassification } from '../../api/types.gen';
import { chatKindHint, chatKindOf, chatPrivacyMark, type ChatKindSource } from './chatKind';

/**
 * The words behind a row's glyph, for a surface that shows them in its own hover
 * card or whose button hides the glyph's name under an `aria-label`.
 */
export function useChatKindHint(
  session: ChatKindSource,
  tier: SessionClassification | null | undefined
): string | null {
  return chatKindHint(chatKindOf(session), chatPrivacyMark(tier, usePrivacyTiersEnabled()));
}
