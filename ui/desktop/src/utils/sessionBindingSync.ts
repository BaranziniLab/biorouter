/**
 * Round 3 / N1 — keeping the renderer's copy of a chat's BINDING fresh.
 *
 * # Why this exists
 *
 * The composer must state the model a chat actually runs on, and that is the
 * chat's own session row: `restore_provider_from_session` binds
 * `session.provider_name` + `session.model_config` whenever either is set, and
 * only falls back to the app-wide selection for a chat that names neither.
 *
 * ⚠ **That premise was HALF true when it was written, and the missing half was
 * finding M4.** `restore_provider_from_session` binds the row once, at resume,
 * and nothing afterwards told a live agent that the row had moved. So while an
 * agent existed, the row was not what the chat ran on — it was what the chat
 * ran on the last time one was built. Measured: `biorouter session --resume …
 * --provider …` rewrote the row from another process, this module's feed carried
 * the change, the chip adopted it, and `token_events` then recorded the OLD
 * model for the next turn. Everything here is downstream of the daemon making
 * the sentence true: Gate B (`Agent::reply`) now rebinds from the row whenever
 * the row names a different provider or model, so a turn's own frame and the
 * row it re-reads afterwards state the same thing. Reading a fresh row is
 * therefore worth doing because it agrees with the turn, not because it
 * overrules one.
 *
 * The renderer cannot simply prefer the row, though, because its copy of the
 * row is a cache. `ChatStreamController` reads it once (from `/agent/resume`)
 * and then only ever patches it; nothing refetches it. So a per-chat model
 * switch — which writes the row through `updateAgentProvider` and the global
 * default through `setConfigProvider`, in that order — left the daemon with the
 * two in step and this renderer holding the value from BEFORE the switch. A
 * composer preferring the row would answer the switch by showing the model the
 * user had just switched away from. That regression is why PR #192 shipped the
 * override only for the case where the privacy barrier proves the selection
 * cannot run here.
 *
 * The fix is to make the cached row fresh rather than to guess around it, and
 * this module is one of the two halves. `changeModel` announces the binding it
 * just wrote, the controller for that session patches its snapshot
 * SYNCHRONOUSLY, and only then does the global selection move. There is
 * therefore no render in which the row is stale — during the gap the row holds
 * the NEW binding and the selection still holds the old one, which is the
 * direction that shows the user what they just chose.
 *
 * The other half is `ChatStreamController.refreshSessionBinding`, which
 * re-reads the row after a turn: a turn can change `privacy_tier` (the ratchet)
 * and the bound provider in ways only the daemon knows, so those cannot be
 * announced from here.
 *
 * ⚠ **A receiver must move the turn-reported PIN as well as the row.** The
 * daemon reports each turn's own binding (`PrivacyProviderPinned`), and
 * `privacy/pinnedModel.ts` prefers that pin over the row — so a receiver that
 * patched only the row would be overruled by the previous turn's pin and would
 * keep naming the model the user just switched away from. An accepted bind is
 * the later, equally authoritative statement of the same fact.
 *
 * ⚠ **Announce only what the daemon accepted.** `updateAgentProvider` can be
 * refused — Gate A returns 409 for a public model on a private chat — and a
 * refused switch leaves the row exactly as it was. The announcement therefore
 * belongs after that call has resolved, never beside the optimistic UI update.
 *
 * ⚠ **It DOES cross windows now, and the objection that said it should not is
 * answered rather than dropped.** That objection was: a second window's own
 * `ModelAndProviderContext` is not updated by this event, so broadcasting the
 * binding would make one of the two facts cross and not the other. It is
 * answered by what the two facts are *for*. The row says what a chat RUNS on;
 * the selection says what a NEW chat will run on. A window that hears "chat X is
 * now bound to Y" learns something true about chat X and nothing at all about
 * its own next new chat — which is exactly right, because a per-chat switch made
 * over there is not a statement about new chats over here.
 *
 * What must NOT cross is a claim the receiver cannot check. So the receiver
 * treats an announcement about a chat it holds as authoritative (the daemon
 * accepted the write before it was announced) and ignores everything else.
 *
 * # The second fact crosses too — F3
 *
 * This header used to end the objection above with "the global default does
 * move underneath both windows, and each picks it up from its own config read".
 * **Each window read it once, when it mounted, and never again.** Measured on
 * 2026-09-10 (provider QA, finding F3): switch the app-wide model in window 1 and
 * window 2's chip never moved — it went on reading `gpt-5.5-2026-04-24 (Private
 * model, UCSF)` while the chat it started bound `claude_code`, because
 * `/agent/start` binds whatever `config.yaml` says at that instant. The session
 * was classified `public` correctly; the label the user acted on was the lie.
 *
 * So the app-wide selection has its own announcement on this same channel
 * ({@link announceAppModelSelection}). It differs from the binding in one way
 * that matters: it is a **nudge, never a payload**. A binding is a fact about
 * one row that the daemon accepted before it was announced; the selection is
 * one pair of config keys that any window, the CLI or a hand edit may be
 * rewriting at the same moment, and two announcements can arrive in the
 * opposite order from the two writes they describe. A receiver that applied the
 * values would end on whichever message arrived last; one that re-reads the
 * daemon ends on whichever WRITE landed last, which is what `/agent/start` will
 * bind. The same reason `catalogSubscription` refetches rather than applying a
 * delta.
 */

