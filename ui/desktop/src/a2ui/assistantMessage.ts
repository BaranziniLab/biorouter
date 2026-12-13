import type { Message } from '../api';
import { presentStoredTurnError } from '../components/conversation/ChatTurnError';
import { splitAssistantText } from '../components/transcript/transcriptRhythm';
import { isNativeAssistantOutput } from '../types/message';
import { proseOnly } from './answerText';

/** Preserve indentation until Markdown fences are classified. Trimming the first
 * line would turn an indented code example into a live surface. */
export function assistantAnswer(message: Message, visible: string) {
  if (!/a2ui/i.test(visible) || !isNativeAssistantOutput(message)) return null;
  const { visibleText: text } = splitAssistantText(message, true);
  if (presentStoredTurnError(text.trim())) return null;
  const prose = proseOnly(text);
  return prose === text ? null : { text, prose };
}
