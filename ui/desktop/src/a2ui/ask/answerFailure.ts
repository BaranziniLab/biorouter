import { COMPOSER_COPY } from '../../components/composer/copy';
import { isConnectionError } from '../../utils/conversionUtils';
import { isDaemonRestarted } from '../../utils/startChatFailure';

/** What the desktop's proxy answers when the background service cannot be reached (`daemonRuntime.ts`). */
const UNREACHABLE_CODE = 'daemon_unavailable';

const text = (value: unknown) => (typeof value === 'string' ? value.trim() : '');

/**
 * The failure's own words, said once: what an `Error` says, the text a plain refusal is, or the
 * first words of a refusal's body. Never its field names, which say nothing to a person.
 */
function wordsOf(failure: unknown): string {
  if (failure instanceof Error) return text(failure.message);
  if (typeof failure === 'string') return text(failure);
  if (!failure || typeof failure !== 'object') return '';
  const body = failure as Record<string, unknown>;
  return ['message', 'error', 'detail', 'reason'].map((key) => text(body[key])).find(Boolean) ?? '';
}

/**
 * The one sentence under a question whose answer did not reach Biorouter. The generated client
 * throws the response body, so a restarted or unreachable service is told by the proxy's code.
 */
export function answerFailureText(failure: unknown): string {
  if (isDaemonRestarted(failure)) return COMPOSER_COPY.answerNotSentRestarted;
  const code =
    failure && typeof failure === 'object' ? (failure as { code?: unknown }).code : undefined;
  if (code === UNREACHABLE_CODE || isConnectionError(failure))
    return COMPOSER_COPY.answerNotSentUnreachable;
  const words = wordsOf(failure);
  return words ? `${COMPOSER_COPY.answerNotSent} ${words}` : COMPOSER_COPY.answerNotSent;
}
