import React, {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { createPortal } from 'react-dom';
import { ProviderCard } from './subcomponents/ProviderCard';
import ProviderConfigurationModal from './modal/ProviderConfiguationModal';
import { ProviderProfileDialog } from './modal/ProviderProfileDialog';
import { useProvidersAreHostManaged } from '../../../utils/providerSetupAccess';
import {
  DeclarativeProviderConfig,
  deleteProviderProfile,
  getCustomProvider,
  listProviderProfiles,
  type ProviderProfiles,
  ProviderDetails,
  removeCustomProvider,
  renameProviderAccount,
  updateCustomProvider,
  UpdateCustomProviderRequest,
} from '../../../api';
import { AccountRenameInput } from './subcomponents/AccountRenameInput';
import { accountNameProblem, cleanAccountName } from './accountName';
import { ConfirmationModal } from '../../ui/ConfirmationModal';
import type { RowActionItem } from '../../ui/row-actions';
import { errorMessage } from '../../../utils/conversionUtils';
import { Plus } from '../../icons/app-icons';
import { InfoTip } from '../../ui/info-tip';
import { SettingSection } from '../../ui/setting-row';
import { CustomProviderDialog } from './modal/subcomponents/forms/CustomProviderForm';
import { SwitchModelModal } from '../models/subcomponents/SwitchModelModal';
import { holdChatModel } from '../models/pendingChatModel';
import type Model from '../models/modelInterface';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../../ui/tabs';
import type { View } from '../../../utils/navigationUtils';
import type { SessionClassification } from '../../../api';
import { useConfig } from '../../ConfigContext';
import { userActionHeaders } from '../../../utils/userAction';
import { Note } from '../../ui/note';
import { Button } from '../../ui/button';
import { ShowAll } from '../../ui/show-all';
import { Skeleton } from '../../ui/skeleton';
import { llamaServerStore } from '../models/llamaServerStore';
import { catalogCopy, customProviderCopy, providerPageCopy, providerRowSummary } from './copy';
import './providers.css';
import {
  RETIRED_AZURE_ENDPOINT_HELP,
  RETIRED_AZURE_ENDPOINT_HELP_LABEL,
  RETIRED_AZURE_ENDPOINT_NOTICE,
  isRetiredAzureDefaultEndpoint,
} from './azureRetiredEndpoint';
import {
  AI_AGENT_PROVIDER_IDS,
  getOrderedProviderGroups,
  type OrderedProviderGroup,
  type OrderedProviderSection,
  type ProviderGroupKey,
} from './providerOrdering';
import { useProviderFolds } from './useProviderFolds';
import { NonPrivateModelDisclosureNote } from '../../privacy/NonPrivateModelDisclosureNote';
import { readDisclosureAcknowledgement } from '../../privacy/disclosureCopy';
import { HostManagedModelNote } from '../../privacy/HostManagedModelNote';
import LlamaServerInlineCard from '../../onboarding/LlamaServerInlineCard';
import OllamaInlineCard from '../../onboarding/OllamaInlineCard';
import InstitutionalSetupCard, {
  INSTITUTIONAL_SETUP_FLAVOR,
} from '../../onboarding/InstitutionalSetupCard';
import CommercialSetupCard, {
  type DetectedProviderSetup,
} from '../../onboarding/CommercialSetupCard';
import {
  CodingAgentBody,
  CodingAgentLoadError,
  CodingAgentProvenance,
  StatusPill,
  isCodingAgentProviderId,
  pillFor,
  useCodingAgents,
} from '../../onboarding/codingAgentControls';
import {
  AGENT_SUBSCRIPTION,
  type CodingAgentAvailability,
} from '../../onboarding/codingAgentStatus';
import { accountSignInCopy, agentCopy } from '../../onboarding/copy';
import { accountStateLine } from '../../onboarding/AccountSignIn';
import {
  fetchCodingAgentAccounts,
  removeAccount as removeCodingAgentAccount,
  signOutAccount,
  type CodingAgentAccount,
} from '../../onboarding/codingAgentStatus';
import {
  ViewPrimaryParticipant,
  engageViewPrimary,
  viewPrimaryOwner,
} from '../../onboarding/viewPrimary';

/**
 * `settings`: the provider page (`/configure-providers`). `onboarding`: the first-run screen.
 * `page`: the Chat models section of the Models page (`/models`), which behaves as `settings`
 * and also draws each row's decoration ({@link ProviderRowDecoration}): its status chip, its
 * Check action and the address its key goes to.
 */
export type ProviderCatalogMode = 'settings' | 'onboarding' | 'page';

/** What the Models page adds to one provider row (`ProviderCatalog`'s `decorateRow`). */
export interface ProviderRowDecoration {
  /** Under the row's line: where the saved key is sent (`ProviderLine`). */
  line?: React.ReactNode;
  /** The status chip and the Check action, always shown. None for a row that is not set up. */
  slot?: React.ReactNode;
  /** Drawn under the row, as its sibling: the inline "Check anyway" confirmation. */
  below?: React.ReactNode;
}

/**
 * The id `POST /config/custom-providers` names in its answer, `Custom provider added - ID:
 * custom_x` (the route in `config_management.rs` points back here), or `null` when it names none.
 */
export function createdCustomProviderId(answer: unknown): string | null {
  if (typeof answer !== 'string') return null;
  const match = /\bID:\s*(\S+)\s*$/.exec(answer);
  return match ? match[1] : null;
}

/**
 * The provider catalog: every provider the daemon serves, in three tabs that
 * carry §14.5's privacy taxonomy, and — in `onboarding` mode — the first-run
 * setup UI for each one, opened in place.
 *
 * ## One component, two modes
 *
 * The settings page and the first-run screen were two different lists of the
 * same providers, ordered differently, labelled differently, and one of them
 * had five bespoke cards for five providers and no way to reach the other
 * twenty-three. They are one surface now, and the mode changes only what a row
 * *does* when it opens: settings opens the configure modal; onboarding opens the
 * provider's own setup UI, opened in place under the row (the onboarding components,
 * which have no card of their own).
 *
 * ## What is deliberately NOT keyed on a provider name here
 *
 * The tab a provider lands in, the section inside it, and the institution a
 * private gateway is grouped under all come from the daemon — `metadata.tier`,
 * `metadata.runs_locally`, and the affiliation payload — via
 * `providerOrdering.ts`. **No institution is ever named by a literal in this
 * file**: "UCSF" is rendered from `affiliation.institutions[].display_name`, so
 * a second institution needs no edit here at all.
 *
 * The one thing that *is* name-keyed is which bespoke setup component a row
 * opens ({@link ONBOARDING_SETUP}), and that is a different kind of fact: a
 * hand-written setup form for one provider's own keys. `ProviderGuard` wired
 * exactly the same five components by name before this file existed. The
 * distinction worth holding on to is that a wrong entry there costs a setup
 * panel, while a wrong institution name would tell a user their data is covered
 * by an agreement it is not.
 */
interface ProviderCatalogProps {
  providers: ProviderDetails[];
  mode: ProviderCatalogMode;
  refreshProviders?: () => void | Promise<ProviderDetails[] | undefined>;
  setView?: (view: View) => void;
  /** A model was chosen in the Choose Model modal — onboarding is finished. */
  onModelSelected?: (model?: string) => void;
  /**
   * A local provider configured itself *and* picked its own model, so there is
   * no model step to run. Llama Server and Ollama both do this.
   */
  onLocalComplete?: () => void;
  /** A setup flow started a network round trip that must not be interrupted. */
  onStartTesting?: () => void;
  /** Detection succeeded; the host persists the key and opens model selection. */
  onCommercialSuccess?: (setup: DetectedProviderSetup) => void | Promise<void>;
  /**
   * `BIOROUTER_PROVIDER`. Drives the default tab — see {@link defaultCatalogTab}.
   * `undefined` means "not read yet"; `null`/`''` means "nothing configured".
   */
  configuredProvider?: string | null;
  /**
   * The other providers Biorouter starts on (the worker's and Crew tasks', `useProvidersInUse`).
   * With {@link configuredProvider} they lead their sections and are never folded away.
   */
  alsoInUse?: readonly string[];
  /** A route hint (`?tab=public`), which outranks every computed default. */
  initialTab?: string | null;
  /**
   * W2-PRV-5. The chat whose model picker opened this catalog ("Use other
   * provider"), and its tier. The model step that follows a setup then
   * switches THAT chat, with the chat's own scope and pre-flight, instead of
   * the model every new chat starts on.
   */
  chatSessionId?: string | null;
  chatPrivacyTier?: SessionClassification;
  /**
   * T3-SH-2. The tab of a chat not sent yet whose model picker opened this
   * catalog. It has no session for {@link chatSessionId} to name, so the model
   * step holds its pick for that chat (`holdChatModel`), with "for this chat"
   * and "Also use for new chats", instead of setting the model every new chat
   * starts on. Ignored when {@link chatSessionId} is set.
   */
  heldChatTabId?: string | null;
  /**
   * The element the tab list is drawn into: the page band's tab slot (`ProviderSettingsPage`),
   * so Local, Institutional and Public sit on the title's line like Settings' three tabs do.
   * Omitted, the list is drawn at the top of the catalog (first run's `ProviderGuard`, which has
   * its own welcome header). `null` means the slot is not mounted yet: nothing is drawn, and the
   * tabs appear the moment it is.
   */
  tabsHost?: HTMLElement | null;
  /**
   * The provider list is still being fetched (`providers` is not the answer yet). The catalog
   * draws its quiet skeleton instead of a tab that would say "Nothing here yet." about providers
   * it has not been told about (first run, vision FR-R1-1). First run also passes it while it holds
   * the first screen for the privacy notice's answer, so the page and the notice arrive together
   * (FR-R4-4); it is the same skeleton, whatever the wait is for.
   */
  loading?: boolean;
  /**
   * Draw nothing but the skeleton until the opening tab is known, then open on it at rest and
   * keep it: the provider list, `configuredProvider` (`undefined` = not read yet), the API
   * section's disclosure copy and, when it can decide the tab (no route hint, no bound provider),
   * the coding-agent probe; the last two are waited for at most {@link AGENT_PROBE_WAIT_MS}.
   * Without it the first run painted Local, then switched itself to Public a second later when the
   * probe answered, under the pointer (FR-R1-1), and the Public tab then grew a two-line disclosure
   * above its key field 300 ms after it was drawn, moving every row under the pointer (FR-R2-1).
   * The tab labels are drawn throughout, none selected until the catalog opens, so the band holds
   * still too.
   */
  holdUntilSettled?: boolean;
  /** `page` mode: each row's chip, Check and address (the Models page). */
  decorateRow?: (provider: ProviderDetails) => ProviderRowDecoration | null;
  /**
   * A provider's settings were saved here: the configure dialog's save (after its candidate
   * check), or a custom provider created or edited. The Models page starts a check job for it, so
   * the row moves Checking… then Works, Limited or Needs attention, as after a chat's card.
   */
  onProviderSaved?: (providerName: string) => void;
  /** Drawn at the end of the Local tab: the Models page's Downloaded models disclosure. */
  localFooter?: React.ReactNode;
  /**
   * Bump to open the Add custom provider dialog from outside the list: the Models page band's
   * `⋯` menu. `0` and an unchanged value open nothing.
   */
  addCustomProviderRequest?: number;
  /**
   * Each row of a provider that holds accounts gets a `⋯` menu: Add another account, Rename (in
   * place) and, on an account's row, Remove account. The Models page and Settings pass it; first
   * run does not, and its rows render exactly as before.
   */
  accountMenu?: boolean;
}

/**
 * How long a held catalog waits for the coding-agent probe before it opens without it. The probe
 * spawns two vendor CLIs and answered in about 1.4 s in the first-run review; a hung CLI must not
 * keep the first screen a skeleton. After this the probe can no longer move the tab.
 */
export const AGENT_PROBE_WAIT_MS = 2500;

/**
 * The provider ids that open a bespoke first-run setup panel, and which one.
 *
 * ⚠ Wiring, not taxonomy — see the class note above. The institutional gateways
 * open their form through `INSTITUTIONAL_SETUP_FLAVOR` (the form's own table of the
 * rows it sets up), and only while they are not set up: a configured gateway's row
 * is chosen on a click, as any configured row is.
 */
const ONBOARDING_SETUP: Record<string, 'llamacpp' | 'ollama'> = {
  llamacpp: 'llamacpp',
  ollama: 'ollama',
};

/**
 * The rows open when the catalog mounts. The recommended local provider opens by default in
 * onboarding: it is the zero-setup path, and an accordion that starts entirely closed reads as an
 * empty screen on the one page a first-run user has no context for.
 */
const defaultOpenRows = (mode: ProviderCatalogMode): string[] =>
  mode === 'onboarding' ? ['llamacpp'] : [];

/** The key box's place in a tab's order of panels (`viewPrimary`); no provider id has a space. */
const KEY_BOX_PANEL = 'paste a key';

/** The tab a `?tab=` hint names, or `null` when it names nothing we have. */
export function tabFromHint(hint: string | null | undefined): ProviderGroupKey | null {
  switch ((hint ?? '').trim().toLowerCase()) {
    case 'local':
      return 'local';
    case 'institutional':
      return 'institutional';
    // Both spellings: the group's key is `commercial`, the tab's label is
    // "Public", and a CTA writing either should land in the same place.
    case 'public':
    case 'commercial':
      return 'commercial';
    default:
      return null;
  }
}

/**
 * Which tab opens — computed from state, never hardcoded.
 *
 * The rule, in order, and every clause is a habit the catalog is trying to
 * respect rather than a preference of its own:
 *
 * 1. **A route hint wins outright**, even when it names an empty tab: a CTA that
 *    says "set up an institutional model" has to land there and show that there
 *    is nothing yet, not silently go somewhere else.
 * 2. **The tab holding the provider you already use.** Someone who opens the
 *    catalog while bound to Versa is nearly always going there.
 * 3. **Public, when a coding-agent CLI reports `signed_in_subscription`** — the
 *    machine already has a plan ready to use and the cheapest path is one click,
 *    with no key to paste and nothing to download.
 * 4. **Local otherwise**, which is where the product ranks Local everywhere else.
 * 5. **…unless that tab is empty**, in which case the first tab with anything in
 *    it. Landing on an empty panel is worse than landing on the "wrong" one, and
 *    this is reachable: a daemon serving no local providers at all sends a user
 *    who has configured nothing to an empty Local tab under rule 4.
 */
export function defaultCatalogTab({
  groups,
  configuredProvider,
  hasSubscriptionReadyAgent,
  routeHint,
}: {
  groups: OrderedProviderGroup[];
  configuredProvider?: string | null;
  hasSubscriptionReadyAgent: boolean;
  routeHint?: string | null;
}): ProviderGroupKey {
  const hinted = tabFromHint(routeHint);
  if (hinted) return hinted;

  const chosen = (() => {
    if (configuredProvider) {
      const owning = groups.find((group) =>
        group.providers.some((provider) => provider.name === configuredProvider)
      );
      if (owning) return owning.key;
    }
    if (hasSubscriptionReadyAgent) return 'commercial';
    return 'local';
  })();

  const isEmpty = (key: ProviderGroupKey) =>
    (groups.find((group) => group.key === key)?.providers.length ?? 0) === 0;
  if (!isEmpty(chosen)) return chosen;
  return groups.find((group) => group.providers.length > 0)?.key ?? chosen;
}

const NONE: readonly string[] = [];

/**
 * A Claude Code or Codex account row's line: its state, and the same-account warning when another
 * folder holds the same vendor account.
 */
function accountRowLine(status: CodingAgentAccount): string {
  const line = accountStateLine(status);
  return status.sameAccountAs
    ? `${line} · ${accountSignInCopy.sameAccount(status.sameAccountAs)}`
    : line;
}

export default function ProviderCatalog({
  providers,
  mode,
  refreshProviders,
  setView,
  onModelSelected,
  onLocalComplete,
  onStartTesting,
  onCommercialSuccess,
  configuredProvider,
  alsoInUse = NONE,
  initialTab,
  chatSessionId = null,
  chatPrivacyTier,
  heldChatTabId = null,
  tabsHost,
  loading = false,
  holdUntilSettled = false,
  decorateRow,
  onProviderSaved,
  localFooter,
  addCustomProviderRequest = 0,
  accountMenu = false,
}: ProviderCatalogProps) {
  const isOnboarding = mode === 'onboarding';
  const isPage = mode === 'page';
  const { read, getProviders } = useConfig();
  const hostManaged = useProvidersAreHostManaged();
  const [profiles, setProfiles] = useState<ProviderProfiles>();
  const [profileEditor, setProfileEditor] = useState<string | null>(null);
  const refreshProfiles = useCallback(async () => {
    try {
      const { data } = await listProviderProfiles({ throwOnError: true });
      setProfiles(data);
    } catch {
      // Older daemons can still serve the catalog without profile management.
    }
  }, []);
  useEffect(() => {
    void refreshProfiles();
  }, [refreshProfiles]);
  const editedProfile = profiles?.profiles.find((profile) => profile.selector === profileEditor);
  const profileProvider = profiles?.providers.find(
    (entry) => entry.provider === (editedProfile?.provider ?? profileEditor)
  );
  const canAddProfile = (provider: string) =>
    !hostManaged && profiles?.providers.some((entry) => entry.provider === provider);
  const profileProviderName = providers.find((entry) => entry.name === profileProvider?.provider)
    ?.metadata.display_name;
  /** A provider's catalog name ("Claude Code"), or its key while the list does not name it. */
  const baseDisplayName = (provider: string) =>
    providers.find((entry) => entry.name === provider)?.metadata.display_name ?? provider;
  /**
   * The names a provider's accounts read by (an unnamed account by its alias) and its main
   * account's name, except the one being renamed: a name is unique per provider.
   */
  const takenAccountNames = (provider: string, except?: string): string[] => {
    const accounts = (profiles?.profiles ?? [])
      .filter((profile) => profile.provider === provider && profile.selector !== except)
      .map((profile) => profile.name ?? profile.alias);
    const main = except === provider ? undefined : profiles?.main_names?.[provider];
    return main ? [...accounts, main] : accounts;
  };
  /** The row whose name is being edited in place, by its provider key. */
  const [renamingRow, setRenamingRow] = useState<string | null>(null);
  /** The account whose removal is being confirmed, and what the daemon answered. */
  const [removingAccount, setRemovingAccount] = useState<ProviderDetails | null>(null);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const [removeBusy, setRemoveBusy] = useState(false);
  // A Claude Code or Codex removal whose sign-out could not finish: the next confirm removes it
  // without the sign-out.
  const [removeAnyway, setRemoveAnyway] = useState(false);
  /** The Claude Code or Codex account whose sign-out is being confirmed. */
  const [signingOut, setSigningOut] = useState<ProviderDetails | null>(null);
  const [signOutError, setSignOutError] = useState<string | null>(null);
  const [signOutBusy, setSignOutBusy] = useState(false);
  /**
   * Each stored Claude Code and Codex account's last known state, for its row's line. Read on the
   * Models page and in Settings only, from the daemon's cache (an account never read is read at
   * most once every 30 seconds), never on a timer.
   */
  const [accountStates, setAccountStates] = useState<Record<string, CodingAgentAccount>>({});
  const hasAgentAccounts = (profiles?.profiles ?? []).some(
    (profile) => profile.provider === 'claude_code' || profile.provider === 'codex'
  );
  const refreshAccountStates = useCallback(async () => {
    try {
      const accounts = await fetchCodingAgentAccounts();
      setAccountStates(Object.fromEntries(accounts.map((row) => [row.account, row])));
    } catch {
      // The row keeps its plain line: the state is a convenience, not the account.
    }
  }, []);
  useEffect(() => {
    if (accountMenu && !isOnboarding && hasAgentAccounts) void refreshAccountStates();
  }, [accountMenu, isOnboarding, hasAgentAccounts, refreshAccountStates]);

  // T3-SH-2: a chat not sent yet, named by its tab, gets the model step's pick.
  const unsentChatTabId = !chatSessionId && heldChatTabId ? heldChatTabId : undefined;
  const holdForUnsentChat = useCallback(
    (model: Model) => {
      if (unsentChatTabId) holdChatModel(unsentChatTabId, model);
    },
    [unsentChatTabId]
  );

  // W2-PRV-1. A configured Azure OpenAI whose saved endpoint is the one older
  // versions filled in by mistake (UCSF's gateway) says so on its row. Read only
  // for a configured row, and never rewritten from here.
  const azureConfigured = providers.some(
    (provider) => provider.name === 'azure_openai' && provider.is_configured
  );
  const [azureOnRetiredEndpoint, setAzureOnRetiredEndpoint] = useState(false);
  useEffect(() => {
    if (!azureConfigured) {
      setAzureOnRetiredEndpoint(false);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const endpoint = await read('AZURE_OPENAI_ENDPOINT', false);
        if (!cancelled) setAzureOnRetiredEndpoint(isRetiredAzureDefaultEndpoint(endpoint));
      } catch {
        if (!cancelled) setAzureOnRetiredEndpoint(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [azureConfigured, read, providers]);

  const [configuringProvider, setConfiguringProvider] = useState<ProviderDetails | null>(null);
  const [showCustomProviderModal, setShowCustomProviderModal] = useState(false);
  const [showSwitchModelModal, setShowSwitchModelModal] = useState(false);
  const [switchModelProvider, setSwitchModelProvider] = useState<string | null>(null);
  const [switchModelInitial, setSwitchModelInitial] = useState<string | null>(null);
  const [editingProvider, setEditingProvider] = useState<{
    id: string;
    config: DeclarativeProviderConfig;
    isEditable: boolean;
    /** Set up already, so a blank key keeps the saved one (W2-PRV-13). */
    isConfigured: boolean;
  } | null>(null);
  const customDialogGenerationRef = useRef(0);
  /**
   * Which provider the custom dialog was last opened for. Its `key`, so opening it for another
   * provider starts from that provider's own state, and set only on open, so closing keeps the key
   * and the dialog's exit motion.
   */
  const [customDialogFor, setCustomDialogFor] = useState('new');

  const handleProviderReady = useCallback((providerId: string, model?: string | null) => {
    setSwitchModelProvider(providerId);
    setSwitchModelInitial(model ?? null);
    setShowSwitchModelModal(true);
  }, []);

  /**
   * The detection card validated a key and the host has persisted it; the only
   * step left is choosing which of that provider's models becomes the default.
   *
   * ⚠ The write is the HOST's, not this component's — `ProviderGuard` and the
   * `welcome` route both call `persistDetectedProviderSetup`, and the ordering
   * inside it is what `ProviderGuard.test.tsx` pins. What the catalog owns is
   * only what happens next on screen.
   */
  const handleCommercialDetected = useCallback(
    async (setup: DetectedProviderSetup) => {
      await onCommercialSuccess?.(setup);
      refreshProviders?.();
      handleProviderReady(setup.provider, setup.model || null);
    },
    [handleProviderReady, onCommercialSuccess, refreshProviders]
  );

  const handleAgentConnected = useCallback(
    (providerId: string) => {
      // "Use <agent>" has just saved the agent's command key, which is what
      // makes the daemon report it configured. The picker that opens next reads
      // the list for itself; the row behind it must not keep the old answer.
      refreshProviders?.();
      handleProviderReady(providerId);
    },
    [handleProviderReady, refreshProviders]
  );

  /**
   * ⚠ **Mounted once, at the catalog — never per row.** `GET
   * /coding_agents/status` spawns both vendor CLIs, so one probe per agent row
   * would fork four processes on every render of this panel. `useCodingAgents`
   * fetches on mount and on an explicit "Check again" only.
   *
   * A re-check also re-reads the provider list. The row's "Configured" check is
   * `is_configured`, which the daemon only grants a coding agent whose CLI
   * resolves, so installing (or removing) a CLI and pressing "Check again" moves
   * the check along with the pill — F6 was those two disagreeing on one line.
   */
  // A visit reads a status probed within the last 30 s rather than spawning both CLIs again.
  const agentControls = useCodingAgents(
    handleAgentConnected,
    refreshProviders,
    undefined,
    'recent'
  );
  const recheckAgents = agentControls.refresh;

  /**
   * Re-read everything a change to one provider's setup can have changed.
   *
   * ⚠ **For a coding agent that is two answers, not one.** Its only config key
   * names the CLI, so saving it moves the status pill as well as
   * `is_configured`. Re-reading the list alone is what left the row reading
   * "Not installed" beside a fresh "✓ Configured" once `CODEX_COMMAND` was
   * corrected in the configure form — F6's contradiction, reached from the other
   * side, measured in the running app. The explicit re-check re-reads the list
   * itself (`onRechecked`), so for an agent it is the one call rather than both.
   */
  const refreshAfterSetupChange = useCallback(
    (providerName: string) => {
      if (AI_AGENT_PROVIDER_IDS.includes(providerName)) {
        void recheckAgents(false);
      } else {
        refreshProviders?.();
      }
    },
    [recheckAgents, refreshProviders]
  );
  const agentsByProviderId = useMemo(() => {
    const map = new Map<string, CodingAgentAvailability>();
    for (const agent of agentControls.agents ?? []) map.set(agent.providerId, agent);
    return map;
  }, [agentControls.agents]);
  const hasSubscriptionReadyAgent = (agentControls.agents ?? []).some(
    (agent) => agent.auth.state === 'signed_in_subscription'
  );

  const groups = useMemo(
    () => getOrderedProviderGroups(Array.isArray(providers) ? providers : []),
    [providers]
  );

  /**
   * The default is computed once and then owned by the user.
   *
   * ⚠ Lazy `useState`, not a `useEffect` that re-selects: the agent probe
   * resolves a beat after mount, and re-running the rule then would yank a user
   * who had already clicked a tab onto a different one. The initial value is
   * therefore computed *without* the probe, and the one thing the probe is
   * allowed to do is settle the very first choice, before any interaction —
   * which `hasChosen` below gates.
   */
  const [chosenTab, setChosenTab] = useState<ProviderGroupKey | null>(null);
  const computedTab = defaultCatalogTab({
    groups,
    configuredProvider,
    hasSubscriptionReadyAgent,
    routeHint: initialTab,
  });

  /**
   * A held catalog (`holdUntilSettled`) opens once, at rest, on the tab its inputs settle on.
   *
   * The probe only gets a say when it could change the answer: a route hint or a bound provider
   * outranks it (rules 1 and 2 of {@link defaultCatalogTab}), so with either of those the catalog
   * does not wait for two CLIs to start. Once settled the tab is frozen in `settledTab`, so a late
   * probe (one that outlived {@link AGENT_PROBE_WAIT_MS}) or a refreshed provider list never moves
   * it; the person's own click (`chosenTab`) still does.
   */
  const [probeWaitOver, setProbeWaitOver] = useState(false);
  useEffect(() => {
    if (!holdUntilSettled) return;
    const timer = window.setTimeout(() => setProbeWaitOver(true), AGENT_PROBE_WAIT_MS);
    return () => window.clearTimeout(timer);
  }, [holdUntilSettled]);
  /**
   * The API section's standing disclosure (`NonPrivateModelDisclosureNote`) is the daemon's copy,
   * fetched once for the app, and the note fetched it only when it mounted, so the first time
   * Public was drawn the line arrived a beat later and pushed the key field and every API row down
   * 40px (vision FR-R2-1). The fetch starts when the catalog mounts, whichever tab it opens on, and
   * a held catalog waits for its answer (copy or no copy: a failed fetch renders nothing, so it is
   * an answer too) within the same {@link AGENT_PROBE_WAIT_MS}. Read, never written: the frozen
   * privacy module is only asked, and the note still renders exactly what it is handed.
   */
  const [disclosureAnswered, setDisclosureAnswered] = useState(false);
  useEffect(() => {
    let cancelled = false;
    void readDisclosureAcknowledgement().finally(() => {
      if (!cancelled) setDisclosureAnswered(true);
    });
    return () => {
      cancelled = true;
    };
  }, []);
  const ownsBoundProvider =
    !!configuredProvider &&
    groups.some((group) =>
      group.providers.some((provider) => provider.name === configuredProvider)
    );
  const probeCanDecide = tabFromHint(initialTab) === null && !ownsBoundProvider;
  const settling =
    loading ||
    (holdUntilSettled &&
      (configuredProvider === undefined ||
        (probeCanDecide && agentControls.isChecking && !probeWaitOver) ||
        (!disclosureAnswered && !probeWaitOver)));
  const [settledTab, setSettledTab] = useState<ProviderGroupKey | null>(null);
  useEffect(() => {
    if (holdUntilSettled && !settling && settledTab === null) setSettledTab(computedTab);
  }, [computedTab, holdUntilSettled, settledTab, settling]);
  const activeTab = chosenTab ?? settledTab ?? computedTab;

  // First run opens the Llama Server row by default, and that panel starts on "Checking Llama
  // Server…" until its status arrives. Asked here, while the catalog is still a skeleton, the
  // status is usually in by the time the panel mounts, so the panel opens on its content. A read
  // (`GET /llamacpp/status`), never a start: nothing is downloaded or run.
  const hasLlamaServer =
    Array.isArray(providers) && providers.some((provider) => provider.name === 'llamacpp');
  useEffect(() => {
    if (!isOnboarding || !hasLlamaServer) return;
    if (llamaServerStore.getSnapshot().status !== null) return;
    llamaServerStore.refresh().catch(() => {
      // The panel asks again when it mounts and says so if it fails.
    });
  }, [hasLlamaServer, isOnboarding]);

  /**
   * The rows that are open, each on its own, starting from {@link defaultOpenRows}.
   *
   * ⚠ **Opening a row never closes another** (vision FR-R4-2, principle 9: never move a row under
   * the pointer). It used to be one `openRow`, so a click on Codex with Claude Code open above it
   * closed that panel in the same frame and Codex jumped 84px up, leaving the unmoved pointer on
   * its coral "Use Codex" (a second click, meant to close the row, chose Codex as the provider). On
   * Local, Ollama jumped 162px. The page is at scrollTop 0 there, so no scroll compensation could
   * hold the row; a row only moves when something ABOVE it changes, and now nothing above a
   * clicked row changes.
   */
  const [openRows, setOpenRows] = useState<ReadonlySet<string>>(
    () => new Set(defaultOpenRows(mode))
  );
  /**
   * The order the person turned to the panels, most recent last: opening a row, or moving focus
   * into a panel or the key box. With rows open on their own, two panels drew two coral primaries
   * in one tab; the latest one present holds the tab's one coral button and the others draw it as
   * secondary (vision FR-R5-2, principle 7, `onboarding/viewPrimary.tsx`).
   */
  const [engaged, setEngaged] = useState<readonly string[]>(() => defaultOpenRows(mode));
  const engage = useCallback(
    (key: string) => setEngaged((current) => engageViewPrimary(current, key)),
    []
  );
  const toggleRow = useCallback(
    (name: string) => {
      setOpenRows((current) => {
        const next = new Set(current);
        if (!next.delete(name)) next.add(name);
        return next;
      });
      // A row that closes leaves the tab's participants, so engaging it on close changes nothing.
      engage(name);
    },
    [engage]
  );

  const inUse = useMemo(
    () => new Set(configuredProvider ? [configuredProvider, ...alsoInUse] : alsoInUse),
    [alsoInUse, configuredProvider]
  );
  const folds = useProviderFolds({
    groups,
    inUse,
    ready: !settling,
    holdsRow: (provider) =>
      openRows.has(provider.name) ||
      renamingRow === provider.name ||
      (isPage && Boolean(decorateRow?.(provider)?.below)),
  });
  const sectionsId = useId();
  // Folding takes away the rows above the control that was pressed, so the short section is brought
  // back into view rather than left above it.
  const refolded = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!refolded.current) return;
    document.getElementById(refolded.current)?.scrollIntoView({ block: 'nearest' });
    refolded.current = null;
  });

  const openModal = useCallback(
    (provider: ProviderDetails) => setConfiguringProvider(provider),
    []
  );

  const configureProviderViaModal = useCallback(
    async (provider: ProviderDetails) => {
      if (provider.name.includes('@')) {
        setProfileEditor(provider.name);
        return;
      }
      const generation = ++customDialogGenerationRef.current;
      if (provider.provider_type === 'Custom' || provider.provider_type === 'Declarative') {
        const result = await getCustomProvider({ path: { id: provider.name }, throwOnError: true });
        if (generation !== customDialogGenerationRef.current) return;

        if (result.data) {
          setCustomDialogFor(provider.name);
          setEditingProvider({
            id: provider.name,
            config: result.data.config,
            isEditable: result.data.is_editable,
            isConfigured: provider.is_configured,
          });
          setShowCustomProviderModal(true);
        }
      } else {
        openModal(provider);
      }
    },
    [openModal]
  );

  const handleUpdateCustomProvider = useCallback(
    async (data: UpdateCustomProviderRequest) => {
      if (!editingProvider) return;
      const generation = customDialogGenerationRef.current;
      const providerId = editingProvider.id;

      await updateCustomProvider({
        path: { id: providerId },
        body: data,
        // An update that moves the provider's URL keeps its saved key, so the
        // daemon asks for the proof that a person made it.
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      if (generation !== customDialogGenerationRef.current) return;
      setShowCustomProviderModal(false);
      setEditingProvider(null);
      refreshProviders?.();
      onProviderSaved?.(providerId);
      setSwitchModelProvider(providerId);
      setShowSwitchModelModal(true);
    },
    [editingProvider, refreshProviders, onProviderSaved]
  );

  const handleCreateCustomProvider = useCallback(
    async (data: UpdateCustomProviderRequest) => {
      const generation = customDialogGenerationRef.current;
      const { createCustomProvider } = await import('../../../api');
      const created = await createCustomProvider({ body: data, throwOnError: true });
      if (generation !== customDialogGenerationRef.current) return;
      setShowCustomProviderModal(false);
      refreshProviders?.();
      const createdId = createdCustomProviderId(created.data);
      if (createdId) onProviderSaved?.(createdId);
      // Choose model opens on the provider just added, as it does after an edit or a configure
      // (W1-34). It used to open on whatever it would have used before, the old default.
      setSwitchModelProvider(createdId);
      setShowSwitchModelModal(true);
    },
    [refreshProviders, onProviderSaved]
  );

  /**
   * Removal for the custom provider being edited (W1-33). Its dialog was the only way in, and it
   * had no Remove. Refused while the provider is the one new chats use, as the Configure dialog
   * refuses it; that dialog asks the same question of the same key.
   */
  const customProviderRemoval = useMemo(() => {
    if (!editingProvider?.isEditable) return undefined;
    const id = editingProvider.id;
    return {
      isInUse: async () => (await read('BIOROUTER_PROVIDER', false)) === id,
      remove: async () => {
        await removeCustomProvider({ path: { id }, throwOnError: true });
        setShowCustomProviderModal(false);
        setEditingProvider(null);
        refreshProviders?.();
      },
    };
  }, [editingProvider, read, refreshProviders]);

  const handleCloseCustomModal = useCallback(() => {
    customDialogGenerationRef.current += 1;
    setShowCustomProviderModal(false);
    setEditingProvider(null);
    if (editingProvider) refreshProviders?.();
  }, [editingProvider, refreshProviders]);

  const onCloseProviderConfig = useCallback(() => {
    const closed = configuringProvider?.name;
    setConfiguringProvider(null);
    // Closing is not proof nothing changed: a save whose provider check failed
    // has still written the key before the error dialog appeared.
    if (closed) refreshAfterSetupChange(closed);
    else refreshProviders?.();
  }, [configuringProvider, refreshAfterSetupChange, refreshProviders]);

  const onProviderConfigured = useCallback(
    (provider: ProviderDetails) => {
      setConfiguringProvider(null);
      refreshAfterSetupChange(provider.name);
      onProviderSaved?.(provider.name);
      setSwitchModelProvider(provider.name);
      setShowSwitchModelModal(true);
    },
    [refreshAfterSetupChange, onProviderSaved]
  );

  const addCustomProvider = useCallback(() => {
    customDialogGenerationRef.current += 1;
    setCustomDialogFor('new');
    setEditingProvider(null);
    setShowCustomProviderModal(true);
  }, []);
  // The Models page band's "Add custom provider…" opens the same dialog the API list's does.
  const seenCustomRequest = useRef(addCustomProviderRequest);
  useEffect(() => {
    if (addCustomProviderRequest === seenCustomRequest.current) return;
    seenCustomRequest.current = addCustomProviderRequest;
    if (addCustomProviderRequest > 0) addCustomProvider();
  }, [addCustomProvider, addCustomProviderRequest]);

  const handleSetView = useCallback(
    (view: View) => {
      setShowSwitchModelModal(false);
      setView?.(view);
    },
    [setView]
  );

  const handleLocalComplete = useCallback(() => {
    refreshProviders?.();
    onLocalComplete?.();
  }, [onLocalComplete, refreshProviders]);

  /** The first-run setup panel a row opens, or `null` when it has none. */
  const setupPanelFor = (provider: ProviderDetails): React.ReactNode => {
    if (!isOnboarding) return null;
    // The row is the selector (FR-R1-6): an institutional gateway that is not set up opens its own
    // form in place, for its own gateway, instead of a dialog beside a second form below the rows.
    const gateway = INSTITUTIONAL_SETUP_FLAVOR[provider.name];
    if (gateway && !provider.is_configured) {
      return (
        <InstitutionalSetupCard
          flavor={gateway}
          provider={provider}
          onSuccess={handleProviderReady}
          onStartTesting={onStartTesting}
        />
      );
    }
    switch (ONBOARDING_SETUP[provider.name]) {
      case 'llamacpp':
        return <LlamaServerInlineCard onSuccess={handleLocalComplete} />;
      case 'ollama':
        return <OllamaInlineCard onSuccess={handleLocalComplete} />;
      default:
        return null;
    }
  };

  /**
   * Whether a row opens in place. A coding-agent row is an accordion on BOTH surfaces: its content
   * is a live status and the guidance for it, which a modal cannot carry and which a settings user
   * needs exactly as much as a first-run user does.
   */
  const opensInPlace = (provider: ProviderDetails) =>
    agentsByProviderId.has(provider.name) || setupPanelFor(provider) !== null;

  /**
   * The panels in a tab that can hold its one coral button (`viewPrimary`): the key box, then
   * every open row's panel, in the order they are drawn.
   */
  const viewPrimaryPanels = (group: OrderedProviderGroup): string[] =>
    group.sections.flatMap((section) => [
      ...(isOnboarding && group.key === 'commercial' && section.key === 'api'
        ? [KEY_BOX_PANEL]
        : []),
      ...folds
        .sectionRows(`${group.key}/${section.key}`, section.providers)
        .rows.filter((provider) => openRows.has(provider.name) && opensInPlace(provider))
        .map((provider) => provider.name),
    ]);

  /** The name a row's account has now ("Lab"), or empty for an unnamed one. */
  const currentAccountName = (provider: ProviderDetails): string =>
    provider.name.includes('@')
      ? (profiles?.profiles.find((profile) => profile.selector === provider.name)?.name ?? '')
      : (profiles?.main_names?.[provider.name] ?? '');

  /**
   * Save a row's new name: an account's, or the provider's main account's (decision P-10). A
   * name that breaks the rule or that the provider already has is answered before the request,
   * in the daemon's own words; any refusal the daemon gives is shown as it gave it.
   */
  const renameRow = async (provider: ProviderDetails, name: string): Promise<string | null> => {
    const base = provider.name.split('@')[0];
    const problem = accountNameProblem(
      name,
      baseDisplayName(base),
      takenAccountNames(base, provider.name)
    );
    if (problem) return problem;
    try {
      await renameProviderAccount({
        body: { target: provider.name, name: cleanAccountName(name) },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
    } catch (error) {
      return typeof error === 'string' ? error : errorMessage(error, catalogCopy.renameFailed);
    }
    await refreshProfiles();
    await refreshProviders?.();
    return null;
  };

  /**
   * The row's `⋯` menu, for a provider that holds accounts, where the catalog was asked for it
   * and the person may set up providers here. Rename shows on an account's row, and on a main
   * account's row once it is set up.
   */
  const rowMenu = (provider: ProviderDetails): RowActionItem[] | undefined => {
    if (!accountMenu || isOnboarding || hostManaged) return undefined;
    const base = provider.name.split('@')[0];
    if (!canAddProfile(base)) return undefined;
    const account = provider.name.includes('@');
    const items: RowActionItem[] = [
      {
        label: catalogCopy.addAccount,
        action: 'add-account',
        onSelect: () => setProfileEditor(base),
        testId: `provider-row-add-account-${provider.name}`,
      },
    ];
    if (account || provider.is_configured) {
      items.push({
        label: catalogCopy.rename,
        action: 'rename',
        // After the menu has handed focus back to its button, so the field keeps it.
        onSelect: () => window.setTimeout(() => setRenamingRow(provider.name), 0),
        testId: `provider-row-rename-${provider.name}`,
      });
    }
    // A stored Claude Code or Codex account signs in and out here. A main account never does:
    // its folder is the person's own, signed in and out in their own terminal.
    if (account && isCodingAgentProviderId(base)) {
      // One of the two once the account's state is known, so one letter serves both. While it is
      // not (nothing has read the folder yet, or the CLI could not say) both are offered, and the
      // letter is Sign in's.
      const state = accountStates[provider.name]?.state;
      const signedIn = state === 'signed_in' || state === 'signed_in_api_key';
      if (!signedIn) {
        items.push({
          label: catalogCopy.signIn,
          action: 'sign-in-out',
          onSelect: () => setProfileEditor(provider.name),
          testId: `provider-row-sign-in-${provider.name}`,
        });
      }
      if (state !== 'not_signed_in') {
        items.push({
          label: catalogCopy.signOut,
          action: signedIn ? 'sign-in-out' : null,
          onSelect: () => {
            setSignOutError(null);
            setSigningOut(provider);
          },
          testId: `provider-row-sign-out-${provider.name}`,
        });
      }
    }
    if (account) {
      items.push(
        { kind: 'separator' },
        {
          label: catalogCopy.removeAccount,
          action: 'delete',
          destructive: true,
          onSelect: () => {
            setRemoveError(null);
            setRemoveAnyway(false);
            setRemovingAccount(provider);
            // The confirmation names how many chats are on the account: read it fresh.
            void refreshProfiles();
          },
          testId: `provider-row-remove-${provider.name}`,
        }
      );
    }
    return items;
  };

  const signOut = async () => {
    if (!signingOut || signOutBusy) return;
    setSignOutBusy(true);
    setSignOutError(null);
    try {
      const status = await signOutAccount(signingOut.name);
      setAccountStates((current) => ({ ...current, [status.account]: status }));
      setSigningOut(null);
      void refreshProviders?.();
    } catch (error) {
      setSignOutError(
        typeof error === 'string' ? error : errorMessage(error, accountSignInCopy.signOutFailed)
      );
    } finally {
      setSignOutBusy(false);
    }
  };

  const removeAccount = async () => {
    if (!removingAccount || removeBusy) return;
    const [provider, alias] = removingAccount.name.split('@');
    setRemoveBusy(true);
    setRemoveError(null);
    if (isCodingAgentProviderId(provider)) {
      // Signed out first, under the account's folder, then removed with its folder and name. A
      // sign-out that could not finish offers "Remove anyway".
      try {
        const result = await removeCodingAgentAccount(removingAccount.name, removeAnyway);
        if (result.removed) {
          setRemovingAccount(null);
          setRemoveAnyway(false);
          void refreshProfiles();
          void refreshProviders?.();
          void refreshAccountStates();
        } else {
          setRemoveAnyway(result.mayRemoveAnyway);
          setRemoveError(result.message || catalogCopy.removeFailed);
        }
      } catch (error) {
        setRemoveError(
          typeof error === 'string' ? error : errorMessage(error, catalogCopy.removeFailed)
        );
      } finally {
        setRemoveBusy(false);
      }
      return;
    }
    try {
      await deleteProviderProfile({
        path: { provider, alias },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      setRemovingAccount(null);
      void refreshProfiles();
      void refreshProviders?.();
    } catch (error) {
      // The default, worker or Crew task model refuses removal until it is changed; the daemon
      // says which, and the confirmation shows it in place.
      setRemoveError(
        typeof error === 'string' ? error : errorMessage(error, catalogCopy.removeFailed)
      );
    } finally {
      setRemoveBusy(false);
    }
  };

  const renderRow = (provider: ProviderDetails, primaryPanel: string | null) => {
    const agent = agentsByProviderId.get(provider.name);
    const setupPanel = setupPanelFor(provider);
    const expandable = agent !== undefined || setupPanel !== null;
    const retiredEndpointNotice =
      provider.name === 'azure_openai' && azureOnRetiredEndpoint ? (
        <Note
          tone="warning"
          role="status"
          testId="azure-retired-endpoint-notice"
          className="mx-3 mb-2"
          action={
            <Button
              size="sm"
              variant="secondary"
              onClick={() => void configureProviderViaModal(provider)}
            >
              {catalogCopy.configure}
            </Button>
          }
        >
          {RETIRED_AZURE_ENDPOINT_NOTICE}{' '}
          <InfoTip label={RETIRED_AZURE_ENDPOINT_HELP_LABEL} help={RETIRED_AZURE_ENDPOINT_HELP} />
        </Note>
      ) : null;

    // One status per row (principle 4, V4-26). A configured agent that is ready is said by
    // "Configured" alone: its pill ("Ready · signed in on your subscription") would be the same
    // news twice. Every state that needs attention keeps its pill, and so does a ready agent that
    // has not been set up yet, because the pill is what invites the "Use" in its panel.
    const agentPill = agent ? pillFor(agent.auth) : null;
    const showAgentPill =
      agentPill !== null && !(provider.is_configured && agentPill.tone === 'success');
    // The Models page's chip, Check and address. Its chip says Signed out for an agent, and a row
    // that is not set up says so with its action, so the agent's own pill would be the same news
    // twice.
    const decoration = isPage ? (decorateRow?.(provider) ?? null) : null;

    return (
      <React.Fragment key={provider.name}>
        <ProviderCard
          key={provider.name}
          provider={provider}
          onConfigure={() => void configureProviderViaModal(provider)}
          onLaunch={() => {
            setSwitchModelProvider(provider.name);
            setShowSwitchModelModal(true);
          }}
          isOnboarding={isOnboarding}
          expandable={expandable}
          expanded={expandable && openRows.has(provider.name)}
          onToggle={() => toggleRow(provider.name)}
          statusSlot={
            showAgentPill && !decoration ? (
              <StatusPill tone={agentPill.tone}>{agentPill.label}</StatusPill>
            ) : undefined
          }
          line={decoration?.line}
          pageSlot={decoration?.slot}
          hideConfigured={Boolean(decoration?.slot)}
          menu={rowMenu(provider)}
          nameEditor={
            renamingRow === provider.name ? (
              <AccountRenameInput
                initial={currentAccountName(provider)}
                placeholder={
                  provider.name.includes('@')
                    ? provider.name.slice(provider.name.indexOf('@') + 1)
                    : baseDisplayName(provider.name)
                }
                label={catalogCopy.renameLabel(provider.metadata.display_name)}
                onSave={(name) => renameRow(provider, name)}
                onDone={() => setRenamingRow(null)}
              />
            ) : undefined
          }
          summary={
            accountStates[provider.name]
              ? accountRowLine(accountStates[provider.name])
              : isCodingAgentProviderId(provider.name)
                ? agentCopy.rowSummary(AGENT_SUBSCRIPTION[provider.name])
                : (providerRowSummary[provider.name] ??
                  (provider.name.includes('@')
                    ? (provider.unavailable_reason ?? undefined)
                    : undefined))
          }
        >
          {expandable ? (
            <ViewPrimaryParticipant
              holds={primaryPanel === provider.name}
              onEngage={() => engage(provider.name)}
            >
              {agent ? (
                <div className="space-y-3">
                  <CodingAgentProvenance agent={agent} />
                  <CodingAgentBody agent={agent} controls={agentControls} />
                </div>
              ) : (
                setupPanel
              )}
              {isOnboarding && canAddProfile(provider.name) && (
                <div className="mt-3">
                  <Button variant="secondary" onClick={() => setProfileEditor(provider.name)}>
                    {catalogCopy.addAnotherAccount(provider.metadata.display_name)}
                  </Button>
                </div>
              )}
            </ViewPrimaryParticipant>
          ) : null}
        </ProviderCard>
        {decoration?.below}
        {retiredEndpointNotice}
      </React.Fragment>
    );
  };

  const renderSection = (group: OrderedProviderGroup, section: OrderedProviderSection) => {
    const isApiSection = group.key === 'commercial' && section.key === 'api';
    const foldKey = `${group.key}/${section.key}`;
    const {
      rows: drawn,
      total,
      foldable,
      expanded,
    } = folds.sectionRows(foldKey, section.providers);
    const sectionId = `${sectionsId}-${foldKey}`;
    const listId = `${sectionId}-rows`;
    // A tab is one view: the panel the person turned to last holds its one coral button.
    const primaryPanel = viewPrimaryOwner(engaged, viewPrimaryPanels(group));

    const rows = (
      <>
        {/*
          Issue #56, DR-17 requirement 3. The API-provider section — and only it —
          carries the standing one-line disclosure of what a model there can
          reach. The words come from the daemon, never from a literal here: a
          second copy of a sentence is a sentence that goes stale in one of its
          two homes and stays wrong.
        */}
        {isApiSection && (
          <NonPrivateModelDisclosureNote className="px-3 pb-2 text-supporting text-text-muted" />
        )}
        {/*
          The fastest path for someone who already holds a key, at the TOP of the
          section it belongs to rather than at the bottom of the page: paste it
          and the provider is detected, with no need to know which of twenty-odd
          rows is theirs.
        */}
        {isOnboarding && isApiSection && (
          <div className="br-provider-inset mb-4">
            <ViewPrimaryParticipant
              holds={primaryPanel === KEY_BOX_PANEL}
              onEngage={() => engage(KEY_BOX_PANEL)}
            >
              <CommercialSetupCard
                onSuccess={handleCommercialDetected}
                onStartTesting={onStartTesting}
              />
            </ViewPrimaryParticipant>
          </div>
        )}
        <div id={listId} className="br-provider-rows">
          {drawn.map((provider) => renderRow(provider, primaryPanel))}
        </div>
        {(foldable || isApiSection) && (
          <div className="br-provider-list-end">
            {foldable && (
              <ShowAll
                total={total}
                noun={catalogCopy.providers}
                expanded={expanded}
                controls={listId}
                testId={`catalog-show-all-${section.key}`}
                onExpandedChange={(open) => {
                  if (!open) refolded.current = sectionId;
                  folds.setExpanded(foldKey, section.providers, open);
                }}
              />
            )}
            {isApiSection && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="br-provider-add"
                data-testid="add-custom-provider-card"
                onClick={addCustomProvider}
              >
                <Plus aria-hidden />
                {catalogCopy.addCustom}
              </Button>
            )}
          </div>
        )}
      </>
    );

    return (
      <div key={section.key} id={sectionId} data-testid={`catalog-section-${section.key}`}>
        {section.label ? (
          <SettingSection title={section.label} help={section.help}>
            {rows}
          </SettingSection>
        ) : (
          <div className="biorouter-settings-list">{rows}</div>
        )}
      </div>
    );
  };

  const renderPanel = (group: OrderedProviderGroup) => (
    <div>
      {/* §14.5: why this tab has the tier it has. PRIVACY information, so it is a visible line,
          never an InfoTip, and it is the only line a panel opens with: the tab already names
          the group, and this line starts with the same words ("Private because…", "Public."). */}
      <p className="br-provider-tier-note text-supporting text-text-muted">{group.note}</p>

      {group.key === 'commercial' && agentControls.loadError && !agentControls.agents && (
        <div className="br-provider-inset mb-4">
          <CodingAgentLoadError message={agentControls.loadError} controls={agentControls} />
        </div>
      )}

      {group.sections.map((section) => renderSection(group, section))}

      {/*
        The decision-model providers this tab's tier holds have no row (they are not chat
        providers; `getOrderedProviderGroups`), so the tab says where they are. Settings only:
        first run is choosing a chat model, and this would be news about something else.
      */}
      {!isOnboarding && group.decisionProviders.length > 0 && (
        <div
          className="br-provider-decision-note"
          data-testid={`catalog-decision-models-${group.key}`}
        >
          <span className="text-secondary text-text-muted">
            {catalogCopy.decisionModels(
              group.decisionProviders.map(
                (provider) => provider.metadata.display_name || provider.name
              )
            )}
          </span>
          <InfoTip label={catalogCopy.decisionModelsLabel} help={catalogCopy.decisionModelsHelp} />
        </div>
      )}

      {group.key === 'local' && localFooter}

      {group.providers.length === 0 && group.key !== 'commercial' && (
        <p
          className="px-3 text-supporting text-text-muted"
          data-testid={`catalog-empty-${group.key}`}
        >
          {catalogCopy.emptyTab}
        </p>
      )}

      {/*
        Where an institution's gateway comes from, said once per catalog rather
        than implied by an empty tab. It is the honest answer to "why is my
        university not listed?", and it names the only two outcomes available:
        Biorouter recognises the endpoint, or it does not and the account is
        treated as public. A quiet line with the answer one hover away; the tab's own note
        already says the public half in full.
      */}
      {group.key === 'institutional' && (
        <div className="br-provider-other-institutions" data-testid="other-institutions-note">
          <span className="text-secondary text-text-muted">{catalogCopy.otherInstitutions}</span>
          <InfoTip label={catalogCopy.otherInstitutions} help={catalogCopy.otherInstitutionsHelp} />
        </div>
      )}
    </div>
  );

  const initialData = editingProvider && {
    engine: editingProvider.config.engine,
    display_name: editingProvider.config.display_name,
    api_url: editingProvider.config.base_url,
    api_key: '',
    models: editingProvider.config.models.map((m) => m.name),
    supports_streaming: editingProvider.config.supports_streaming ?? true,
  };
  const editable = editingProvider ? editingProvider.isEditable : true;
  // Named, and honest about first-time setup (W2-PRV-13): it read
  // "Configure  Provider" for every built-in declarative provider, set up or not.
  const editingName = editingProvider?.config.display_name || 'provider';
  const customModalTitle = !editingProvider
    ? customProviderCopy.add
    : !editingProvider.isConfigured
      ? customProviderCopy.setUp(editingName)
      : editable
        ? customProviderCopy.edit(editingName)
        : customProviderCopy.configure(editingName);

  const tabsList = (
    <TabsList
      aria-label={catalogCopy.tabsLabel}
      className={tabsHost === undefined ? 'br-provider-tabs' : 'br-provider-band-tabs border-b-0'}
    >
      {groups.map((group) => (
        <TabsTrigger
          key={group.key}
          value={group.key}
          className="gap-2"
          data-testid={`catalog-tab-${group.key}`}
        >
          <span
            className={`size-1.5 ${group.accentClassName} flex-shrink-0 rounded-full`}
            aria-hidden
          />
          {group.tabLabel}
        </TabsTrigger>
      ))}
    </TabsList>
  );

  return (
    <>
      {/*
        SD-1, stated once at the top of the page rather than on twenty rows.
        Storing a provider's API key still works in a browser — a secret is not a
        capability key — but the step *after* it, choosing which model becomes
        the default, is refused. Saying so here means the user learns it before
        pasting a key rather than after.
      */}
      <HostManagedModelNote className="mb-6" />

      <Tabs
        // While it settles no tab is selected (an empty value matches no trigger), unless the
        // person picked one: their pick is kept and opens as soon as the panel can draw at rest.
        value={settling ? (chosenTab ?? '') : activeTab}
        onValueChange={(value) => setChosenTab(value as ProviderGroupKey)}
        className="br-provider-catalog br-rows-flat flex flex-col"
      >
        {/* The shared underline tabs. The dot is the tier (§14.5), so it stays: it is the only
            colour that says private from public at a glance. In the page band they sit on the
            title's line, as Settings' do, and the band's own hairline is the one rule. They are
            drawn while the catalog settles too, none selected, so the band does not grow its
            tabs a second into the first run (FR-R2-1); the underline's first placement is at
            rest (`ui/tabs`), so it appears under the settled tab without travelling. */}
        {tabsHost === undefined ? tabsList : tabsHost ? createPortal(tabsList, tabsHost) : null}

        {settling ? (
          // The quiet skeleton at row height: the tier line, then three rows. Nothing in it can be
          // read as an answer (no "Nothing here yet.", no selected tab), so nothing on the first
          // screen is contradicted a second later (FR-R1-1).
          <div
            role="status"
            aria-label={providerPageCopy.loading}
            className="br-provider-skeleton"
            data-testid="provider-catalog-loading"
          >
            <Skeleton className="h-4 w-64" />
            <Skeleton className="h-10 w-full" />
            <Skeleton className="h-10 w-full" />
            <Skeleton className="h-10 w-full" />
          </div>
        ) : (
          /* Radix makes every panel a Tab stop, and this one draws no focus edge, so Tab from
             the tab list would land on a panel that shows nothing. A panel with rows hands that
             stop to its first control (V4-05, request WS-PRIMITIVES-3); one with no control to
             hand it to (an empty institutional tab) keeps it, so a keyboard user can still reach
             the line that explains why. */
          groups.map((group) => (
            <TabsContent
              key={group.key}
              value={group.key}
              className="mt-0"
              {...(group.providers.length > 0 ? { tabIndex: -1 } : {})}
            >
              {renderPanel(group)}
            </TabsContent>
          ))
        )}
      </Tabs>

      <CustomProviderDialog
        key={customDialogFor}
        open={showCustomProviderModal}
        onOpenChange={(open) => {
          if (!open) handleCloseCustomModal();
        }}
        title={customModalTitle}
        initialData={initialData}
        isEditable={editable}
        hasSavedKey={editingProvider?.isConfigured ?? true}
        savedKey={
          editingProvider
            ? { provider: editingProvider.id, key: editingProvider.config.api_key_env }
            : undefined
        }
        onSubmit={editingProvider ? handleUpdateCustomProvider : handleCreateCustomProvider}
        onCancel={handleCloseCustomModal}
        removal={customProviderRemoval}
      />
      {configuringProvider && (
        <ProviderConfigurationModal
          provider={configuringProvider}
          onClose={onCloseProviderConfig}
          onConfigured={onProviderConfigured}
          onAddProfile={
            canAddProfile(configuringProvider.name)
              ? () => {
                  setProfileEditor(configuringProvider.name);
                  setConfiguringProvider(null);
                }
              : undefined
          }
        />
      )}
      {profileProvider && (
        <ProviderProfileDialog
          key={profileEditor}
          provider={profileProvider}
          providerName={profileProviderName ?? profileProvider.provider}
          initialProfile={editedProfile}
          takenNames={takenAccountNames(profileProvider.provider, editedProfile?.selector)}
          available={providers.some((entry) => entry.name === profileEditor && entry.is_configured)}
          hostManaged={hostManaged}
          onClose={() => {
            setProfileEditor(null);
            if (hasAgentAccounts) void refreshAccountStates();
          }}
          onChange={() => {
            void refreshProfiles();
            void refreshProviders?.();
          }}
          onRemoved={() => {
            void refreshProfiles();
            void refreshProviders?.();
          }}
          onCheck={async (selector) => {
            const result = (await refreshProviders?.()) ?? (await getProviders(true));
            return result.some((provider) => provider.name === selector && provider.is_configured);
          }}
          onChoose={(selector) => {
            setProfileEditor(null);
            handleProviderReady(selector);
          }}
        />
      )}
      {removingAccount && (
        <ConfirmationModal
          isOpen
          title={catalogCopy.removeTitle(removingAccount.metadata.display_name)}
          message={catalogCopy.removeMessage(
            Boolean(
              profiles?.providers.find(
                (entry) => entry.provider === removingAccount.name.split('@')[0]
              )?.native
            ),
            profiles?.profiles.find((profile) => profile.selector === removingAccount.name)?.chats
          )}
          confirmLabel={removeAnyway ? accountSignInCopy.removeAnyway : catalogCopy.removeConfirm}
          cancelLabel="Cancel"
          confirmVariant="destructive"
          isSubmitting={removeBusy}
          onConfirm={() => void removeAccount()}
          onCancel={() => {
            setRemovingAccount(null);
            setRemoveAnyway(false);
          }}
        >
          {removeError ? (
            <p role="alert" className="text-supporting text-text-danger">
              {removeError}
            </p>
          ) : null}
          {removeAnyway ? (
            <p className="text-supporting text-text-muted">
              {removingAccount.name.startsWith('codex@')
                ? accountSignInCopy.removeAnywayLineCodex
                : accountSignInCopy.removeAnywayLine}
            </p>
          ) : null}
        </ConfirmationModal>
      )}
      {signingOut && (
        <ConfirmationModal
          isOpen
          title={accountSignInCopy.signOutTitle(signingOut.metadata.display_name)}
          message={accountSignInCopy.signOutMessage(signingOut.metadata.display_name)}
          confirmLabel={accountSignInCopy.signOutConfirm}
          cancelLabel={accountSignInCopy.cancel}
          confirmVariant="destructive"
          isSubmitting={signOutBusy}
          onConfirm={() => void signOut()}
          onCancel={() => setSigningOut(null)}
        >
          {signOutError ? (
            <p role="alert" className="text-supporting text-text-danger">
              {signOutError}
            </p>
          ) : null}
        </ConfirmationModal>
      )}
      {showSwitchModelModal && (
        <SwitchModelModal
          sessionId={chatSessionId}
          privacyTier={chatPrivacyTier}
          onChooseForUnsentChat={unsentChatTabId ? holdForUnsentChat : undefined}
          unsentChatTabId={unsentChatTabId}
          onClose={() => setShowSwitchModelModal(false)}
          setView={handleSetView}
          onModelSelected={onModelSelected}
          initialProvider={switchModelProvider}
          initialModel={switchModelInitial}
          titleOverride={catalogCopy.chooseModel}
        />
      )}
    </>
  );
}