export interface SessionBindingChange {
  /** The chat whose row was rewritten. */
  sessionId: string;
  /** The provider id the daemon accepted, e.g. `versa_azure`. */
  provider: string;
  /** The model name the daemon accepted, e.g. `gpt-5.5-2026-04-24`. */
  model: string;
  /**
   * The context window sent with the bind, when the picker knew one.
   *
   * Carried so a patched row cannot end up naming one model beside another's
   * window. `undefined` means "not known here" and clears the stale value
   * rather than keeping it — the daemon derives the real limit, and the
   * post-turn refresh brings it back.
   */
  contextLimit?: number | null;
}

type Listener = (change: SessionBindingChange) => void;

const listeners = new Set<Listener>();

/**
 * The wire form of {@link announceAppModelSelection}: a kind and nothing else.
 *
 * ⚠ No provider, no model — deliberately, and not for brevity. See "The second
 * fact crosses too" above: a receiver that could read the values off the message
 * would eventually be written to apply them, and applying them is the race.
 */
export const APP_MODEL_SELECTION_MESSAGE = { kind: 'app-model-selection' } as const;

type AppModelSelectionListener = () => void;

const appSelectionListeners = new Set<AppModelSelectionListener>();

/**
 * Run before every listener above, whatever order they subscribed in. A window's
 * `ConfigContext` forgets the config answers it reuses here: its listeners re-read the
 * pair from the daemon, and a reused answer would hand them the value the nudge was
 * sent to replace. A provider's effects subscribe after its children's, so an ordinary
 * listener could not be relied on to run first.
 */
const appSelectionInvalidations = new Set<AppModelSelectionListener>();

function notifyAppSelectionListeners(): void {
  for (const invalidate of [...appSelectionInvalidations]) invalidate();
  for (const listener of [...appSelectionListeners]) listener();
}

// ── Cross-window broadcast ────────────────────────────────────────────────
// Same mechanism and same channel shape as `sessionNameSync`: BroadcastChannel
// reaches every React subtree in this renderer AND every other BrowserWindow of
// the same origin, which is what a second Biorouter window is. ONE channel
// carries both facts, told apart by shape: a binding names a session, the
// selection nudge names a `kind` and no session.

let channel: BroadcastChannel | null = null;
function getChannel(): BroadcastChannel | null {
  if (channel) return channel;
  if (typeof BroadcastChannel === 'undefined') return null;
  channel = new BroadcastChannel('biorouter:session-binding');
  channel.onmessage = (event: MessageEvent) => {
    const data = event.data as
      | SessionBindingChange
      | typeof APP_MODEL_SELECTION_MESSAGE
      | null
      | undefined;
    if (data && (data as { kind?: unknown }).kind === APP_MODEL_SELECTION_MESSAGE.kind) {
      notifyAppSelectionListeners();
      return;
    }
    const change = data as SessionBindingChange | null | undefined;
    // Shape-checked, not trusted: this arrives from another window and a
    // malformed message must not patch a row with `undefined`.
    if (!change || !change.sessionId || !change.provider || !change.model) return;
    for (const listener of [...listeners]) listener(change);
  };
  return channel;
}

/** Subscribe to model-switch announcements. Returns the unsubscribe. */
export function subscribeSessionBindingChanges(listener: Listener): () => void {
  // Lazy-init so a test environment without `BroadcastChannel` still loads the
  // module, exactly as `sessionNameSync` does.
  getChannel();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * Announce a binding the daemon has already accepted for `sessionId`.
 *
 * Local listeners are called SYNCHRONOUSLY: the caller is mid-switch, and the
 * point of the announcement is that no render happens between the write landing
 * and this renderer knowing about it. The broadcast to other windows follows and
 * is inherently asynchronous — a second window learning a moment later is the
 * ordinary case, and it has nothing on screen that the delay could make wrong.
 */
export function announceSessionBinding(change: SessionBindingChange): void {
  for (const listener of [...listeners]) listener(change);
  getChannel()?.postMessage(change);
}

/**
 * Subscribe to "the app-wide model selection may have moved". Returns the
 * unsubscribe.
 *
 * The listener gets no values, only the nudge: re-read `BIOROUTER_PROVIDER` /
 * `BIOROUTER_MODEL` from the daemon and state what comes back. Subscribe from a
 * MOUNT (`ModelAndProviderProvider`'s effect), never from a lookup — a
 * subscription is a side effect, and one hung off a getter runs in every test
 * that calls the getter.
 */
export function subscribeAppModelSelectionChanges(listener: () => void): () => void {
  getChannel();
  appSelectionListeners.add(listener);
  return () => {
    appSelectionListeners.delete(listener);
  };
}

/**
 * Announce that `BIOROUTER_PROVIDER` / `BIOROUTER_MODEL` were just written.
 *
 * Call it AFTER the write resolved: a receiver re-reads the daemon, and a nudge
 * that outran its write would re-read the value it was sent to replace — and
 * then, with nothing further to wake it, keep stating it.
 *
 * Local listeners run synchronously, as {@link announceSessionBinding}'s do, so
 * the window that wrote re-reads too. That is not redundant: the writer is not
 * always `ModelAndProviderContext` itself (onboarding writes these keys
 * through `ConfigContext.upsert`), and a read issued after the write
 * is what settles a race with another window's write.
 */
export function announceAppModelSelection(): void {
  notifyAppSelectionListeners();
  getChannel()?.postMessage({ ...APP_MODEL_SELECTION_MESSAGE });
}

/**
 * Be told of every app model selection announcement BEFORE any listener of
 * {@link subscribeAppModelSelectionChanges}. For dropping cached reads only: the callback
 * must not read anything itself. Returns the unsubscribe.
 */
export function subscribeAppModelSelectionInvalidation(invalidate: () => void): () => void {
  getChannel();
  appSelectionInvalidations.add(invalidate);
  return () => {
    appSelectionInvalidations.delete(invalidate);
  };
}
