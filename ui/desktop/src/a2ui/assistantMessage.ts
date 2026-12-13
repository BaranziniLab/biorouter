import type { Message } from '../api';
import { presentStoredTurnError } from '../components/conversation/ChatTurnError';
import { splitAssistantText } from '../components/transcript/transcriptRhythm';
import { proseOnly } from './answerText';

/** Preserve indentation until Markdown fences are classified. Trimming the first
 * line would turn an indented code example into a live surface. */
export function assistantAnswer(message: Message, visible: string) {
  if (
    message.role !== 'assistant' ||
    message.metadata?.userVisible === false ||
    message.metadata?.provenance ||
    message.metadata?.decisionId ||
    message.metadata?.decisionSummary ||
    !/a2ui/i.test(visible) ||
    message.content.some(
      ({ type }) =>
        type === 'systemNotification' ||
        type === 'toolResponse' ||
        type === 'frontendToolRequest' ||
        type === 'toolConfirmationRequest' ||
        type === 'actionRequired'
    )
  )
    return null;
  const { visibleText: text } = splitAssistantText(message, true);
  if (presentStoredTurnError(text.trim())) return null;
  const prose = proseOnly(text);
  return prose === text ? null : { text, prose };
}
