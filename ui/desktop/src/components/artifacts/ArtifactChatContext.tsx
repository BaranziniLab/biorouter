import {
  createContext,
  useCallback,
  useContext,
  useSyncExternalStore,
  type ReactNode,
} from 'react';
import { EMPTY_ARTIFACT_INDEX, type ArtifactIndex } from './artifactIndex';
import type { ArtifactRenderError } from './panel/useRenderErrors';

/**
 * A chat's artifact index, shared by its transcript and its side panel
 * (artifacts.md 4.3). BaseChat, the History view and a shared chat provide it;
 * nothing does yet.
 *
 * It is a store, not a value: a row asks whether its result is still the
 * current version (`useArtifactStatus`) and re-renders only when that answer
 * changes, so a revision re-renders two rows, never the list.
 */
export interface ArtifactIndexStore {
  get(): ArtifactIndex;
  subscribe(onChange: () => void): () => void;
}

export interface ArtifactChatContextValue {
  index: ArtifactIndexStore;
  /** A frame's render error, for the repair rule of the chat that holds it. */
  onRenderError?: (error: ArtifactRenderError) => void;
}

const ArtifactChatContext = createContext<ArtifactChatContextValue | null>(null);

export function ArtifactChatProvider({
  value,
  children,
}: {
  value: ArtifactChatContextValue;
  children?: ReactNode;
}) {
  return <ArtifactChatContext.Provider value={value}>{children}</ArtifactChatContext.Provider>;
}

export function useArtifactChat(): ArtifactChatContextValue | null {
  return useContext(ArtifactChatContext);
}

/** A store holding one index at a time; `set` tells every reader. */
export function createArtifactIndexStore(
  initial: ArtifactIndex = EMPTY_ARTIFACT_INDEX
): ArtifactIndexStore & { set(index: ArtifactIndex): void } {
  let index = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => index,
    set(next) {
      if (next === index) return;
      index = next;
      for (const listener of [...listeners]) listener();
    },
    subscribe(onChange) {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
  };
}

const noSubscription = () => () => {};

export type ArtifactStatus = 'current' | 'earlier';

/**
 * Whether the result of `callId` is the version `key` shows now. With no
 * provider (a surface that keeps no index) every result is current.
 */
export function useArtifactStatus(key: string, callId: string): ArtifactStatus {
  const chat = useContext(ArtifactChatContext);
  const store = chat?.index;
  const read = useCallback(
    (): ArtifactStatus => (!store || store.get().isCurrent(key, callId) ? 'current' : 'earlier'),
    [store, key, callId]
  );
  return useSyncExternalStore(store ? store.subscribe : noSubscription, read, read);
}
