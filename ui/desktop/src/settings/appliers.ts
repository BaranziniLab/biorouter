import type { SettingDelta } from '../api';
import { readLinkTarget, writeLinkTarget } from '../components/artifacts/linkPreference';
import { setSidebarChatView } from '../components/BioRouterSidebar/useSidebarChatView';
import {
  readSidebarChatView,
  type SidebarGroupBy,
  type SidebarSortBy,
} from '../components/BioRouterSidebar/sidebarChatView';
import {
  readSummaryRailPreference,
  setSummaryRailPreference,
} from '../components/Layout/summaryRailPreference';
import { readDictationViewer, writeDictationViewer } from '../components/dictation/dictationViewer';
import { homeUsageRangeStore } from '../components/sessions/homeUsageRange';
import { forgetSettings } from '../components/settings/lastKnown';
import { currentFontSize, setFontSize, type FontSize } from '../hooks/useFontSize';
import {
  getReasoningEffort,
  sessionReasoningScope,
  setReasoningEffort,
  type ReasoningEffort,
} from '../store/reasoningEffort';
import type { FnCombination, FnModifier } from '../utils/fnGesture';
import type { UsageRange } from '../utils/usageStats';
import { applyMenuBarDock } from './menuBarDock';
import {
  SETTINGS_REGISTRY,
  WINDOW_SETTINGS,
  isSettingId,
  type WindowValueType,
} from './registry.generated';
import { announceSettingChanges, parseSettingDeltaId } from './useSettingValue';
import {
  groupOwner,
  isChatOpenHere,
  type ApplyContext,
  type WindowSettingId,
  type WindowSettingValues,
} from './windowOwners';

export {
  registerGroupApplier,
  useOpenChatForSettings,
  type ApplyContext,
  type GroupApplier,
  type WindowSettingId,
} from './windowOwners';

/**
 * The window side of the settings channel (agent-settings S4).
 *
 * The daemon never writes `localStorage` or the main process's files. For a window-owned or
 * main-owned setting a chat changed, it publishes a delta with the value and waits; every window
 * applies it here through the owner's own function and answers on `PUT /settings/client-state`
 * (`clientState.ts`), and the daemon journals the first window that applied it.
 *
 * One rule for every applier: **it never broadcasts** to other windows, because every window
 * receives the delta and applies it itself. A main-owned write carries the change id, and main
 * carries out each change once however many windows ask.
 */

/** How one window-owned or main-owned setting is read and written in this window. */
export interface Applier {
  /**
   * The value this window holds now, or `undefined` when its owner is not here (no appearance
   * controls mounted, a bridge without the method), which answers the delta as refused.
   */
  read: (context: ApplyContext) => unknown;
  /** Writes through the owner's function. A group writer, when the group has one, is used instead. */
  write: (value: unknown, context: ApplyContext) => void | Promise<void>;
  /** Never applied from a delta: a held entry, or one only the person sets. */
  refusal?: string;
}

const PERSON_ONLY = 'Only the person changes this, in Settings.';

const refused = (refusal: string): Applier => ({
  read: () => undefined,
  write: () => undefined,
  refusal,
});

/** An owner that registers itself (`windowOwners.ts`): read and write go through it. */
const owned = (group: string, id: WindowSettingId): Applier => ({
  read: () => groupOwner(group)?.read(id),
  write: (value, context) => groupOwner(group)?.write({ [id]: value }, context),
});

/** A field of one stored object, written with its group (`GROUP_WRITERS`). */
const field = (read: () => unknown): Applier => ({ read, write: () => undefined });

/** Optional-called: a `biorouter serve` page's bridge has none of the main process's methods. */
const bridge = () => (typeof window === 'undefined' ? undefined : window.electron);

function readShowPricing(): boolean {
  try {
    return localStorage.getItem('show_pricing') !== 'false';
  } catch {
    return true;
  }
}

function writeShowPricing(show: boolean): void {
  try {
    localStorage.setItem('show_pricing', String(show));
  } catch {
    // Storage closed: costs keep their current visibility.
  }
  // The same in-window event the Settings switch sends, which the cost readout hears. A real
  // `StorageEvent` naming the key: a bare `storage` event has no `key`, and a listener that reads
  // one (the reasoning-effort store's) threw on it.
  window.dispatchEvent(
    new StorageEvent('storage', { key: 'show_pricing', newValue: String(show) })
  );
}

