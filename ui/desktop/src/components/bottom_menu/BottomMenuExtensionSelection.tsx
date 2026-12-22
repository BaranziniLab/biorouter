import * as React from 'react';
import { useCallback, useEffect, useMemo, useState, useRef } from 'react';
import BuiltInBadge from '../ui/BuiltInBadge';
import { uiCopy } from '../ui/copy';
import { FixedExtensionEntry, useConfig } from '../ConfigContext';
import {
  CAPABILITIES,
  capabilityEntries,
  capabilityEntryKey,
  isCapabilityExtension,
  yieldsToPersonsOwn,
  type CapabilityMeta,
} from '../settings/capabilities/capabilities';
import { isA2uiName } from '../../utils/a2uiName';
import { toastService } from '../../toasts';
import { isBuiltInExtension } from '../settings/extensions/subcomponents/ExtensionList';
import { extensionDisplayName } from '../settings/extensions/extensionDisplayName';
import { ExtensionConfig, getSessionExtensions } from '../../api';
import { userActionHeaders } from '../../utils/userAction';
import { addToAgent, removeFromAgent } from '../settings/extensions/agent-api';
import {
  extensionPairingRefused,
  isBundledPrivateExtension,
} from '../settings/extensions/extensionPrivacy';
import { useBoundProviderTier } from '../privacy/useBoundProviderTier';
import { setExtensionOverride, getExtensionOverrides } from '../../store/extensionOverrides';
import { CATALOG_CHANGED_EVENT } from '../../utils/catalogSubscription';
import {
  OPEN_CURRENT_CHAT_EXTENSIONS_EVENT,
  type SessionToolEventDetail,
} from '../../utils/sessionToolEvents';
import { EXTENSIONS_COPY, TOOLS_COPY } from './copy';
import { PickerDisclosure, PickerPanel, PickerRow, useBuiltInDisclosure } from './PickerPanel';

const NO_EXTENSIONS: ExtensionConfig[] = [];

/**
 * The shipped capabilities a chat may switch on its own, in Settings order.
 *
 * Two are left out, because a per-chat switch would not hold:
 *
 * - **Workspace Control** (`workspace`). In Completely Autonomous mode the agent
 *   puts it back on every turn it may delegate (`Agent::ensure_spawn_extension`,
 *   an auto-injected copy holding the subagent tool and its supervision tools),
 *   and that copy is never saved, so the chat's saved list would read off while
 *   the agent kept delegating.
 * - **Crew** (`crew`). A chat connected with `/crew`, and a Crew task, get these
 *   tools from their grant (`grant_session` and `configure_run_agent` in
 *   `routes/crew.rs`), and only Revoke ends that access. Removing the tools from
 *   one chat left the grant standing (NOVICE-BASELINE F3), which is why the row
 *   left this list in the first place.
 *
 * Both stay switchable in Settings → Chat → Capabilities, as defaults.
 */
const NOT_SWITCHABLE_PER_CHAT: ReadonlySet<string> = new Set(['workspace', 'crew']);
const PER_CHAT_CAPABILITIES: readonly CapabilityMeta[] = CAPABILITIES.filter(
  (capability) => !NOT_SWITCHABLE_PER_CHAT.has(capability.key)
);

/** What the extensions list needs from its picker state (see `useExtensionPicker`). */
export interface ExtensionPicker {
  sessionId: string | null;
  /** Home: a change shapes the next chat only. */
  isHubView: boolean;
  /** The chip's number: extensions the user added, shipped capabilities excluded. */
  activeCount: number;
  /**
   * Whether `activeCount` is this chat's own figure: its extensions have been
   * read (or the read failed, leaving the fallback as the best there is). Home
   * counts the configuration, which is always to hand. Until then the Tools
   * chip shows no number (V2-R7-3).
   */
  answered: boolean;
  /**
   * This chat's read failed: the list shown, if any, is the configuration's
   * fallback, and an empty one must not read as "this chat has none" (A-6).
   * Optional for pickers built by hand in tests; absent means it did not fail.
   */
  failed?: boolean;
  query: string;
  setQuery: (query: string) => void;
  rows: ExtensionRow[];
  toggle: (ext: FixedExtensionEntry, next?: boolean) => void;
  bulk: { label: string; onClick: () => void; disabled: boolean } | null;
  /**
   * The shipped capabilities, switched for this chat behind a disclosure after
   * the person's own rows. Optional so a picker built by hand (a test, a stub)
   * need not describe them; absent means the section is not drawn.
   */
  builtIns?: BuiltInCapabilities;
}

