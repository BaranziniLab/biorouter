import type { UserAttachment } from '../types/message';

// Route cargo is shared with restored and programmatic starts. Keep the first
// Send's provenance in this renderer, scoped to the session that Send created.
const initialComposerSubmits = new Map<
  string,
  { text: string; timer: ReturnType<typeof setTimeout> }
>();

export function holdInitialComposerSubmit(sessionId: string, text: string): void {
  const previous = initialComposerSubmits.get(sessionId);
  if (previous) clearTimeout(previous.timer);
  const timer = setTimeout(() => initialComposerSubmits.delete(sessionId), 30_000);
  initialComposerSubmits.set(sessionId, { text, timer });
}

export function takeInitialComposerSubmit(
  sessionId: string,
  text: string,
  attachments: UserAttachment[] | undefined
): boolean {
  const held = initialComposerSubmits.get(sessionId);
  if (!held) return false;
  clearTimeout(held.timer);
  initialComposerSubmits.delete(sessionId);
  return held.text === text && !attachments?.length;
}