async function anywhereView() {
  return (await bridge()?.dictationAnywhereGet?.()) ?? undefined;
}

async function fnView() {
  return (await bridge()?.dictationFnGet?.()) ?? undefined;
}

/**
 * One applier for every window-owned and main-owned setting. The `Record` makes a missing one a
 * compile error, and `appliers.test.ts` checks that held and person entries refuse.
 */
export const APPLIERS: Record<WindowSettingId, Applier> = {
  'appearance.theme': owned('appearance', 'appearance.theme'),
  'appearance.palette': owned('appearance', 'appearance.palette'),
  'appearance.text_size': {
    read: () => currentFontSize(),
    write: (value) => setFontSize(value as FontSize),
  },
  'layout.sidebar_width': owned('sidebar_width', 'layout.sidebar_width'),
  'layout.sidebar_open': owned('sidebar_open', 'layout.sidebar_open'),
  'layout.chat_list_group': field(() => readSidebarChatView().groupBy),
  'layout.chat_list_sort': field(() => readSidebarChatView().sortBy),
  'layout.summary_panel': {
    read: () => readSummaryRailPreference() === 'open',
    write: (value) => setSummaryRailPreference(value ? 'open' : 'closed'),
  },
  'layout.home_usage_range': {
    read: () => homeUsageRangeStore.get(),
    write: (value) => homeUsageRangeStore.set(value as UsageRange),
  },
  'display.open_links_in': {
    read: () => readLinkTarget(),
    write: (value) => writeLinkTarget(value === 'default' ? 'default' : 'biorouter'),
  },
  'display.show_costs': {
    read: () => readShowPricing(),
    write: (value) => writeShowPricing(value === true),
  },
  'display.spellcheck': {
    read: () => bridge()?.getSpellcheckState?.(),
    write: async (value, context) => {
      await bridge()?.setSpellcheck?.(value === true, context.changeId);
    },
  },
  'general.menu_bar_icon': field(() => bridge()?.getMenuBarIconState?.()),
  'general.dock_icon': field(() => bridge()?.getDockIconState?.()),
  'general.prevent_sleep': {
    read: () => bridge()?.getWakelockState?.(),
    write: async (value, context) => {
      await bridge()?.setWakelock?.(value === true, context.changeId);
    },
  },
  'general.external_server': refused(PERSON_ONLY),
  'general.external_server_url': refused(PERSON_ONLY),
  'general.external_server_secret': refused(PERSON_ONLY),
  'general.external_server_user_action': refused(PERSON_ONLY),
  'dictation.microphone': field(() => readDictationViewer().deviceId ?? 'default'),
  'dictation.noise_reduction': field(() => readDictationViewer().noiseReduction),
  'dictation.floating_button': field(() => readDictationViewer().showButton),
  'dictation.anywhere': field(async () => (await anywhereView())?.enabled),
  'dictation.shortcut': field(async () => {
    const view = await anywhereView();
    return view ? view.shortcut : undefined;
  }),
  'dictation.fn_key': field(async () => (await fnView())?.settings.enabled),
  'dictation.key': field(async () => (await fnView())?.settings.combination),
  'dictation.fn_modifier': field(async () => (await fnView())?.settings.modifier),
  'dictation.fn_other_apps': field(async () => (await fnView())?.settings.otherApps),
  'dictation.type_into_front_app': {
    read: async () => (await bridge()?.dictationInsertGet?.())?.enabled,
    write: async (value, context) => {
      await bridge()?.dictationInsertSet?.(value === true, context.changeId);
    },
  },
  'this_chat.effort': {
    read: (context) =>
      context.sessionId ? getReasoningEffort(sessionReasoningScope(context.sessionId)) : undefined,
    write: (value, context) => {
      if (context.sessionId) {
        setReasoningEffort(sessionReasoningScope(context.sessionId), value as ReasoningEffort);
      }
    },
  },
};

type GroupWriter = (values: WindowSettingValues, context: ApplyContext) => void | Promise<void>;

const pick = <T>(values: WindowSettingValues, id: WindowSettingId): T | undefined =>
  (id in values ? values[id] : undefined) as T | undefined;

/**
 * The groups whose members share one stored object or one IPC call: they are written together,
 * once, so two members of one change never race each other.
 */
