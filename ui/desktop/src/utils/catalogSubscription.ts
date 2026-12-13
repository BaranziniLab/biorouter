import { catalogChanges } from '../api';
import { userActionHeaders } from './userAction';
import type { CatalogChanged, CatalogDelta, CatalogExtensionChange, SettingDelta } from '../api';

/**
 * Issue #112. The renderer's ear on the extension catalogue.
 *
 * An install can succeed on disk while four inventories keep serving stale
 * answers — `ConfigContext.extensionsList`, the Settings list, the composer's
 * picker, and the running agent's own extension manager. Each was repaired by
 * whichever code path happened to write, so an install from *outside* the GUI
 * (`biorouter extension install` in a terminal, an agent, a deep link, a hand
 * edit) repaired none of them and the user needed a new chat or a restart.
 *
 * This is a plain function rather than a hook on purpose: the signal has to
 * reach consumers that are not React components — the `catalog:changed` window
 * event below is what Worktree 5's skill inventory listens on — and a
 * subscription that lived in a provider's state could only ever serve its own
 * tree.
 *
 * ⚠ **The revision is the contract, not the payload.** A consumer that applies
 * `changes` and never refetches drifts the first time two changes race, or the
 * first time it falls further behind than the daemon's buffer holds. Treat a
 * delta as "something moved, go and look", and treat `truncated` as an order to
 * refetch rather than as a warning.
 */

/** The window event non-React consumers listen for. */
export const CATALOG_CHANGED_EVENT = 'catalog:changed';

export interface CatalogSubscriptionOptions {
  /** Called for every delta that reports a change. */
  onChange: (delta: CatalogDelta) => void;
  /**
   * Called for every poll that came back, changed or not: a heartbeat that keeps running while
   * the window is hidden and its timers are throttled (the window's settings snapshot rides it).
   */
  onPoll?: (delta: CatalogDelta) => void;
  /** Injected in tests. Defaults to the generated client. */
  poll?: (since: number, signal?: AbortSignal) => Promise<CatalogDelta | undefined>;
  /** Injected in tests. */
  sleep?: (ms: number) => Promise<void>;
  /** How long to wait after a failed poll before trying again. */
  retryDelayMs?: number;
  /**
   * The revision to resume from. Defaults to 0, which asks the daemon for the
   * current revision without waiting — correct for a genuinely fresh client,
   * and the thing a *restarting* one must not do. See {@link MIN_INTERVAL_MS}.
   */
  since?: number;
}

const DEFAULT_RETRY_MS = 5000;

/**
 * The floor under one turn of the loop.
 *
 * ⚠ This is a blast-radius bound, not a performance tweak, and it exists
 * because of what a poll at `since = 0` costs. A caller that is behind is
 * answered **immediately** rather than parked — correct, and it means a
 * subscription which keeps restarting issues requests as fast as the loopback
 * will carry them. Chromium allows six sockets per host; at a ~1 ms round trip
 * they are all claimed almost at once, and every other request the renderer
 * makes — the model picker's bind, provider model lists, the diagnostics
 * bundle, the chat reply — then queues behind them and never runs. The window
 * stays up and answers nothing.
 *
 * `ConfigContext` no longer restarts the subscription (its effect is
 * mount-once), so nothing should reach this floor. It is kept anyway: this
 * module is exported, the failure it bounds is a dead renderer rather than a
 * slow one, and 40 ms is far below any interval a human perceives.
 */
const MIN_INTERVAL_MS = 40;

const defaultPoll = async (
  since: number,
  signal?: AbortSignal
): Promise<CatalogDelta | undefined> => {
  // The proof (or a browser's stated model) reaches a private chat's setting changes: the daemon
  // shows a chat-scoped change only to a caller who reaches that chat (`routes/catalog.rs`).
  const response = await catalogChanges({
    query: { since },
    signal,
    headers: await userActionHeaders(),
  });
  return response.data;
};

const defaultSleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * Start following the catalogue. Returns a function that stops it.
 *
 * The loop is a long poll: the daemon parks the request until the revision
 * moves or ~25s elapse, so an idle app is not re-establishing a request every
 * few seconds and a change is seen within a network round trip.
 */
export function subscribeToCatalog(options: CatalogSubscriptionOptions): () => void {
  const poll = options.poll ?? defaultPoll;
  const sleep = options.sleep ?? defaultSleep;
  const retryDelayMs = options.retryDelayMs ?? DEFAULT_RETRY_MS;

  let stopped = false;
  let since = options.since ?? 0;
  // ⚠ Stopping must RELEASE the request, not merely ignore its answer. A parked
  // poll holds one of the renderer's six sockets to the daemon for up to 25
  // seconds after the subscription that opened it is gone; without this, a
  // torn-down subscription leaks a socket for every teardown.
  const controller = new AbortController();

  const run = async () => {
    while (!stopped) {
      const startedAt = Date.now();
      let delta: CatalogDelta | undefined;
      try {
        delta = await poll(since, controller.signal);
      } catch {
        // The daemon is restarting, or the machine slept. Back off rather than
        // spinning; the next successful poll re-establishes the cursor.
        await sleep(retryDelayMs);
        continue;
      }
      if (stopped) return;
      if (!delta) {
        await sleep(retryDelayMs);
        continue;
      }

      // ⚠ A revision LOWER than the one we hold means the daemon restarted and
      // its counter went back to zero. Nothing was "undone" — our cursor is
      // simply meaningless now, and holding it would park us forever on a
      // number the daemon will take minutes to climb back to.
      const restarted = delta.revision < since;
      const moved = delta.revision !== since;
      since = delta.revision;

      options.onPoll?.(delta);
      const changed = (delta.changes ?? []).length > 0 || delta.truncated === true;
      if (restarted || (moved && changed)) {
        options.onChange(delta);
        dispatchCatalogChanged(delta);
      }

      // Answered without parking — the caller was behind. Keep a floor under
      // the loop so this can never become a busy wait on the daemon.
      const elapsed = Date.now() - startedAt;
      if (!stopped && elapsed < MIN_INTERVAL_MS) {
        await sleep(MIN_INTERVAL_MS - elapsed);
      }
    }
  };

  void run();
  return () => {
    stopped = true;
    controller.abort();
  };
}

