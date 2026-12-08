import { useEffect } from 'react';
import type { AppWindowSettingId, MainSettingId } from './registry.generated';

/**
 * The owners that live inside a React tree register here, so a window-owned setting a chat changed
 * lands through the owner's own setter (agent-settings S4, `appliers.ts`). Kept apart from
 * `appliers.ts`, which imports every store, so a provider that registers pulls in nothing else.
 */
export type WindowSettingId = AppWindowSettingId | MainSettingId;

export type WindowSettingValues = Partial<Record<WindowSettingId, unknown>>;

/** What a write carries: the change it carries out, and for a chat-scoped setting, the chat. */
export interface ApplyContext {
  changeId?: string;
  sessionId?: string;
}

/** An owner that holds a group of settings in its own state (`ThemeProvider`, the sidebar). */
export interface GroupApplier {
  /** What the owner shows now. Updated by `write` before it returns, so a read back is exact. */
  read: (id: WindowSettingId) => unknown;
  /** Writes the group's values at once. An applier never broadcasts to other windows. */
  write: (values: WindowSettingValues, context: ApplyContext) => void | Promise<void>;
}

const owners = new Map<string, GroupApplier>();

/** Register the owner of a group; returns the unregister. The newest registration wins. */
export function registerGroupApplier(group: string, applier: GroupApplier): () => void {
  owners.set(group, applier);
  return () => {
    if (owners.get(group) === applier) owners.delete(group);
  };
}

export function groupOwner(group: string): GroupApplier | undefined {
  return owners.get(group);
}

/**
 * The chats open in this window, so a chat-scoped change (`this_chat.effort`) is applied only
 * where its chat is open. Never reported: a window that does not hold the chat answers
 * `chat_not_open` instead.
 */
const openChats = new Map<string, number>();

export function noteOpenChat(sessionId: string): () => void {
  openChats.set(sessionId, (openChats.get(sessionId) ?? 0) + 1);
  return () => {
    const count = (openChats.get(sessionId) ?? 1) - 1;
    if (count <= 0) openChats.delete(sessionId);
    else openChats.set(sessionId, count);
  };
}

export function isChatOpenHere(sessionId: string): boolean {
  return openChats.has(sessionId);
}

/** Mark a chat open in this window while the calling component is mounted. */
export function useOpenChatForSettings(sessionId: string | null | undefined): void {
  useEffect(() => (sessionId ? noteOpenChat(sessionId) : undefined), [sessionId]);
}

/** Tests only. */
export function resetWindowOwnersForTests(): void {
  owners.clear();
  openChats.clear();
}