/** The "Built-in capabilities" section of the list (owner, 2026-11-13). */
export interface BuiltInCapabilities {
  /** The capabilities the search matches, in `CAPABILITIES` order. */
  rows: BuiltInCapabilityRow[];
  /** How many are on for this chat (on Home, for the next chat), whatever the search. */
  onCount: number;
  expanded: boolean;
  setExpanded: (expanded: boolean) => void;
}

export interface BuiltInCapabilityRow {
  capability: CapabilityMeta;
  /**
   * The configuration's entry, carrying this chat's state as `enabled`: what
   * `toggle` adds or removes. Absent when the daemon lists no entry for the
   * capability, so there is nothing to add from.
   */
  ext?: FixedExtensionEntry;
  checked: boolean;
  disabled: boolean;
  pending: boolean;
}

export interface ExtensionRow {
  ext: FixedExtensionEntry;
  /** The name a person reads, as the catalogue spells it (see `extensionDisplayName`). */
  title: string;
  pairingRefused: boolean;
  /** Refused here on the catalog's word alone, so the row must not say the daemon refuses it. */
  enforcementUnconfirmed: boolean;
  disabled: boolean;
  pending: boolean;
}

/**
 * The composer's extension list: state, fetches and toggles, without any
 * trigger. `useToolsLists` (`bottom_menu/toolsLists.tsx`, held by the composer's
 * `+`) keeps it for the whole time the composer is mounted, so the `+`'s counts
 * are right before the list is ever opened.
 *
 * @param open whether the list is on screen; opening re-reads the chat's list.
 * @param onOpenRequest called when the app asks to show this chat's extensions
 *   (`OPEN_CURRENT_CHAT_EXTENSIONS_EVENT`).
 */