function dispatchCatalogChanged(delta: CatalogDelta) {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent<CatalogDelta>(CATALOG_CHANGED_EVENT, { detail: delta }));
}

/**
 * What one poll moved, field by field (agent-settings design, "Live propagation"). Each consumer
 * handles its own field, so a design that extends the event adds a handler rather than editing
 * one block.
 */
export interface CatalogDeltaParts {
  /**
   * The poll cannot be read change by change: the daemon restarted (no changes, a lower
   * revision) or the buffer overflowed (`truncated`). Every consumer refetches.
   */
  refetchAll: boolean;
  /**
   * The extension inventory moved. Also true for a change that names no field this build reads
   * (a chat's own inventory refresh), which is how every change was read before the split.
   */
  extensions: boolean;
  skills: boolean;
  /** Model setup moved (`CatalogChanged.models`). */
  models: boolean;
  /** Every setting delta, in order. */
  settings: SettingDelta[];
}

export function catalogDeltaParts(delta: CatalogDelta): CatalogDeltaParts {
  const changes = delta.changes ?? [];
  const refetchAll = delta.truncated === true || changes.length === 0;
  const parts: CatalogDeltaParts = {
    refetchAll,
    extensions: refetchAll,
    skills: refetchAll,
    models: refetchAll,
    settings: [],
  };
  for (const change of changes) {
    const extensions = (change.extensions ?? []).length > 0;
    const skills = (change.skills ?? []).length > 0;
    const settings = change.settings ?? [];
    parts.extensions ||= extensions;
    parts.skills ||= skills;
    parts.models ||= change.models === true;
    parts.settings.push(...settings);
    if (!extensions && !skills && change.models !== true && settings.length === 0) {
      parts.extensions = true;
    }
  }
  return parts;
}

/**
 * Every extension key a delta touched, deduplicated.
 *
 * Callers use this to decide what to *offer* — "this chat can now use
 * BiorOffice" — never to decide what is installed. That question is answered by
 * refetching.
 */
export function changedExtensionKeys(delta: CatalogDelta): string[] {
  const keys = new Set<string>();
  for (const change of delta.changes ?? []) {
    for (const extension of change.extensions ?? []) {
      keys.add(extension.key);
    }
  }
  return [...keys];
}

/**
 * Whether this catalogue entry is something **Biorouter ships**, as opposed to
 * something the user installed.
 *
 * `bundled: true` is the flag the daemon sets on its own baseline; the
 * `builtin` and `platform` config shapes are in-process servers that only
 * Biorouter can register, so neither can arrive from a marketplace install.
 * A missing `config` is treated as NOT built-in — the safe direction here is to
 * risk one extra notification, never to silence a real third-party install.
 */
function isShippedWithBiorouter(config: CatalogExtensionChange['config']): boolean {
  if (!config) return false;
  if ('bundled' in config && config.bundled) return true;
  return config.type === 'builtin' || config.type === 'platform';
}

/**
 * The extensions a delta reports as newly installed and enabled **by the
 * user**.
 *
 * ⚠ **Biorouter's own bundled extensions are excluded, and that is the point.**
 * On a first run the daemon writes its baseline — `developer`,
 * `computercontroller`, `autovisualiser`, `memory`, `knowledge`,
 * `agent_drafter` — into the catalogue, and every one of them arrived here as
 * an `added` + `enabled` change. The user then met a fresh install with six
 * stacked "Extension installed. Turn it on for this chat…" toasts for things
 * they had never heard of and had not asked for, on a screen where they had not
 * yet set anything up at all. The notification is worth having for the case it
 * was written for — an install made in another window or another terminal, which
 * this chat can now opt into — and that case is always a third-party extension.
 */
export function newlyInstalledExtensions(
  delta: CatalogDelta
): Array<{ key: string; name: string }> {
  const found = new Map<string, { key: string; name: string }>();
  for (const change of (delta.changes ?? []) as CatalogChanged[]) {
    for (const extension of change.extensions ?? []) {
      if (
        extension.change === 'added' &&
        extension.enabled &&
        !isShippedWithBiorouter(extension.config)
      ) {
        found.set(extension.key, { key: extension.key, name: extension.name });
      }
    }
  }
  return [...found.values()];
}