const GROUP_WRITERS: Partial<Record<string, GroupWriter>> = {
  chat_list: (values) => {
    const view = readSidebarChatView();
    setSidebarChatView({
      groupBy: pick<SidebarGroupBy>(values, 'layout.chat_list_group') ?? view.groupBy,
      sortBy: pick<SidebarSortBy>(values, 'layout.chat_list_sort') ?? view.sortBy,
    });
  },
  dictation_viewer: (values) => {
    const patch: Parameters<typeof writeDictationViewer>[0] = {};
    const device = pick<string>(values, 'dictation.microphone');
    if (device !== undefined) {
      // A device's label is learned when the device is listed; a chat's choice names the id only.
      patch.deviceId = device === 'default' ? undefined : device;
      patch.deviceLabel = undefined;
    }
    const noise = pick<boolean>(values, 'dictation.noise_reduction');
    if (noise !== undefined) patch.noiseReduction = noise;
    const show = pick<boolean>(values, 'dictation.floating_button');
    if (show !== undefined) patch.showButton = show;
    writeDictationViewer(patch);
  },
  menu_bar_dock: async (values, context) => {
    const electron = bridge();
    if (!electron?.setMenuBarIcon || !electron.setDockIcon) return;
    const state = {
      menuBar: await electron.getMenuBarIconState?.(),
      dock: await electron.getDockIconState?.(),
    };
    await applyMenuBarDock(
      {
        menuBar: pick<boolean>(values, 'general.menu_bar_icon'),
        dock: pick<boolean>(values, 'general.dock_icon'),
      },
      state,
      { isMacOS: electron.platform === 'darwin', changeId: context.changeId, bridge: electron }
    );
  },
  dictation_anywhere: async (values, context) => {
    const electron = bridge();
    const view = await anywhereView();
    if (!electron?.dictationAnywhereSet || !view) return;
    await electron.dictationAnywhereSet(
      {
        enabled: pick<boolean>(values, 'dictation.anywhere') ?? view.enabled,
        shortcut:
          'dictation.shortcut' in values
            ? ((values['dictation.shortcut'] as string | null) ?? null)
            : view.shortcut,
        disclosureShown: view.disclosureShown,
      },
      context.changeId
    );
  },
  dictation_fn: async (values, context) => {
    const electron = bridge();
    const view = await fnView();
    if (!electron?.dictationFnSet || !view) return;
    const settings = view.settings;
    await electron.dictationFnSet(
      {
        enabled: pick<boolean>(values, 'dictation.fn_key') ?? settings.enabled,
        otherApps: pick<boolean>(values, 'dictation.fn_other_apps') ?? settings.otherApps,
        combination: pick<FnCombination>(values, 'dictation.key') ?? settings.combination,
        modifier: pick<FnModifier>(values, 'dictation.fn_modifier') ?? settings.modifier,
      },
      context.changeId
    );
  },
};

/** `registry.rs`'s `is_shortcut`, the one shape a shortcut value has. */
const SHORTCUT =
  /^((Command|Cmd|Control|Ctrl|Alt|Option|Shift|Super|CommandOrControl)\+)+[A-Za-z0-9]{1,6}$|^F[0-9]{1,2}$/;

/** Whether `value` is one this setting holds (`registry.rs`'s `ValueType::accepts`). */
export function acceptsValue(type: WindowValueType | null, value: unknown): boolean {
  if (!type) return false;
  switch (type.kind) {
    case 'enum':
      return typeof value === 'string' && type.values.includes(value);
    case 'bool':
      return typeof value === 'boolean';
    case 'int':
      return (
        Number.isInteger(value) && (value as number) >= type.min && (value as number) <= type.max
      );
    case 'text':
      try {
        return typeof value === 'string' && new RegExp(type.pattern).test(value);
      } catch {
        return false;
      }
    case 'shortcut':
      return value === null || (typeof value === 'string' && SHORTCUT.test(value));
  }
}

/** Two values are the same setting value (they are JSON scalars). */
export function sameValue(left: unknown, right: unknown): boolean {
  return JSON.stringify(left ?? null) === JSON.stringify(right ?? null);
}

export interface AppliedChange {
  changeId: string;
  before: unknown;
  after: unknown;
}

export type SkipReason = 'chat_not_open' | 'moved' | 'unmoved' | 'refused' | 'already';

export interface SkippedChange {
  changeId: string;
  reason: SkipReason;
  /** The value this window holds, for `moved`. */
  now?: unknown;
}