export function useExtensionPicker(
  sessionId: string | null,
  { open, onOpenRequest }: { open: boolean; onOpenRequest?: () => void }
): ExtensionPicker {
  /**
   * The tier this surface judges a pairing on: the **bound model's**, resolved
   * from a live instance (issue #56).
   *
   * ⚠ **It is deliberately NOT the session's classification.** Gate C asks
   * `privacy_refusal(extension, extension_tier, cap.tier())` where `cap.tier()`
   * is `Provider::tier()` off the bound instance — the session row is not
   * consulted at all. This surface previously passed the session's ratcheted
   * `privacy_tier`, which is `public` until the first turn raises it, so a chat
   * on UCSF Versa (Private) rendered `ucsfomopagent` and `cdwagent` disabled
   * with "Unavailable in this chat (public model)" while the daemon would have
   * dispatched them. `extensionPairingRefused`'s doc claims it matches
   * `privacy_refusal` "exactly"; that is true of the rule and was false of the
   * argument, which is what let the mismatch through.
   *
   * `undefined` while unresolved, and `extensionPairingRefused` judges nothing
   * on it — a tier nobody could read must not wall a working tool.
   */
  const pairingTier = useBoundProviderTier();
  const [searchQuery, setSearchQuery] = useState('');
  const isOpen = open;
  const onOpenRequestRef = useRef(onOpenRequest);
  useEffect(() => {
    onOpenRequestRef.current = onOpenRequest;
  }, [onOpenRequest]);
  // This chat's own extensions, KEYED by the chat they were read for, so a list
  // read for the previous chat is never counted under this one, not even for
  // the one frame before an effect could clear it (V2-R7-3).
  const [sessionRead, setSessionRead] = useState<{
    sessionId: string;
    extensions: ExtensionConfig[];
  } | null>(null);
  // The chat whose first read has settled, answered or failed.
  const [settledFor, setSettledFor] = useState<string | null>(null);
  // The chat whose LAST read failed; cleared by the next read that answers.
  const [failedFor, setFailedFor] = useState<string | null>(null);
  const sessionExtensionsLoaded = sessionRead !== null && sessionRead.sessionId === sessionId;
  const sessionExtensions = sessionExtensionsLoaded ? sessionRead.extensions : NO_EXTENSIONS;
  // A read that lands after the chat changed is dropped: written into the one
  // slot, it would replace the new chat's list with the old chat's.
  const currentSessionRef = useRef(sessionId);
  useEffect(() => {
    currentSessionRef.current = sessionId;
  }, [sessionId]);
  const adoptSessionExtensions = useCallback((readFor: string, extensions: ExtensionConfig[]) => {
    if (currentSessionRef.current !== readFor) return;
    setSessionRead({ sessionId: readFor, extensions });
  }, []);
  const [hubUpdateTrigger, setHubUpdateTrigger] = useState(0);
  const [sessionOverrides, setSessionOverrides] = useState<Map<string, boolean>>(new Map());
  const [pendingExtensionNames, setPendingExtensionNames] = useState<Set<string>>(new Set());
  const [bulkInFlight, setBulkInFlight] = useState(false);
  const [refreshTrigger, setRefreshTrigger] = useState(0);
  const refreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const sessionToggleChainsRef = useRef<Map<string, Promise<boolean>>>(new Map());
  const { extensionsList: allExtensions } = useConfig();
  const isHubView = !sessionId;

  useEffect(() => {
    const handleSessionLoaded = () => {
      if (refreshTimerRef.current) clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = setTimeout(() => {
        refreshTimerRef.current = null;
        setRefreshTrigger((prev) => prev + 1);
      }, 500);
    };

    window.addEventListener('session-created', handleSessionLoaded);
    window.addEventListener('message-stream-finished', handleSessionLoaded);
    // Issue #112. The global inventory is repaired by `ConfigContext`, but this
    // menu also holds the SESSION's own list — the thing that decides whether a
    // row reads as on for this chat — and a catalogue change can move that too
    // (an agent-driven install attaches as it goes). Same debounce as the two
    // above, deliberately: they are the same kind of "something changed
    // underneath us" signal.
    window.addEventListener(CATALOG_CHANGED_EVENT, handleSessionLoaded);

    return () => {
      window.removeEventListener('session-created', handleSessionLoaded);
      window.removeEventListener('message-stream-finished', handleSessionLoaded);
      window.removeEventListener(CATALOG_CHANGED_EVENT, handleSessionLoaded);
      if (refreshTimerRef.current) clearTimeout(refreshTimerRef.current);
    };
  }, []);

  useEffect(() => {
    const openForCurrentChat = (event: Event) => {
      const detail = (event as CustomEvent<SessionToolEventDetail>).detail;
      if (detail?.sessionId === sessionId) onOpenRequestRef.current?.();
    };
    window.addEventListener(OPEN_CURRENT_CHAT_EXTENSIONS_EVENT, openForCurrentChat);
    return () => window.removeEventListener(OPEN_CURRENT_CHAT_EXTENSIONS_EVENT, openForCurrentChat);
  }, [sessionId]);

  useEffect(() => {
    sessionToggleChainsRef.current.clear();
    setSessionOverrides(new Map());
    setPendingExtensionNames(new Set());
  }, [sessionId]);

  // Fetch session-specific extensions or use global defaults
  useEffect(() => {
    let current = true;

    const fetchExtensions = async () => {
      if (!sessionId) {
        return;
      }

      try {
        // With the user's proof: a private chat's extensions are refused to a
        // caller without it (issue #56, QA 2026-09-10).
        const response = await getSessionExtensions({
          path: { session_id: sessionId },
          headers: await userActionHeaders(),
        });

        if (!current) return;
        if (response.data?.extensions) {
          adoptSessionExtensions(sessionId, response.data.extensions);
          setFailedFor(null);
        } else {
          // An answer with no list is not this chat's list either.
          setFailedFor(sessionId);
        }
        setSettledFor(sessionId);
      } catch (error) {
        console.error('Failed to fetch session extensions:', error);
        if (current) {
          setFailedFor(sessionId);
          setSettledFor(sessionId);
        }
      }
    };

    fetchExtensions();

    return () => {
      current = false;
    };
  }, [sessionId, isOpen, refreshTrigger, adoptSessionExtensions]);

  const handleToggle = useCallback(
    (extensionConfig: FixedExtensionEntry, requestedState?: boolean) => {
      const nextEnabled = requestedState ?? !extensionConfig.enabled;
      // No success toast (decision 6.9): the switch is the confirmation, and
      // the scope line's InfoTip says how far the change reaches. On Home,
      // `extensionOverrides` is an in-memory map that `createSession` clears,
      // so it shapes exactly the next chat.
      if (isHubView) {
        setExtensionOverride(extensionConfig.name, nextEnabled);
        setHubUpdateTrigger((prev) => prev + 1);
        return;
      }

      if (!sessionId) {
        toastService.error({
          title: EXTENSIONS_COPY.toggleErrorTitle,
          msg: EXTENSIONS_COPY.startChatFirst,
          traceback: 'No session ID available',
        });
        return;
      }

      const name = extensionConfig.name;
      setSessionOverrides((prev) => new Map(prev).set(name, nextEnabled));
      setPendingExtensionNames((prev) => new Set(prev).add(name));

      const previous =
        sessionToggleChainsRef.current.get(name) ?? Promise.resolve(extensionConfig.enabled);
      const operation = previous.then(async (appliedState) => {
        if (appliedState === nextEnabled) return appliedState;
        try {
          if (nextEnabled) {
            await addToAgent(extensionConfig, sessionId, true);
          } else {
            await removeFromAgent(name, sessionId, true);
          }
          return nextEnabled;
        } catch {
          toastService.error({
            title: EXTENSIONS_COPY.toggleErrorTitle,
            msg: EXTENSIONS_COPY.toggleFailed(extensionDisplayName(extensionConfig), nextEnabled),
          });
          return appliedState;
        }
      });

      sessionToggleChainsRef.current.set(name, operation);
      void operation.then(async () => {
        if (sessionToggleChainsRef.current.get(name) !== operation) return;

        try {
          const response = await getSessionExtensions({
            path: { session_id: sessionId },
            headers: await userActionHeaders(),
          });
          if (sessionToggleChainsRef.current.get(name) !== operation) return;
          if (response.data?.extensions) {
            adoptSessionExtensions(sessionId, response.data.extensions);
          }
        } catch {
          toastService.error({
            title: EXTENSIONS_COPY.refreshErrorTitle,
            msg: EXTENSIONS_COPY.refreshFailed,
          });
        } finally {
          if (sessionToggleChainsRef.current.get(name) === operation) {
            sessionToggleChainsRef.current.delete(name);
            setSessionOverrides((prev) => {
              const next = new Map(prev);
              next.delete(name);
              return next;
            });
            setPendingExtensionNames((prev) => {
              const next = new Set(prev);
              next.delete(name);
              return next;
            });
          }
        }
      });
    },
    [isHubView, sessionId, adoptSessionExtensions]
  );

  // Merge all available extensions with session-specific or hub override state
  const extensionsList = useMemo(() => {
    const hubOverrides = getExtensionOverrides();

    // Shipped capabilities are not among these rows: they have their own
    // section after them (`builtInRows`), which never joins the bulk action or
    // the chip's count.
    const togglable = allExtensions.filter((ext) => !isCapabilityExtension(ext));

    if (isHubView) {
      return togglable.map(
        (ext) =>
          ({
            ...ext,
            enabled: hubOverrides.has(ext.name) ? hubOverrides.get(ext.name)! : ext.enabled,
          }) as FixedExtensionEntry
      );
    }

    const sessionExtensionNames = new Set(sessionExtensions.map((ext) => ext.name));

    return togglable.map(
      (ext) =>
        ({
          ...ext,
          enabled: sessionOverrides.has(ext.name)
            ? sessionOverrides.get(ext.name)!
            : sessionExtensionNames.has(ext.name),
        }) as FixedExtensionEntry
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [allExtensions, sessionExtensions, sessionOverrides, isHubView, hubUpdateTrigger]);

  // The name a person reads for each extension, asked once. It is the one resolver every other
  // surface asks (the Extensions page, the load notice, History), so `cdwagent` is `CDWAgent`
  // here as there and not the key title-cased. The lookup walks the marketplace snapshot, so the
  // search and the sort below read this map instead of asking per comparison.
  const titles = useMemo(
    () =>
      new Map(extensionsList.map((ext): [string, string] => [ext.name, extensionDisplayName(ext)])),
    [extensionsList]
  );
  const titleOf = useCallback(
    (ext: FixedExtensionEntry) => titles.get(ext.name) ?? ext.name,
    [titles]
  );

  // A person searches for what the row says, so the displayed name matches as well as the key.
  const filteredExtensions = useMemo(() => {
    const query = searchQuery.toLowerCase();
    return extensionsList.filter(
      (ext) =>
        ext.name.toLowerCase().includes(query) ||
        titleOf(ext).toLowerCase().includes(query) ||
        (ext.description && ext.description.toLowerCase().includes(query))
    );
  }, [extensionsList, searchQuery, titleOf]);

  // In the order the names read, as the Extensions page lists them; the key breaks a tie.
  const sortedExtensions = useMemo(() => {
    return [...filteredExtensions].sort(
      (a, b) => titleOf(a).localeCompare(titleOf(b)) || a.name.localeCompare(b.name)
    );
  }, [filteredExtensions, titleOf]);

  /**
   * The rows "Enable all" may actually act on.
   *
   * A refused pairing is rendered but not toggleable, so it must not be counted
   * in the bulk label either — otherwise "Enable all (4)" enables three and
   * leaves the fourth looking broken, which is the failure this state exists to
   * remove.
   */
  const toggleableExtensions = useMemo(
    () => sortedExtensions.filter((ext) => !extensionPairingRefused(ext.name, pairingTier)),
    [sortedExtensions, pairingTier]
  );

  /**
   * The chip's number: how many extensions **the user added** to this chat.
   *
   * Two independent decisions, and they are easy to conflate:
   *
   * 1. *What is counted* — user-installed extensions only. Shipped capabilities
   *    (every entry of `CAPABILITIES`: Developer, Biorouter Copilot, Web &
   *    Documents, A2UI, Memory, Knowledge, Application Drafter, Todo, Chat
   *    Recall, Extension Manager, Code Execution, Skills, Workspace Control and
   *    Crew) are excluded; see the note inside. A chat whose only extensions
   *    are capabilities therefore reads `0`, and that is the number meaning
   *    "you have added none", not the v1.89.0 P-04 defect wearing the same face.
   * 2. *Where the number comes from* — the SESSION's extensions, which is what
   *    the agent holds and what History's own per-session "N extensions" column
   *    shows. **Not the enabled state of `extensionsList`**, which is the menu's
   *    config-derived rows: an extension can be listed here and not attached to
   *    this chat, or attached here while off in the config, and the chip must
   *    follow the chat. That half is P-04's fix and it stands.
   *
   * Before the session fetch lands there is nothing session-specific to count,
   * so it falls back to the enabled config — the same fallback `GET
   * /sessions/{id}/extensions` applies server-side. The chip does not SHOW that
   * fallback while the read is out (`answered`, V2-R7-3: it read "Tools 2" and
   * then "Tools 5" on every chat switch); it stands only when the read failed.
   * `sessionOverrides` is layered on top so a toggle moves the chip immediately
   * rather than after the refetch.
   */
  const activeCount = useMemo(() => {
    const hubOverrides = getExtensionOverrides();

    // ⚠ SHIPPED CAPABILITIES DO NOT COUNT. They come with the app, their
    // defaults live in Settings → Chat → Capabilities (a chat switches them in
    // the list's own "Built-in capabilities" section), and nearly every chat
    // has them, so counting them makes the chip a constant with a small
    // number added, which is not what a reader takes it to mean. The number is
    // "extensions I added", and the exclusion uses `isCapabilityExtension`, the
    // same predicate the menu already filters its own contents by, so the chip
    // and the list it labels can never disagree about what an extension is.
    //
    // Session data may arrive before the global catalog; capability identity
    // must not depend on that fetch completing. The session's own entry, or the
    // catalog's, also tells a capability from the person's extension of its name.
    const isShippedCapability = (name: string) =>
      isCapabilityExtension(
        [...sessionExtensions, ...allExtensions].find((ext) => ext.name === name) ?? { name }
      );

    if (isHubView) {
      return allExtensions.filter(
        (ext) =>
          !isCapabilityExtension(ext) &&
          (hubOverrides.has(ext.name) ? hubOverrides.get(ext.name)! : ext.enabled)
      ).length;
    }

    const enabled = new Set(
      sessionExtensionsLoaded
        ? sessionExtensions.map((ext) => ext.name)
        : allExtensions.filter((ext) => ext.enabled).map((ext) => ext.name)
    );
    sessionOverrides.forEach((isEnabled, name) => {
      if (isEnabled) enabled.add(name);
      else enabled.delete(name);
    });
    return [...enabled].filter((name) => !isShippedCapability(name)).length;
    // hubUpdateTrigger re-reads the hub override map, which mutates in place.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    allExtensions,
    sessionExtensions,
    sessionExtensionsLoaded,
    sessionOverrides,
    isHubView,
    hubUpdateTrigger,
  ]);

  const visibleEnabledCount = useMemo(
    () => toggleableExtensions.filter((ext) => ext.enabled).length,
    [toggleableExtensions]
  );

  const handleBulkToggle = useCallback(async () => {
    if (bulkInFlight || pendingExtensionNames.size > 0 || toggleableExtensions.length === 0) {
      return;
    }

    const targetEnabled = visibleEnabledCount === 0;
    const targets = toggleableExtensions.filter((ext) => ext.enabled !== targetEnabled);
    if (targets.length === 0) {
      return;
    }

    setBulkInFlight(true);
    if (isHubView) {
      targets.forEach((ext) => setExtensionOverride(ext.name, targetEnabled));
      setHubUpdateTrigger((prev) => prev + 1);
      setBulkInFlight(false);
      return;
    }

    if (!sessionId) {
      setBulkInFlight(false);
      toastService.error({
        title: EXTENSIONS_COPY.toggleErrorTitle,
        msg: EXTENSIONS_COPY.startChatFirst,
        traceback: 'No session ID available',
      });
      return;
    }

    try {
      setSessionOverrides((prev) => {
        const next = new Map(prev);
        targets.forEach((ext) => next.set(ext.name, targetEnabled));
        return next;
      });
      await Promise.all(
        targets.map((ext) =>
          targetEnabled
            ? addToAgent(ext, sessionId, true)
            : removeFromAgent(ext.name, sessionId, true)
        )
      );
      const response = await getSessionExtensions({
        path: { session_id: sessionId },
        headers: await userActionHeaders(),
      });
      if (response.data?.extensions) {
        adoptSessionExtensions(sessionId, response.data.extensions);
      }
    } catch {
      toastService.error({
        title: EXTENSIONS_COPY.toggleErrorTitle,
        msg: EXTENSIONS_COPY.bulkFailed,
      });
    } finally {
      setSessionOverrides((prev) => {
        const next = new Map(prev);
        targets.forEach((ext) => next.delete(ext.name));
        return next;
      });
      setBulkInFlight(false);
    }
  }, [
    bulkInFlight,
    pendingExtensionNames.size,
    toggleableExtensions,
    visibleEnabledCount,
    isHubView,
    sessionId,
    adoptSessionExtensions,
  ]);

  /**
   * The built-in capabilities, each with this chat's state.
   *
   * A row is on when the chat holds the capability, matched through `capabilityEntryKey`
   * (the daemon sends `Workspace`, the registry says `workspace`). Before the
   * chat's read lands, or after it failed, the configuration stands in, the
   * fallback `activeCount` and the daemon both use. A toggle goes through
   * `handleToggle`, the user extensions' own chain, so it is serialised,
   * pending and refetched the same way, and a removal is saved with the chat
   * (`persist_extension_state`). On Home it writes the override the next chat
   * is created with, as a user extension's does.
   *
   * ⚠ Never part of `activeCount` or of the bulk action: those are about the
   * extensions the person added, and "Disable all" must not strip the shell
   * from a chat.
   */
  const builtInRows = useMemo<BuiltInCapabilityRow[]>(() => {
    const hubOverrides = getExtensionOverrides();
    const entries = capabilityEntries(allExtensions);
    const held = new Set(sessionExtensions.map(capabilityEntryKey));
    // A capability that gave its key up to the person's own extension has no row: theirs is
    // among their extensions, and a switch here would be that extension's.
    const offered = PER_CHAT_CAPABILITIES.filter(
      (capability) =>
        !yieldsToPersonsOwn(capability, [...allExtensions, ...sessionExtensions], allExtensions)
    );
    return offered.map((capability) => {
      const entry = entries.get(capability.key);
      if (!entry) {
        // Nothing to add from; in a chat the read still says whether it is held.
        return {
          capability,
          checked: !isHubView && sessionExtensionsLoaded && held.has(capability.key),
          disabled: true,
          pending: false,
        };
      }
      const checked = isHubView
        ? hubOverrides.has(entry.name)
          ? hubOverrides.get(entry.name)!
          : entry.enabled
        : sessionOverrides.has(entry.name)
          ? sessionOverrides.get(entry.name)!
          : sessionExtensionsLoaded
            ? held.has(capability.key)
            : entry.enabled;
      return {
        capability,
        ext: { ...entry, enabled: checked } as FixedExtensionEntry,
        checked,
        disabled: bulkInFlight,
        pending: pendingExtensionNames.has(entry.name),
      };
    });
    // hubUpdateTrigger re-reads the hub override map, which mutates in place.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    allExtensions,
    sessionExtensions,
    sessionExtensionsLoaded,
    sessionOverrides,
    pendingExtensionNames,
    bulkInFlight,
    isHubView,
    hubUpdateTrigger,
  ]);

  // The same substring test as the person's own rows: the name, the key, the description.
  const matchingBuiltIns = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!query) return builtInRows;
    return builtInRows.filter(
      ({ capability }) =>
        capability.label.toLowerCase().includes(query) ||
        capability.key.toLowerCase().includes(query) ||
        (capability.key === 'a2ui' && isA2uiName(query)) ||
        capability.description.toLowerCase().includes(query)
    );
  }, [builtInRows, searchQuery]);

  const [builtInsExpanded, setBuiltInsExpanded] = useBuiltInDisclosure(
    isOpen,
    searchQuery.trim() !== '' && matchingBuiltIns.length > 0
  );

  const rows = useMemo<ExtensionRow[]>(
    () =>
      sortedExtensions.map((ext) => {
        // §14.5, and the reason it is a *state* rather than an omission:
        // dropping the row is what produces "the OMOP tool is broken". Gate C
        // is invisible in the GUI by construction — it returns `ErrorData` from
        // inside `dispatch_tool_call`, so nothing else in this app will ever
        // tell the user why the tool did nothing. The row stays, disabled, and
        // says why on a visible second line.
        const pairingRefused = extensionPairingRefused(ext.name, pairingTier);
        return {
          ext,
          title: titleOf(ext),
          pairingRefused,
          enforcementUnconfirmed: pairingRefused && !isBundledPrivateExtension(ext.name),
          disabled: bulkInFlight || pairingRefused,
          pending: pendingExtensionNames.has(ext.name),
        };
      }),
    [sortedExtensions, titleOf, pairingTier, bulkInFlight, pendingExtensionNames]
  );

  const bulk =
    toggleableExtensions.length > 0
      ? {
          label:
            visibleEnabledCount === 0
              ? EXTENSIONS_COPY.enableAll(toggleableExtensions.length)
              : EXTENSIONS_COPY.disableAll(visibleEnabledCount),
          onClick: () => void handleBulkToggle(),
          disabled: bulkInFlight || pendingExtensionNames.size > 0,
        }
      : null;

  return {
    sessionId,
    isHubView,
    activeCount,
    answered: isHubView || settledFor === sessionId,
    failed: !isHubView && failedFor === sessionId,
    query: searchQuery,
    setQuery: setSearchQuery,
    rows,
    toggle: handleToggle,
    bulk,
    builtIns: {
      rows: matchingBuiltIns,
      onCount: builtInRows.filter((row) => row.checked).length,
      expanded: builtInsExpanded,
      setExpanded: setBuiltInsExpanded,
    },
  };
}

