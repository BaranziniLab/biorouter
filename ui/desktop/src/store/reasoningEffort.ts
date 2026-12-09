import type { ReasoningEffort } from '../api/types.gen';

export type { ReasoningEffort };

const STORAGE_PREFIX = 'biorouter.reasoningEffort.v2:';

export const REASONING_EFFORTS: ReasoningEffort[] = ['quick', 'normal', 'deep'];
export const DEFAULT_REASONING_EFFORT: ReasoningEffort = 'normal';

export const REASONING_EFFORT_LABELS: Record<ReasoningEffort, string> = {
  quick: 'Quick',
  normal: 'Normal',
  deep: 'Deep',
};

/**
 * One line each, read in the effort item's tooltip (spec 3.7), so no trailing
 * period (copy rules: one-line menu descriptions take none).
 */
export const REASONING_EFFORT_DESCRIPTIONS: Record<ReasoningEffort, string> = {
  quick: 'Fast answers, little exploration',
  normal: "This chat's /effort setting, or the model's default",
  deep: 'More thinking and exploration',
};

/**
 * What the three levels mean, in the InfoTip beside the model menu's Effort slider (R-26): the
 * descriptions above, as the two sentences an InfoTip holds. The slider's thumb is described by
 * it, so a screen reader hears it on focus.
 */
export const REASONING_EFFORT_HELP =
  "Quick answers fast with little exploration, and Deep thinks and explores more. Normal uses this chat's /effort setting, or the model's default.";

export function sessionReasoningScope(sessionId: string): string {
  return `session:${sessionId}`;
}

export function draftReasoningScope(draftKey: string): string {
  return `draft:${draftKey}`;
}

function isReasoningEffort(value: unknown): value is ReasoningEffort {
  return typeof value === 'string' && (REASONING_EFFORTS as string[]).includes(value);
}

const current = new Map<string, ReasoningEffort>();
const listeners = new Map<string, Set<() => void>>();

function storageForScope(scope: string): Storage {
  // Home and unsent tabs belong to their window; established chats travel with
  // their session id when resumed or opened in another window.
  return scope.startsWith('session:') ? localStorage : sessionStorage;
}

export function getReasoningEffort(scope: string): ReasoningEffort {
  if (!current.has(scope)) {
    let effort = DEFAULT_REASONING_EFFORT;
    try {
      const stored = storageForScope(scope).getItem(STORAGE_PREFIX + scope);
      if (isReasoningEffort(stored)) effort = stored;
    } catch {
      // The in-memory choice still works when storage is unavailable.
    }
    current.set(scope, effort);
  }
  return current.get(scope)!;
}

export function setReasoningEffort(scope: string, effort: ReasoningEffort): void {
  if (getReasoningEffort(scope) === effort) return;
  current.set(scope, effort);
  try {
    storageForScope(scope).setItem(STORAGE_PREFIX + scope, effort);
  } catch {
    // The in-memory choice still works when storage is unavailable.
  }
  listeners.get(scope)?.forEach((listener) => listener());
}

export function subscribeToReasoningEffort(scope: string, listener: () => void): () => void {
  let scopedListeners = listeners.get(scope);
  if (!scopedListeners) listeners.set(scope, (scopedListeners = new Set()));
  scopedListeners.add(listener);
  return () => {
    scopedListeners.delete(listener);
    if (scopedListeners.size === 0) listeners.delete(scope);
  };
}

// Another window's write. Registered only where there is a window, so a module that merely imports
// this store (the settings appliers, which a server render or a node test can load) still loads.
function onOtherWindowsWrite(event: StorageEvent): void {
  if (event.key !== null && !event.key.startsWith(STORAGE_PREFIX)) return;
  const scopes = event.key ? [event.key.slice(STORAGE_PREFIX.length)] : [...current.keys()];
  for (const scope of scopes) {
    try {
      if (event.storageArea && event.storageArea !== storageForScope(scope)) continue;
    } catch {
      continue;
    }
    const previous = current.get(scope);
    current.delete(scope);
    if (getReasoningEffort(scope) !== previous) {
      listeners.get(scope)?.forEach((listener) => listener());
    }
  }
}
if (typeof window !== 'undefined') window.addEventListener('storage', onOtherWindowsWrite);

/** Normal yields to the session's /effort setting, as it did before scoping. */
export function reasoningEffortForRequest(effort: ReasoningEffort): ReasoningEffort | undefined {
  return effort === DEFAULT_REASONING_EFFORT ? undefined : effort;
}

/** Transfer before navigation so the new controller's first reply sees the choice. */
export function adoptDraftReasoningEffort(
  draftScope: string,
  sessionId: string,
  submittedEffort: ReasoningEffort
): void {
  setReasoningEffort(sessionReasoningScope(sessionId), submittedEffort);
  // A newer draft choice made while session creation awaited belongs to the
  // next message; do not clear it along with the submitted draft.
  if (getReasoningEffort(draftScope) === submittedEffort) {
    setReasoningEffort(draftScope, DEFAULT_REASONING_EFFORT);
  }
}

export function resetReasoningEffortForTests(): void {
  current.clear();
  listeners.clear();
}