export interface WindowAnswers {
  applied: AppliedChange[];
  skipped: SkippedChange[];
}

/** Change ids this window has answered, newest last, so a repeated delta is ignored. */
const seenChangeIds: string[] = [];
const SEEN_LIMIT = 256;

function seen(changeId: string): boolean {
  if (seenChangeIds.includes(changeId)) return true;
  seenChangeIds.push(changeId);
  if (seenChangeIds.length > SEEN_LIMIT) seenChangeIds.shift();
  return false;
}

export interface ApplyOptions {
  /** The daemon's clock when the poll answered (`CatalogDelta.serverNowMs`). */
  serverNowMs?: number;
  /** This window's clock (`performance.now()`) when the poll answered. */
  receivedAt?: number;
  /** Injected in tests. */
  now?: () => number;
  /** Sends the answers: `clientState.ts`'s `reportWindowAnswers`, or a test's stub. */
  report: (answers: WindowAnswers) => Promise<void> | void;
  /** Tells this window's open rows (defaults to the window event); injected in tests. */
  announce?: typeof announceSettingChanges;
}

interface Candidate {
  delta: SettingDelta;
  id: WindowSettingId;
  changeId: string;
  context: ApplyContext;
}

/** The delta's own setting, if it is a window-owned or main-owned one this build knows. */
function windowSetting(delta: SettingDelta): WindowSettingId | null {
  if (delta.owner !== 'appWindow' && delta.owner !== 'main') return null;
  const { id, key } = parseSettingDeltaId(delta.id);
  if (key !== undefined || !isSettingId(id) || !(id in WINDOW_SETTINGS)) return null;
  const store = SETTINGS_REGISTRY[id].store;
  const kind = delta.owner === 'appWindow' ? 'app_window' : 'main';
  if (store.kind !== kind) return null;
  if (delta.group && 'group' in store && store.group !== delta.group) return null;
  return id as WindowSettingId;
}

function groupOf(id: WindowSettingId): string {
  const store = SETTINGS_REGISTRY[id].store;
  return 'group' in store ? store.group : id;
}

/**
 * Apply the window-owned and main-owned deltas of one catalog poll, and answer them.
 *
 * Each delta is checked against the generated registry (id, owner, group, value), dropped past
 * its expiry by the daemon's clock, and ignored when its change id was answered before. A
 * chat-scoped one is applied only where its chat is open, and answered `chat_not_open`
 * elsewhere. When the value already holds, the answer is `already`: the daemon reads it as "is
 * already" once every open window has answered, and a window that did apply it still wins, so a
 * value this window alone holds is answered at once rather than after the daemon's wait. When
 * `expectedBefore` is set and the value is neither it nor the target, the answer is `moved`. The rest is written group by group through the owner and read back: `applied` with the
 * value it replaced, or `unmoved`.
 */