/**
 * What an empty list says (A-6): a typed query that matches nothing, a list that
 * has not answered yet, a read that failed, or a chat that really has none. Only
 * the last may say there are none: before the answer, or after a
 * failure, that sentence was false while fourteen extensions loaded. And even
 * then it says none were ADDED, and its InfoTip (`extensionsEmptyHelp`) that
 * built-in capabilities stay on: they run in every chat, so "none available"
 * read as nothing running at all.
 */
export function extensionsEmptyText(
  picker: Pick<ExtensionPicker, 'query' | 'answered' | 'failed'> &
    Partial<Pick<ExtensionPicker, 'isHubView'>>
): string {
  if (picker.query) return EXTENSIONS_COPY.noMatch;
  if (!picker.answered) return EXTENSIONS_COPY.loading;
  if (picker.failed) return EXTENSIONS_COPY.loadFailed;
  return picker.isHubView ? EXTENSIONS_COPY.emptyNextChat : EXTENSIONS_COPY.empty;
}

/**
 * The InfoTip beside the empty line (design.md 9.16): only a list that really
 * has none says built-in capabilities stay on. A query that matched nothing, a
 * list still loading or a read that failed has nothing more to explain.
 */
export function extensionsEmptyHelp(
  picker: Pick<ExtensionPicker, 'query' | 'answered' | 'failed'>
): { about: string; text: string } | undefined {
  if (picker.query || !picker.answered || picker.failed) return undefined;
  return { about: EXTENSIONS_COPY.emptyHelpAbout, text: EXTENSIONS_COPY.emptyHelp };
}

