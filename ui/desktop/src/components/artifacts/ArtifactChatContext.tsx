import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from 'react';
import type { Message } from '../../api';
import {
  EMPTY_ARTIFACT_INDEX,
  buildArtifactIndex,
  indexedSource,
  type ArtifactIndex,
} from './artifactIndex';
import type { ArtifactSource } from './artifactTypes';
import type { ArtifactRenderError } from './frameMessages';

/**
 * A chat's artifact index, shared by its transcript and its side panel
 * (artifacts.md 4.3). BaseChat, the History view and a shared chat provide it.
 *
 * It is a store, not a value: a row asks whether its result is still the
 * current version (`useArtifactStatus`) and re-renders only when that answer
 * changes, so a revision re-renders two rows, never the list.
 */
export interface ArtifactIndexStore {
  get(): ArtifactIndex;
  subscribe(onChange: () => void): () => void;
}

/**
 * A frame's render error and the figure it is about: the figure's key in the index, its id, and
 * the call that made the version drawn, as far as the frame's host knows them. With none of them
 * the chat goes by the title, and then only when no older figure has it.
 */
export interface FigureRenderError extends ArtifactRenderError {
  artifactKey?: string;
  artifactId?: string;
  callId?: string;
}

export interface ArtifactChatContextValue {
  index: ArtifactIndexStore;
  /** A frame's render error, for the repair rule of the chat that holds it. A saved chat, and a
   * chat the person can only read, has none. */
  onRenderError?: (error: FigureRenderError) => void;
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

/**
 * One store for as long as its host is on screen, holding the host's newest index. The context
 * value made from it never changes, so a new message does not draw every row again.
 */
export function useArtifactIndexStore(index: ArtifactIndex): ArtifactIndexStore {
  const [store] = useState(() => createArtifactIndexStore(index));
  useLayoutEffect(() => store.set(index), [store, index]);
  return store;
}

/** What a saved or a shared chat provides: its index, and nothing to repair with. */
export function useSavedArtifactChat(
  messages: Message[],
  workingDir?: string
): ArtifactChatContextValue {
  const index = useArtifactIndexStore(
    useMemo(() => buildArtifactIndex(messages, workingDir), [messages, workingDir])
  );
  return useMemo(() => ({ index }), [index]);
}

/**
 * What a transcript's cards open with: `open`, asked for the artifact as the chat knows it. One
 * function for as long as the chat is on screen, so a panel that opens or closes draws no row again.
 */
export function useOpenFromTranscript(
  index: ArtifactIndexStore,
  open: (artifact: ArtifactSource) => void
): (artifact: ArtifactSource) => void {
  const latest = useRef(open);
  latest.current = open;
  return useCallback((artifact) => latest.current(indexedSource(index.get(), artifact)), [index]);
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