export async function applyWindowDeltas(
  deltas: readonly SettingDelta[],
  options: ApplyOptions
): Promise<WindowAnswers> {
  const answers: WindowAnswers = { applied: [], skipped: [] };
  const now = options.now ?? (() => performance.now());
  const daemonNow = () =>
    options.serverNowMs === undefined
      ? undefined
      : options.serverNowMs + Math.max(0, now() - (options.receivedAt ?? now()));

  // One batch per group and chat; a setting named twice in one poll starts a new batch, so each
  // change is written and read back on its own.
  const batches: { group: string; sessionId?: string; candidates: Candidate[] }[] = [];
  for (const delta of deltas) {
    const id = windowSetting(delta);
    const changeId = delta.changeId ?? '';
    if (!id || !changeId || !('value' in delta)) continue;
    const spec = WINDOW_SETTINGS[id];
    if (!acceptsValue(spec.type, delta.value)) continue;
    const sessionId = delta.sessionId ?? undefined;
    if ((spec.scope === 'chat') !== (sessionId !== undefined)) continue;
    const at = daemonNow();
    if (typeof delta.expiresAtMs === 'number' && at !== undefined && at > delta.expiresAtMs) {
      continue;
    }
    if (seen(changeId)) continue;
    if (APPLIERS[id].refusal) {
      answers.skipped.push({ changeId, reason: 'refused' });
      continue;
    }
    if (sessionId !== undefined && !isChatOpenHere(sessionId)) {
      answers.skipped.push({ changeId, reason: 'chat_not_open' });
      continue;
    }
    const group = groupOf(id);
    const candidate = { delta, id, changeId, context: { changeId, sessionId } };
    let last: (typeof batches)[number] | undefined;
    for (const batch of batches) {
      if (batch.group === group && batch.sessionId === sessionId) last = batch;
    }
    if (last && !last.candidates.some((other) => other.id === id)) last.candidates.push(candidate);
    else batches.push({ group, sessionId, candidates: [candidate] });
  }

  const moved: WindowSettingId[] = [];
  for (const { group, sessionId, candidates } of batches) {
    const ready: { candidate: Candidate; before: unknown }[] = [];
    for (const candidate of candidates) {
      const { delta, id, changeId, context } = candidate;
      let before: unknown;
      try {
        before = await APPLIERS[id].read(context);
      } catch {
        before = undefined;
      }
      if (before === undefined) {
        answers.skipped.push({ changeId, reason: 'refused' });
      } else if (sameValue(before, delta.value)) {
        // Already so: say it, so the daemon is not left waiting. A window that applied it (when
        // another window's write is why this one already holds it) still answers for it.
        answers.skipped.push({ changeId, reason: 'already' });
        // A main-owned value is one for every window: when it is already so here, another
        // window's write through main is usually why, and this window's open Settings rows
        // still show what they read before it. They re-read, as for a change this window made
        // (preview 5, p5-fixcheck F2: a second Undo left window 2's menu bar switch stale).
        if (SETTINGS_REGISTRY[id].store.kind === 'main') moved.push(id);
      } else if ('expectedBefore' in delta && !sameValue(before, delta.expectedBefore)) {
        answers.skipped.push({ changeId, reason: 'moved', now: before });
      } else {
        ready.push({ candidate, before });
      }
    }
    if (ready.length === 0) continue;

    const values: WindowSettingValues = {};
    for (const { candidate } of ready) values[candidate.id] = candidate.delta.value;
    // One write per group; main keys a repeat on the group's change ids together.
    const context: ApplyContext = {
      changeId: ready.map(({ candidate }) => candidate.changeId).join(','),
      sessionId,
    };
    const writer = GROUP_WRITERS[group] ?? groupOwner(group)?.write;
    try {
      if (writer) {
        await writer(values, context);
      } else {
        for (const { candidate } of ready) {
          await APPLIERS[candidate.id].write(candidate.delta.value, context);
        }
      }
    } catch (error) {
      console.warn(`Could not apply the ${group} settings:`, error);
    }

    for (const { candidate, before } of ready) {
      let after: unknown;
      try {
        after = await APPLIERS[candidate.id].read(candidate.context);
      } catch {
        after = undefined;
      }
      if (after !== undefined && sameValue(after, candidate.delta.value)) {
        answers.applied.push({ changeId: candidate.changeId, before, after });
        moved.push(candidate.id);
      } else {
        answers.skipped.push({ changeId: candidate.changeId, reason: 'unmoved' });
      }
    }
  }

  if (moved.length > 0) {
    // An open Settings row reads the new value in place, as it does for a daemon-owned change.
    const ids = [...new Set(moved)];
    forgetSettings(ids);
    (options.announce ?? announceSettingChanges)({
      ids,
      changes: ids.map((id) => ({ id })),
    });
  }
  if (answers.applied.length > 0 || answers.skipped.length > 0) await options.report(answers);
  return answers;
}

/**
 * The window's snapshot: every value a window may report (`WINDOW_SETTINGS[id].reportable`, never
 * a sensitive, person, held or chat-scoped one), read from its owner. A served page reports no
 * main-owned value: it has no main process.
 */
export async function readWindowSnapshot(
  surface: 'desktop' | 'served'
): Promise<Record<string, unknown>> {
  const snapshot: Record<string, unknown> = {};
  for (const [id, spec] of Object.entries(WINDOW_SETTINGS) as [
    WindowSettingId,
    (typeof WINDOW_SETTINGS)[WindowSettingId],
  ][]) {
    if (!spec.reportable) continue;
    if (surface === 'served' && SETTINGS_REGISTRY[id].store.kind === 'main') continue;
    let value: unknown;
    try {
      value = await APPLIERS[id].read({});
    } catch {
      continue;
    }
    if (value !== undefined && acceptsValue(spec.type, value)) snapshot[id] = value;
  }
  return snapshot;
}

/** Tests only. */
export function resetAppliersForTests(): void {
  seenChangeIds.length = 0;
}