/** The extensions list inside the Tools popover. */
export function ExtensionsPanel({
  picker,
  inputRef,
}: {
  picker: ExtensionPicker;
  inputRef?: React.Ref<HTMLInputElement>;
}) {
  const builtIns = picker.builtIns;
  // Drawn while browsing, and under a search only when it matches a built-in.
  const showBuiltIns = !!builtIns && (picker.query.trim() === '' || builtIns.rows.length > 0);
  // A search that found only built-in rows is not "No extensions found".
  const onlyBuiltInsMatch = showBuiltIns && picker.query.trim() !== '' && picker.rows.length === 0;
  return (
    <PickerPanel
      data-testid="tools-extensions-panel"
      listLabel={EXTENSIONS_COPY.listLabel}
      searchPlaceholder={EXTENSIONS_COPY.search}
      query={picker.query}
      onQueryChange={picker.setQuery}
      scopeLabel={picker.isHubView ? TOOLS_COPY.scope.nextChat : TOOLS_COPY.scope.thisChat}
      scopeHelp={picker.isHubView ? EXTENSIONS_COPY.helpNextChat : EXTENSIONS_COPY.helpChat}
      bulk={picker.bulk}
      emptyText={onlyBuiltInsMatch ? null : extensionsEmptyText(picker)}
      emptyHelp={extensionsEmptyHelp(picker)}
      inputRef={inputRef}
      trailing={
        showBuiltIns ? (
          <PickerDisclosure
            data-testid="tools-builtin-capabilities"
            label={EXTENSIONS_COPY.builtInsLabel}
            summary={EXTENSIONS_COPY.builtInsSummary(builtIns.onCount)}
            open={builtIns.expanded}
            onOpenChange={builtIns.setExpanded}
          >
            {builtIns.rows.map(({ capability, ext, checked, disabled, pending }) => (
              <PickerRow
                key={capability.key}
                name={capability.label}
                checked={checked}
                disabled={disabled}
                busy={pending}
                onToggle={() => ext && picker.toggle(ext, !checked)}
                note={ext ? undefined : EXTENSIONS_COPY.builtInUnavailable}
                description={capability.description}
              />
            ))}
          </PickerDisclosure>
        ) : undefined
      }
    >
      {picker.rows.map(
        ({ ext, title, pairingRefused, enforcementUnconfirmed, disabled, pending }) => {
          const [refusal, reason] = enforcementUnconfirmed
            ? [EXTENSIONS_COPY.pairingUnconfirmed, EXTENSIONS_COPY.pairingUnconfirmedReason]
            : [EXTENSIONS_COPY.pairingRefused, EXTENSIONS_COPY.pairingRefusedReason];
          return (
            <PickerRow
              key={ext.name}
              name={title}
              checked={ext.enabled}
              disabled={disabled}
              busy={pending}
              onToggle={() => picker.toggle(ext, !ext.enabled)}
              badge={isBuiltInExtension(ext) ? <BuiltInBadge /> : undefined}
              note={pairingRefused ? refusal : undefined}
              description={
                pairingRefused
                  ? reason
                  : ext.description || (isBuiltInExtension(ext) ? uiCopy.builtInHelp : undefined)
              }
            />
          );
        }
      )}
    </PickerPanel>
  );
}
