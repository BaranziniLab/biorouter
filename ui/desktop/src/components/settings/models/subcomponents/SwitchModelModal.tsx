import { useEffect, useState, useCallback, useId, useMemo, useRef } from 'react';
import { ExternalLink, Lock, RefreshCw } from '../../../icons/app-icons';
import { ENTITY_ICONS } from '../../../icons/entity-icons';

import { ModalShell } from '../../../ModalShell';
import { Button } from '../../../ui/button';
import { Checkbox } from '../../../ui/Checkbox';
import CustomRadio from '../../../ui/CustomRadio';
import { InfoTip } from '../../../ui/info-tip';
import { Note } from '../../../ui/note';
import { QUICKSTART_GUIDE_URL } from '../../providers/modal/constants';
import { Input } from '../../../ui/input';
import { Spinner } from '../../../ui/spinner';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../../ui/Tooltip';
import { Select } from '../../../ui/Select';
import { errorMessage } from '../../../../utils/conversionUtils';
import { useConfig } from '../../../ConfigContext';
import { CREW_MODEL_FIXED_TEXT, useModelAndProvider } from '../../../ModelAndProviderContext';
import { useChatCrewAccessState } from '../../../crew/access/chatCrewAccess';
import type { View, ViewOptions } from '../../../../utils/navigationUtils';
import {
  codingAgentStatusOnce,
  isCodingAgentProviderId,
  saveCodingAgentCommand,
} from '../../../onboarding/codingAgentControls';
import Model, {
  codingAgentCatalogNote,
  providerModelUpdates,
  usesCodingAgentCatalog,
  getProviderMetadata,
} from '../modelInterface';
import { agentCopy } from '../../../onboarding/copy';
import { getPredefinedModelsFromEnv, shouldShowPredefinedModels } from '../predefinedModelsUtils';
import { pickerFitLabel } from '../localModelMemory';
import { stateWord } from '../localModelFacts';
import { AffiliationBadge } from '../../../ui/AffiliationBadge';
import {
  affiliationPresentation,
  readProviderAffiliation,
} from '../../../privacy/providerAffiliation';
import { HostManagedModelNote } from '../../../privacy/HostManagedModelNote';
import { HOST_MANAGED_MODEL_TITLE } from '../../../privacy/hostManagedModelCopy';
import { isBrowserSurface } from '../../../../utils/surface';
import {
  providersAreHostManaged,
  useProvidersAreHostManaged,
} from '../../../../utils/providerSetupAccess';
import { switchModelCopy } from '../copy';
import { isDecisionProvider } from '../../../decisions/decisionWire';
import { DecisionModelInstall } from '../../../decisions/DecisionModelInstall';
import { readResolvedProviderTier } from '../../../privacy/useBoundProviderTier';
import { TIER_EFFECT_COPY, decisionModelPlace } from '../../../decisions/decisionWords';
import type { PrivacyBasis } from '../../../../utils/sessionDecisions';
import { modelDisplayName } from '../../../bottom_menu/modelLabel';
import './model-dialogs.css';
import {
  llamacppStatus,
  ProviderType,
  type CatalogRead,
  type LlamaCppModel,
  type LlamaCppSystemInfo,
  type ProviderDetails,
  type SessionClassification,
} from '../../../../api';

// Declared catalogues arrive with their available default first; live lists
// keep the provider's own priority order. Preserve either order when choosing
// a model for a fresh selection.
type ModelOption = {
  value: string;
  label: string;
  provider: string;
  providerType?: ProviderType;
  isDisabled?: boolean;
  detail?: string;
  /** The raw id under a display name that differs from it (T1 F2), drawn as data. */
  idLine?: string;
};

function findFirstAvailableModel(models: ModelOption[]): string | null {
  const validModels = models.filter(
    (m) => m.value !== 'custom' && m.value !== '__loading__' && !m.value.startsWith('__')
  );
  if (validModels.length === 0) return null;
  return validModels[0].value;
}

const llamaModelOption = (
  modelName: string,
  catalog: Map<string, LlamaCppModel>,
  system: LlamaCppSystemInfo | null,
  selectedProvider: ProviderDetails
): ModelOption => {
  const entry = catalog.get(modelName);
  if (!entry) {
    return {
      value: modelName,
      label: modelName,
      provider: selectedProvider.name,
      providerType: selectedProvider.provider_type,
    };
  }

  // THREE facts, not six. This row is ~46 characters wide before it wraps, and
  // the six-fact version ran to ~110 — two wrapped lines of near-identical grey
  // text per row, which is what made the list unreadable and (with the old fixed
  // row height) unclickable. What survives is what a user chooses BY: how big the
  // download is, whether they already have it, and whether it suits this machine.
  // The fallback state and the raw `owner/repo:QUANT` spec are diagnostics, not
  // selection criteria — LocalModelInventory in Settings is where those belong.
  // Both words are the Settings row's: its one state word (`stateWord`: "Installed", "Downloaded
  // in Ollama", "Partial download", "Needs download"; this list said "Downloaded" where Settings
  // says "Installed") and its fit ("Fits this Mac", "Below the 32 GB minimum").
  const detail = [entry.download_size, stateWord(entry), pickerFitLabel(entry, system)]
    .filter(Boolean)
    .join(' · ');

  return {
    value: modelName,
    label: entry.display_name,
    provider: selectedProvider.name,
    providerType: selectedProvider.provider_type,
    detail,
  };
};

/**
 * A chat model's row (T1 F2): its display name ("Claude Haiku 5.5"), the name the chip and every
 * other surface show, with the id it stands for under it.
 */
const chatModelOption = (
  modelName: string,
  selectedProvider: ProviderDetails,
  detail?: string
): ModelOption => {
  const label = modelDisplayName(modelName);
  return {
    value: modelName,
    label,
    provider: selectedProvider.name,
    providerType: selectedProvider.provider_type,
    ...(label !== modelName ? { idLine: modelName } : {}),
    ...(detail ? { detail } : {}),
  };
};

/**
 * A coding agent's row mark, from its catalog row: "Older" when the CLI names a
 * newer model for it, "Codex's default" on the CLI's own default when another
 * row leads (Biorouter's default leads even then).
 */
const catalogRowDetail = (
  catalog: CatalogRead | null | undefined,
  modelName: string,
  index: number,
  agentName: string
): string | undefined => {
  const row = catalog?.models?.find((entry) => entry.id === modelName);
  if (!row) return undefined;
  if (row.upgrade) return agentCopy.catalogOlder;
  if (row.cliDefault && index > 0) return agentCopy.catalogCliDefault(agentName);
  return undefined;
};

const modelOptionSearchText = (option: ModelOption) =>
  [option.value, option.label, option.detail].filter(Boolean).join(' ').toLowerCase();

/**
 * §14.2's pre-flight reason, rendered before the attempt rather than after it:
 * ON each barred row of the menu, and beside the field — with the confirm
 * disabled — whenever the selection itself is barred. The second half is not
 * redundant. A disabled row does not stop a barred model reaching the field
 * (see `validation`), and until F3 the confirm only found out about one when it
 * was clicked.
 *
 * It names the way back. The classification only rises on its own
 * (`update_session_metadata` never lowers `privacy_tier`), but §14.6's
 * declassification shipped: History, then the chat, then Make public
 * (`DeclassifySessionDialog`), the same path Gate A's refusal card names. This
 * comment used to say that control did not exist, so the reason stopped short
 * of the one exit there is (W2-PRV-7).
 */
export const PUBLIC_MODEL_IN_PRIVATE_CHAT =
  'Unavailable: this is a private chat, so only private models may run in it. Make it public from History to use this one.';

/**
 * W2-PRV-7 / privacy-tiers §14.8. The other direction of the ratchet, said
 * before the switch instead of discovered after it: a public chat switched to a
 * private model becomes private with its next message, and public models are
 * then refused in it. Informational, never blocking: going private is the safe
 * direction.
 */
export const PRIVATE_MODEL_IN_PUBLIC_CHAT_TIP =
  'This chat becomes private after your next message.';

/** What going private means for this chat: the InfoTip beside the line above (owner, 2026-11-13). */
export const PRIVATE_MODEL_IN_PUBLIC_CHAT_HELP =
  "Public models can't be used in it again unless you make it public from History.";

/** The InfoTip's name: "About this chat going private". */
const PRIVATE_MODEL_IN_PUBLIC_CHAT_LABEL = 'this chat going private';

/**
 * The line under the model list when a public chat picks a private model, in both layouts. When
 * the chat really goes private, the line says so and its info icon says what that rules out;
 * when a decision model or a public parent keeps it public (DR-33), the line says that instead
 * and needs no icon.
 */
function BecomesPrivateLine({ tip }: { tip: string }) {
  const goesPrivate = tip === PRIVATE_MODEL_IN_PUBLIC_CHAT_TIP;
  return (
    <p
      data-testid="switch-model-becomes-private"
      className="text-supporting text-text-muted [overflow-wrap:anywhere]"
    >
      {tip}
      {goesPrivate ? (
        <>
          {' '}
          <InfoTip
            label={PRIVATE_MODEL_IN_PUBLIC_CHAT_LABEL}
            help={PRIVATE_MODEL_IN_PUBLIC_CHAT_HELP}
          />
        </>
      ) : null}
    </p>
  );
}

/**
 * DR-33 (design §5): the switch's tip on a chat a decision model keeps public,
 * "This chat stays public: its decision models include joey-1 · Baseten.", or,
 * on a subagent its public parent's ceiling keeps public, "This chat stays
 * public: it is part of a public chat's work." (no model of its own changes
 * that, so "becomes private" would be wrong there). `null` when nothing but
 * the chat's own model decides.
 */
export function privacyBasisKeepsPublic(basis: PrivacyBasis | null | undefined): string | null {
  if (!basis) return null;
  if (basis.source === 'parent') return TIER_EFFECT_COPY.switchStaysPublicParent;
  if (!basis.model) return null;
  const model = [basis.model, basis.place].filter(Boolean).join(' · ');
  return TIER_EFFECT_COPY.switchStaysPublic(model);
}

/**
 * A provider row in the picker. `unavailableReason` is set for a provider the
 * user HAS set up that cannot run right now — the daemon's own sentence, from
 * `ProviderDetails.unavailable_reason`.
 */
type ProviderOption = {
  value: string;
  label: string;
  unavailableReason?: string;
  /**
   * Set for a decision-model provider (`baseten_decision`, `ollama_decision`,
   * `llamacpp_decision`): the menu lists it
   * under its own "Decision models" heading, with its instance-resolved tier (`resolved_tier`,
   * never the type-level `metadata.tier`) and what such a model does.
   */
  decision?: { tier: 'private' | 'public' | undefined };
  detail?: string;
};

/**
 * The decision providers whose models a person can install from here (`DecisionModelInstall`):
 * Ollama's, into the Ollama on this computer, and the Clef models on the bundled Llama Server.
 * Baseten's are hosted and need only a key.
 */
const OLLAMA_DECISION_PROVIDER = 'ollama_decision';
const LLAMACPP_DECISION_PROVIDER = 'llamacpp_decision';
const INSTALLABLE_DECISION_PROVIDERS: readonly string[] = [
  OLLAMA_DECISION_PROVIDER,
  LLAMACPP_DECISION_PROVIDER,
];

/** A decision provider's detail line: its tier when the daemon resolved one, then what it does. */
function decisionProviderDetail(tier: 'private' | 'public' | undefined): string {
  const word =
    tier === 'private'
      ? switchModelCopy.decisionPrivate
      : tier === 'public'
        ? switchModelCopy.decisionPublic
        : null;
  return [word, switchModelCopy.decisionDetail].filter(Boolean).join(' \u00b7 ');
}

/**
 * The provider menu, grouped: chat models first, then the decision models under their own
 * heading, then "Use other provider". A catalog with no decision provider stays one flat list.
 */
export function groupProviderOptions(
  options: ProviderOption[]
): ProviderOption[] | Array<{ label?: string; options: ProviderOption[] }> {
  const decision = options.filter((option) => option.decision);
  if (decision.length === 0) return options;
  const other = options.filter((option) => option.value === 'configure_providers');
  const chat = options.filter(
    (option) => !option.decision && option.value !== 'configure_providers'
  );
  return [
    { options: chat },
    { label: switchModelCopy.decisionGroup, options: decision },
    ...(other.length > 0 ? [{ options: other }] : []),
  ];
}

/**
 * A provider row: as a model row is, except that a decision provider's row carries the padlock
 * when its resolved tier is private, so the tier is a shape as well as a word.
 */
const DecisionMark = ENTITY_ICONS.decision;

const renderProviderOptionLabel = (
  rawOption: unknown,
  meta: { context: 'menu' | 'value' },
  blockedReason?: string | null
) => {
  const option = rawOption as ProviderOption;
  if (!option.decision || meta.context !== 'menu' || blockedReason) {
    return renderModelOptionLabel(rawOption, meta, blockedReason);
  }
  return (
    <div className="min-w-0 py-0.5" data-decision-provider={option.value}>
      <div className="flex min-w-0 items-center gap-1.5 text-label text-current">
        <DecisionMark
          aria-hidden
          className="size-3.5 shrink-0"
          data-testid="decision-provider-mark"
        />
        <span className="truncate">{option.label}</span>
        {option.decision.tier === 'private' && (
          <Lock aria-hidden className="size-3.5 shrink-0" data-testid="decision-provider-lock" />
        )}
      </div>
      <div className="mt-0.5 line-clamp-2 text-supporting text-current opacity-70">
        {option.detail}
      </div>
    </div>
  );
};

/**
 * The one reason this dialog writes itself rather than quoting the daemon, for
 * the one row that can arrive from outside the catalog.
 *
 * A chat's own binding may name a provider that is not set up here at all — a
 * session bound to `xiaomi_mimo` on a machine that has never configured it — and
 * since D6 the dialog OPENS on that binding. Such a provider is deliberately
 * absent from the list (`is_configured || unavailable_reason` keeps out what was
 * never set up), so without this row the field would sit blank while the model
 * beside it named a real model, and the confirm would happily attempt the bind.
 *
 * It is written for a person, like every other sentence on this surface, and it
 * names the repair that exists: the "Use other provider" row directly below.
 */
const PROVIDER_NOT_SET_UP = 'this provider is not set up in Biorouter';

/**
 * F3 / privacy-tiers §14.3 P4 — what a switch from THIS dialog changes, said in
 * the dialog, before the user commits.
 *
 * Opened from a chat, the dialog changes that chat and nothing else unless the
 * box below the pickers is ticked; opened with no chat — Home's composer,
 * Models > In use, onboarding — the only thing it can change is the model new
 * chats start on, in every window. A chat not sent yet counts as a chat
 * (W2-PRV-6, `onChooseForUnsentChat`). The old description, "for
 * your chats", fitted neither, and the switch it described did both.
 */
export const SWITCH_SCOPE_THIS_CHAT = 'Select a provider and model for this chat.';
export const SWITCH_SCOPE_NEW_CHATS =
  'Applies to new chats in every window. Existing chats keep their model.';
export const ALSO_FOR_NEW_CHATS_LABEL = 'Also use for new chats';
/**
 * SD-18. In a browser the daemon admits to provider setup, a pick here changes the default new
 * chats start on and never the open chat's model (`/agent/update_provider` is refused there),
 * so the chat's half of the choice is drawn, unavailable, with this line as its reason.
 */
export const USE_FOR_THIS_CHAT_LABEL = 'Use for this chat';
export const BROWSER_KEEPS_CHAT_MODEL =
  'In a browser, an open chat keeps its model. New chats use the default you choose here.';
/**
 * SD-18. The page states the host's default as its capability (SD-12), so a public default
 * keeps private chats out of the page's reach. Said before the switch, never after.
 */
export const BROWSER_PUBLIC_DEFAULT_HIDES_PRIVATE =
  'Private chats stay out of reach in this browser while a public model is the default.';
export const ALSO_FOR_NEW_CHATS_HINT =
  'New chats in every window will start on this model. Left unticked, only this chat changes.';

/**
 * Serves a provider row as well as a model row: both carry a `label`, and only a
 * model row has a `detail` of its own, so a provider row shows its label alone
 * until there is a reason to print beneath it.
 */
const renderModelOptionLabel = (
  rawOption: unknown,
  meta: { context: 'menu' | 'value' },
  blockedReason?: string | null
) => {
  const option = rawOption as ModelOption;
  const detail = meta.context === 'menu' && blockedReason ? blockedReason : option.detail;
  const idLine = meta.context === 'menu' ? option.idLine : undefined;

  if (!detail && !idLine) {
    return option.label;
  }

  if (meta.context === 'value') {
    return <span className="block max-w-full truncate">{option.label}</span>;
  }

  return (
    <div className="min-w-0 py-0.5">
      <div className="truncate text-label text-current">{option.label}</div>
      {idLine && (
        <div className="truncate font-mono text-code text-current opacity-70">{idLine}</div>
      )}
      {detail && (
        <div className="mt-0.5 line-clamp-2 text-supporting text-current opacity-70">{detail}</div>
      )}
    </div>
  );
};

/**
 * Where "Use other provider" sends the catalog back to, and for which chat.
 * HashRouter: the screen the dialog was opened on is the hash, without its `#`.
 *
 * T3-SH-2: a chat not sent yet has no session to name, so it is named by its
 * tab (`heldChatTabId`), and the catalog's model step holds its pick for that
 * chat rather than writing the model every new chat starts on.
 */
export function configureProvidersReturn(
  sessionId: string | null,
  privacyTier: SessionClassification | undefined,
  unsentChatTabId?: string
): ViewOptions {
  const returnTo = window.location.hash.replace(/^#/, '') || '/';
  if (sessionId) {
    return { returnTo, resumeSessionId: sessionId, ...(privacyTier ? { privacyTier } : {}) };
  }
  return unsentChatTabId ? { returnTo, heldChatTabId: unsentChatTabId } : { returnTo };
}

type SwitchModelModalProps = {
  sessionId: string | null;
  onClose: () => void;
  setView: (view: View, options?: ViewOptions) => void;
  onModelSelected?: (model: string) => void;
  initialProvider?: string | null;
  initialModel?: string | null;
  titleOverride?: string;
  /**
   * The tier of the chat being switched (issue #56, §14.2) — "pre-flight, not
   * post-refusal". A public model in a private chat is rendered disabled with
   * the reason inline — its row in the menu, and the confirm whenever it is the
   * selection — instead of being offered, accepted, and then refused by Gate A
   * with a 409.
   *
   * `undefined` judges nothing: the settings grid opens this modal with no
   * session at all (`sessionId={null}`), and a modal that greyed out every
   * public model there would be wrong on every machine.
   */
  privacyTier?: SessionClassification;
  /**
   * W2-PRV-6. Set for a chat that has not been sent yet: the dialog then offers
   * the started-chat scope ("for this chat", with "Also use for new chats"), and
   * a pick is handed here to hold until the chat starts, instead of rewriting
   * the model new chats start on. See `pendingChatModel.ts`.
   */
  onChooseForUnsentChat?: (model: Model) => void;
  /**
   * T3-SH-2. The tab of the unsent chat `onChooseForUnsentChat` holds a pick
   * for, so "Use other provider" can name that chat to the catalog it opens.
   */
  unsentChatTabId?: string;
  /**
   * DR-33: a decision model is why this public chat stays public (the daemon's
   * `privacyBasis`). A switch to a private model then keeps it public, and the
   * tip says so in place of "After your next message this chat becomes private".
   */
  privacyBasis?: PrivacyBasis | null;
};
export const SwitchModelModal = ({
  sessionId,
  onClose,
  setView,
  onModelSelected,
  initialProvider,
  initialModel,
  titleOverride,
  privacyTier,
  onChooseForUnsentChat,
  unsentChatTabId,
  privacyBasis = null,
}: SwitchModelModalProps) => {
  const { getProviders, getProviderModels, read, upsert } = useConfig();
  const { changeModel, currentModel, currentProvider } = useModelAndProvider();
  /**
   * W2-PRV-15. A chat with Crew access keeps the model its access was granted
   * on: the daemon refuses any other (`crew_model_fixed`). Said up front, with
   * every control that could change the model disabled, rather than offered and
   * then refused. Read from the state the open chat already published; this
   * never fetches, so a chat whose lookup has not answered is offered as usual
   * and the refusal, if any, is shown in place (`onRefusal` below).
   */
  const crewAccessState = useChatCrewAccessState(sessionId);
  /**
   * SD-18: a browser served by `biorouter serve` never moves a chat's model. The daemon refuses
   * `/agent/update_provider` there, because the page states the host default as
   * `X-Caller-Provider` and a chat moved to another tier would leave the page's reach. So in a
   * browser every pick here is the default new chats start on, whatever opened the dialog: a
   * started chat keeps its model (and says so below), and an unsent chat holds no pick of its
   * own, since it starts on that default anyway.
   */
  const browser = isBrowserSurface();
  /** Whether a pick here is about one chat (started or not) rather than new chats. */
  const chatScope = !browser && (!!sessionId || !!onChooseForUnsentChat);
  // A Crew chat's fixed model is about the chat, which a browser never switches.
  const crewFixed =
    !browser &&
    !!sessionId &&
    crewAccessState !== null &&
    crewAccessState !== 'unknown' &&
    crewAccessState !== 'none';
  const [providerOptions, setProviderOptions] = useState<ProviderOption[]>([]);
  const [activeProviders, setActiveProviders] = useState<ProviderDetails[]>([]);
  const [modelOptionsByProvider, setModelOptionsByProvider] = useState<
    Record<string, ModelOption[]>
  >({});
  // A coding agent's one muted line under the model field: why its list is not
  // the account's own (signed out, the CLI did not answer, still listing), or
  // that Biorouter's default is not offered to this account.
  const [catalogNoteByProvider, setCatalogNoteByProvider] = useState<Record<string, string | null>>(
    {}
  );
  const [provider, setProvider] = useState<string | null>(
    initialProvider || currentProvider || null
  );
  // Only carry over the currently-running model when the provider being
  // configured matches the current chat provider. When switching providers
  // (e.g. opening the dialog with initialProvider=openai while running
  // anthropic), start empty so the auto-select effect picks the first model
  // for the selected provider instead of showing a model from the wrong one.
  const initialProviderResolved = initialProvider || currentProvider || null;
  const carryOverCurrentModel =
    !!currentModel && !!currentProvider && currentProvider === initialProviderResolved;
  const [model, setModel] = useState<string>(
    initialModel || (carryOverCurrentModel ? currentModel : '')
  );
  const [isCustomModel, setIsCustomModel] = useState(false);
  const [attemptedSubmit, setAttemptedSubmit] = useState(false);
  const [usePredefinedModels] = useState(shouldShowPredefinedModels());
  const [selectedPredefinedModel, setSelectedPredefinedModel] = useState<Model | null>(null);
  const [predefinedModels, setPredefinedModels] = useState<Model[]>([]);
  const [loadingModels, setLoadingModels] = useState<boolean>(false);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const modelRequest = useRef<AbortController | null>(null);
  const [userClearedModel, setUserClearedModel] = useState(false);
  const [providerInputValue, setProviderInputValue] = useState('');
  const [modelInputValue, setModelInputValue] = useState('');
  const loadedProvidersRef = useRef(false);
  /**
   * W2-PRV-5 — coding agents the catalog shows as Ready (installed, signed in on
   * the person's subscription) whose command key was never saved. The daemon
   * reports such an agent unconfigured until "Use <agent>" writes that key, so
   * this list dropped a signed-in Codex without a word. It is offered here, and
   * choosing it makes the same one write before the switch.
   */
  const [connectOnChoose, setConnectOnChoose] = useState<ReadonlySet<string>>(new Set());

  /**
   * The providers this chat may not be switched to (§14.2, Gate A's pre-flight).
   *
   * Keyed on the same `metadata.tier` field the daemon's own
   * `available_private_providers` filters on when it builds the repair card, so
   * this list can never disagree with what a refusal would offer — and with the
   * same POLARITY. The daemon asks `metadata.tier.is_private()` and offers
   * nothing else, so the mirror here is `!== 'private'` rather than
   * `=== 'public'`.
   *
   * That distinction is load-bearing today, not just under a future third tier.
   * `ProviderMetadata::tier` is `#[serde(default)]` over a `ProviderTier` whose
   * `Default` is deliberately `Public` ("a provider module that forgets
   * `tier()` gets less reach, never more"), which is why the generated client
   * types it optional. A provider whose metadata omits the field therefore
   * arrives here as `undefined` while the daemon has already resolved it to
   * Public — `=== 'public'` would leave that row selectable and then let Gate A
   * refuse it with a 409, which is the post-refusal failure this pre-flight
   * exists to replace.
   *
   * The one way the two tiers can still differ is a provider whose shipped
   * metadata claims Private while its bound instance resolves Public (an
   * `ollama` re-pointed by `OLLAMA_HOST`). That case stays *offered* here and is
   * refused by Gate A — a missing warning, never a false one. The reverse, a
   * metadata-Public provider that is really Private, cannot occur, so nothing
   * this greys out was ever selectable.
   */
  const publicProviderNames = useMemo(
    () =>
      new Set(
        activeProviders
          .filter((provider) => provider.metadata.tier !== 'private')
          .map((provider) => provider.name)
      ),
    [activeProviders]
  );

  /**
   * DR-26's third axis for the provider selected in this modal (issue #56) —
   * *under whose agreements?*, answered **before** the switch rather than after
   * a refusal, which is the same "pre-flight, not post-refusal" rule the tier
   * pre-flight above follows.
   *
   * ⚠ **Read off the `ProviderDetails` ROW, never `metadata`.** The daemon
   * resolves this field from a live instance (`ProviderAffiliation::of`, through
   * `providers::create`), which is what makes it safe to render as a claim; the
   * metadata beside it is the type-level tier that `publicProviderNames` above
   * documents at length as unsafe to badge.
   *
   * ⚠ **The tier is deliberately NOT badged here.** The only tier this modal has
   * is `metadata.tier`, the type-level claim, and a Private pill hung on it would
   * read Private for an `ollama` re-pointed off this machine — exactly the
   * demotion the tier exists to catch. The tier's pre-flight on this surface is
   * the greyed-out row and its inline reason; the affiliation is a resolved
   * instance value and can be stated outright.
   */
  const selectedAffiliation = useMemo(
    () => readProviderAffiliation(activeProviders.find((row) => row.name === provider)),
    [activeProviders, provider]
  );
  /**
   * R1-9: a decision provider says where it runs in one plain line, the same words
   * for both ("Runs on this computer.", "Runs on Baseten."). A local model's
   * affiliation said that too, as a privacy sentence, and Baseten (public) had none,
   * so the two read differently for one kind of choice. An institutional
   * affiliation is not where it runs, so it still shows beside the line.
   */
  const selectedDecisionPlace = useMemo(() => {
    if (!provider || !isDecisionProvider(provider)) return null;
    const row = activeProviders.find((entry) => entry.name === provider);
    return decisionModelPlace(provider, { tier: readResolvedProviderTier(row) });
  }, [activeProviders, provider]);
  const selectedAffiliationWords =
    selectedDecisionPlace && selectedAffiliation?.kind === 'local'
      ? null
      : affiliationPresentation(selectedAffiliation);

  // W2-PRV-7: the provider the selection would bind, and whether that makes a
  // public chat private (see PRIVATE_MODEL_IN_PUBLIC_CHAT_TIP). Never in a
  // browser, where the pick binds no chat (SD-18).
  const selectedProviderName = usePredefinedModels ? selectedPredefinedModel?.provider : provider;
  const becomesPrivate =
    chatScope &&
    !!sessionId &&
    privacyTier === 'public' &&
    activeProviders.find((row) => row.name === selectedProviderName)?.metadata.tier === 'private';
  // DR-33: a chat its decision models made public stays public on a private model.
  const becomesPrivateTip =
    privacyBasisKeepsPublic(privacyBasis) ?? PRIVATE_MODEL_IN_PUBLIC_CHAT_TIP;

  /**
   * SD-1, at the one place every model picker in the app ends up.
   *
   * ⚠ **This is the choke point, so it is guarded here as well as at each
   * entry.** `ModelsBottomBar`, `ModelSettingsButtons`, `ProviderGrid` and
   * `ProviderGuard` all open this dialog, and each of them now refuses to on a
   * browser surface — but an entry point that forgets is a picker that submits,
   * and `changeModel` writes `BIOROUTER_PROVIDER` through
   * `/config/set_provider`, which the daemon refuses with prose written for an
   * AI agent. The same "pre-flight, not post-refusal" rule the tier check above
   * follows. Since SD-18 a browser the daemon admits to provider setup is not
   * host-managed, and this dialog changes its default (see `chatScope`).
   */
  const hostManaged = useProvidersAreHostManaged();
  /** SD-18: a started chat in an admitted browser keeps its model, said beside the choice. */
  const browserKeepsChatModel = browser && !hostManaged && !!sessionId;
  /** SD-18: a browser moving the default from a private model to a public one is told first. */
  const tierOfProvider = (name: string | null | undefined) =>
    activeProviders.find((row) => row.name === name)?.metadata.tier;
  const browserPublicDefaultHidesPrivate =
    browser &&
    !hostManaged &&
    !!selectedProviderName &&
    selectedProviderName !== currentProvider &&
    tierOfProvider(currentProvider) === 'private' &&
    tierOfProvider(selectedProviderName) === 'public';
  const browserKeepsChatModelId = useId();

  /**
   * The tier pre-flight is about the chat a pick would bind. In a browser no pick binds the
   * chat (SD-18), so nothing is barred for the chat's sake.
   */
  const chatTier = chatScope ? privacyTier : undefined;
  const blockedReasonFor = useCallback(
    (providerName: string | undefined | null) =>
      chatTier === 'private' && providerName && publicProviderNames.has(providerName)
        ? PUBLIC_MODEL_IN_PRIVATE_CHAT
        : null,
    [chatTier, publicProviderNames]
  );

  /**
   * F6 of the 2026-09-10 provider QA run — the same "pre-flight, not
   * post-refusal" rule as {@link blockedReasonFor}, one level up: a whole
   * PROVIDER that cannot run.
   *
   * With `CODEX_COMMAND` pointed at a path that did not exist, Codex stayed
   * selectable here, and the bind was then refused by `from_env` with a toast in
   * the far corner. The daemon now serves such a row with `is_configured: false`
   * and the reason, and the row stays in the list — disabled, with the reason on
   * it — rather than vanishing, because a provider the user chose and cannot
   * find is exactly the one they need to be told about. The words are the
   * daemon's (`CodingAgentKind::not_installed_summary`), the same sentence a turn
   * would have failed with.
   */
  const unavailableReasonFor = useCallback(
    (providerName: string | undefined | null) => {
      const reason = providerOptions.find(
        (option) => option.value === providerName
      )?.unavailableReason;
      return reason ? `Unavailable: ${reason}` : null;
    },
    [providerOptions]
  );

  /**
   * The form's verdict, DERIVED from the selection on every render — never
   * computed inside a click (F3, QA of 7c96d796, 2026-09-10).
   *
   * ⚠ **A disabled row is not a disabled selection.** `isOptionDisabled` keeps a
   * barred model from being PICKED, but the field can hold one the menu never
   * offered: the auto-select effect below takes the provider's first model
   * without asking it (`findFirstAvailableModel`), `initialModel` and the
   * carried-over current model arrive from the caller, and the custom-model
   * field and the predefined list bypass the option list outright. Choosing
   * Claude Code in a private chat filled the field with a model whose every row
   * was disabled while "Select model" stayed live — validity started `true` and
   * was first computed inside the click. The click was refused, so the gate
   * held; the pre-flight did not.
   *
   * So the rule is asked of whatever the selection IS. `blocked` is shown beside
   * the field and disables the confirm before anything is clicked;
   * `attemptedSubmit` only decides whether the "nothing chosen yet" messages
   * show, because those are prompts, not refusals. `handleSubmit` reads the same
   * verdict, as the fallback for a submit that arrives some other way.
   *
   * Two refusals, at two levels, both pre-flight. `blocked` is the MODEL's (a
   * public model in a private chat) and shows beside the model field;
   * `providerBlocked` is the PROVIDER's (F6: one the user set up that cannot
   * run, see {@link unavailableReasonFor}) and shows beside the provider field.
   * The same "a disabled row is not a disabled selection" holds one level up:
   * the dialog OPENS on such a provider — the bound one, or the one a configure
   * form just saved — without anyone picking its disabled row.
   */
  const validation = useMemo(() => {
    const errors = { provider: '', model: '' };
    let blocked: string | null = null;
    let providerBlocked: string | null = null;

    if (usePredefinedModels) {
      if (!selectedPredefinedModel) {
        errors.model = 'Select a model';
      } else {
        // This branch swaps both selects for a flat radio list and reaches the
        // same `changeModel`, so it bypasses the option list's pre-flight
        // exactly the way the custom-model field below does. Guarding only that
        // one would leave the identical hole open on the sibling path. It has
        // no provider field to speak beside, so a provider that cannot run is
        // this list's refusal as well.
        blocked =
          unavailableReasonFor(selectedPredefinedModel.provider) ??
          blockedReasonFor(selectedPredefinedModel.provider);
      }
    } else {
      if (!provider) {
        errors.provider = 'Select a provider';
      } else {
        providerBlocked = unavailableReasonFor(provider);
      }

      if (!model) {
        errors.model = 'Select or type a model name';
      } else {
        // The custom-model field bypasses the option list entirely, so the same
        // rule has to be asked again here or "Enter a model not listed…" would be
        // the one way around the pre-flight.
        blocked = blockedReasonFor(provider);
      }
    }
    if (providerBlocked) errors.provider = providerBlocked;
    if (blocked) errors.model = blocked;

    return {
      errors,
      blocked,
      providerBlocked,
      isValid: !errors.provider && !errors.model,
    };
  }, [
    model,
    provider,
    usePredefinedModels,
    selectedPredefinedModel,
    blockedReasonFor,
    unavailableReasonFor,
  ]);

  // A refusal shows at once, because it is WHY the confirm is disabled; a
  // prompt to choose something waits for an attempt. One node, rendered under
  // whichever field is on screen, so the confirm can name it as its reason.
  const modelMessageId = useId();
  const modelMessage = validation.blocked ?? (attemptedSubmit ? validation.errors.model : '');
  const modelMessageNode = modelMessage ? (
    <div id={modelMessageId} className="mt-1 text-supporting text-text-danger">
      {modelMessage}
    </div>
  ) : null;
  // The provider field's twin: F6's refusal at once, "Select a provider" only
  // after an attempt. The confirm names every refusal in force as its reason.
  const providerMessageId = useId();
  // The fields' labels point at react-select's own inputs, so each select takes an input id.
  const fieldIdPrefix = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  const providerInputId = `${fieldIdPrefix}-provider`;
  const modelInputId = `${fieldIdPrefix}-model`;
  const customModelInputId = `${fieldIdPrefix}-custom-model`;
  const predefinedLabelId = `${fieldIdPrefix}-predefined-label`;
  // A portalled menu escapes the dialog body's clip (the body scrolls); see `ui/Select.tsx`.
  const menuPortalTarget = typeof document === 'undefined' ? undefined : document.body;
  const providerMessage =
    validation.providerBlocked ?? (attemptedSubmit ? validation.errors.provider : '');
  // W2-PRV-15's sentence, up front, and the confirm's reason while it holds.
  const crewFixedId = useId();
  const confirmDescribedBy =
    [
      crewFixed ? crewFixedId : null,
      validation.providerBlocked ? providerMessageId : null,
      validation.blocked ? modelMessageId : null,
    ]
      .filter(Boolean)
      .join(' ') || undefined;

  const handleClose = () => {
    onClose();
  };

  /**
   * The switch, as a state the dialog can render.
   *
   * ⚠ **A bind is not instant and can fail, and until this existed the dialog
   * admitted neither.** `changeModel` awaits two round trips to the daemon
   * (`/agent/update_provider`, then `/config/set_provider`); the button stayed
   * fully live throughout, and on failure `handleSubmit` returned without
   * closing the dialog and without writing anything into it — the sole report
   * was a toast in the far corner of the screen, which is off-screen for anyone
   * looking at the dialog they just clicked in. The bug this was reported as is
   * quotable: *"the Select Model button actually froze without telling me
   * why"*. It had not frozen. It had no way to speak.
   */
  const [switching, setSwitching] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  /**
   * P4's "Also make this my default for new chats", as an explicit and
   * unticked box. Only offered from a chat: with no chat there is nothing else
   * the switch could change. See `ChangeModelOptions`.
   */
  const [alsoForNewChats, setAlsoForNewChats] = useState(false);

  const handleSubmit = async () => {
    // The button below is already disabled on a browser surface; this is the
    // second half of the same guard, for a keyboard submit or a call site that
    // renders its own confirm.
    if (hostManaged) return;
    // W2-PRV-15: nothing here can change a Crew chat's model.
    if (crewFixed) return;
    // Re-entrancy: the button is disabled while a switch is in flight, but a
    // keyboard submit reaches here directly. Two binds racing would write two
    // different providers through `/config/set_provider` and leave whichever
    // landed second as the global default.
    if (switching) return;
    if (providerInputValue.trim()) {
      setSubmitError('Choose a provider from the filtered results before continuing.');
      return;
    }
    setAttemptedSubmit(true);
    setSubmitError(null);
    // The confirm is already disabled whenever this is false; this is the
    // post-click half of the same verdict, for a submit that reaches here some
    // other way (a keyboard submit, a caller that renders its own confirm).
    if (!validation.isValid) return;

    setSwitching(true);
    try {
      let modelObj: Model;

      if (usePredefinedModels && selectedPredefinedModel) {
        modelObj = selectedPredefinedModel;
      } else {
        const providerMetaData = await getProviderMetadata(provider || '', getProviders);
        const providerDisplayName = providerMetaData.display_name;
        modelObj = { name: model, provider: provider, subtext: providerDisplayName } as Model;
      }

      // W2-PRV-5: a signed-in agent chosen here before "Use <agent>" was ever
      // pressed gets that button's one write first, or the bind would name a
      // provider the daemon still reports as not set up.
      if (modelObj.provider && connectOnChoose.has(modelObj.provider)) {
        const kind = modelObj.provider;
        if (isCodingAgentProviderId(kind)) {
          await saveCodingAgentCommand(upsert, kind);
        }
      }
      // A refusal whose sentence is the whole answer (a Crew chat's fixed
      // model) comes back here instead of as a toast, and is shown as it is:
      // "then try again" can never work for it (W2-PRV-15).
      let refusal: string | null = null;
      const onRefusal = (sentence: string) => {
        refusal = sentence;
      };
      // W2-PRV-6: an unsent chat holds its pick until it starts. Only the box
      // makes it the model new chats start on as well. Not in a browser, where
      // the pick is the default the unsent chat starts on (SD-18).
      if (chatScope && !sessionId && onChooseForUnsentChat) {
        if (alsoForNewChats && !(await changeModel(null, modelObj, { onRefusal }))) {
          setSubmitError(
            refusal ??
              'The model for new chats was not changed. See the notification for what went wrong, then try again.'
          );
          return;
        }
        onChooseForUnsentChat(modelObj);
        onModelSelected?.(modelObj.name);
        onClose();
        return;
      }
      // SD-18: in a browser the chat is never named, so `changeModel` moves
      // only the default for new chats and never calls `/agent/update_provider`.
      const changed =
        chatScope && sessionId
          ? await changeModel(sessionId, modelObj, { alsoForNewChats, onRefusal })
          : await changeModel(null, modelObj, { onRefusal });
      if (!changed) {
        // Otherwise `changeModel` has already raised the toast that explains
        // *why* — a privacy barrier, a missing user proof, a provider failure.
        // This says the far plainer thing the toast cannot, in the place the
        // user is looking: the dialog is still open because nothing was
        // switched.
        setSubmitError(
          refusal ??
            'The model was not switched. See the notification for what went wrong, then try again.'
        );
        return;
      }

      if (onModelSelected) {
        onModelSelected(modelObj.name);
      }
      onClose();
    } catch (error) {
      // ⚠ This arm is why the dialog could hang silently. `handleSubmit` is
      // wired straight to `onClick`, so nothing holds the promise it returns: a
      // throw anywhere above became an *unhandled rejection*, the dialog
      // stayed open, and not one pixel changed. Anything that can throw here —
      // a provider-metadata fetch, an unreachable daemon — now lands in the
      // dialog instead of in the console.
      setSubmitError(errorMessage(error, `The model could not be switched: ${String(error)}`));
    } finally {
      setSwitching(false);
    }
  };

  useEffect(() => {
    if (loadedProvidersRef.current) return;
    loadedProvidersRef.current = true;

    // Load predefined models if enabled
    if (usePredefinedModels) {
      const models = getPredefinedModelsFromEnv();
      setPredefinedModels(models);

      // Initialize selected predefined model with current model
      (async () => {
        try {
          const [currentModelName, selectedProvider] = await Promise.all([
            initialModel || read('BIOROUTER_MODEL', false),
            initialProviderResolved || read('BIOROUTER_PROVIDER', false),
          ]);
          const matchingModel = models.find(
            (model) =>
              model.name === currentModelName &&
              (!selectedProvider || model.provider === selectedProvider)
          );
          setSelectedPredefinedModel(matchingModel ?? null);
        } catch (error) {
          console.error('Failed to get current model for selection:', error);
        }
      })();
    }

    // Load providers for manual model selection.
    //
    // getProviders(false) reuses the cached list when ConfigContext already
    // has it; getProviders(true) forces a refetch and then calls
    // setProvidersList, which mutates the ConfigContext state that the
    // useCallback closes over — that bumps the getProviders reference, which
    // re-fires THIS effect (getProviders is a dep), which calls
    // getProviders(true) again. The result is a render loop that re-fires
    // setModelOptions / setLoadingModels several times per second and makes
    // react-select flicker its ClearIndicator (the X) as it churns. The
    // cached list is fine here — the user can reopen the modal to pick up
    // newly-configured providers.
    (async () => {
      try {
        // Onboarding has just written a new API key, so the provider catalog
        // loaded at app startup is stale. Refresh it once before resolving the
        // detected provider; other model switches can keep using the cache.
        const providersResponse = await getProviders(Boolean(initialProvider));
        const activeProviders = providersResponse.filter((provider) => provider.is_configured);
        setActiveProviders(activeProviders);
        // Every usable provider, plus every provider the user set up that cannot
        // run right now (see `unavailableReasonFor`) — in the daemon's order,
        // which is stable (private first, then by name: `all_metadata_with_types`,
        // W2-PRV-13), so a disabled row sits where it always sat instead of
        // sinking to the bottom — then "Use other provider". A provider that is simply not set
        // up stays out, as before.
        const offered: ProviderOption[] = providersResponse
          .filter((provider) => provider.is_configured || provider.unavailable_reason)
          .map((row) => {
            const { metadata, name, is_configured, unavailable_reason } = row;
            const decisionTier = isDecisionProvider(name)
              ? readResolvedProviderTier(row)
              : undefined;
            return {
              value: name,
              label: metadata.display_name,
              unavailableReason: is_configured ? undefined : (unavailable_reason ?? undefined),
              ...(isDecisionProvider(name)
                ? {
                    decision: { tier: decisionTier },
                    detail: decisionProviderDetail(decisionTier),
                  }
                : {}),
            };
          });
        // D6's consequence: the provider this dialog OPENED on is always offered,
        // even when the catalog would not list it. See `PROVIDER_NOT_SET_UP`.
        if (initialProvider && !offered.some((option) => option.value === initialProvider)) {
          offered.unshift({
            value: initialProvider,
            label:
              providersResponse.find((row) => row.name === initialProvider)?.metadata
                .display_name ?? initialProvider,
            unavailableReason: PROVIDER_NOT_SET_UP,
          });
        }
        setProviderOptions([
          ...offered,
          {
            value: 'configure_providers',
            label: 'Use other provider',
          },
        ]);

        // W2-PRV-5. After the list is on screen, not before it: learning which
        // agents are signed in may spawn their CLIs (once per renderer; see
        // `codingAgentStatusOnce`), and nothing else here should wait for it.
        const unconnected = providersResponse.filter(
          (row) =>
            isCodingAgentProviderId(row.name) && !row.is_configured && !row.unavailable_reason
        );
        // Choosing one writes its command key, a destination key a browser may
        // write only once the daemon admits its page (SD-18).
        if (unconnected.length > 0 && !providersAreHostManaged()) {
          void (async () => {
            try {
              const status = await codingAgentStatusOnce();
              const ready = unconnected.filter((row) =>
                status.agents.some(
                  (agent) =>
                    agent.providerId === row.name && agent.auth.state === 'signed_in_subscription'
                )
              );
              if (ready.length === 0) return;
              setActiveProviders((current) => [
                ...current,
                ...ready.filter((row) => !current.some((known) => known.name === row.name)),
              ]);
              setConnectOnChoose(new Set(ready.map((row) => row.name)));
              setProviderOptions((current) => {
                const readyOption = (name: string) => {
                  const found = ready.find((row) => row.name === name);
                  return found ? { value: found.name, label: found.metadata.display_name } : null;
                };
                // A row already there is the one the dialog opened on, marked
                // "not set up" (`PROVIDER_NOT_SET_UP`); it is set up enough now.
                const rest = current
                  .filter((option) => option.value !== 'configure_providers')
                  .map((option) => readyOption(option.value) ?? option);
                const add = ready
                  .filter((row) => !current.some((option) => option.value === row.name))
                  .map((row) => ({ value: row.name, label: row.metadata.display_name }));
                const other = current.filter((option) => option.value === 'configure_providers');
                return [...rest, ...add, ...other];
              });
            } catch (error: unknown) {
              // The list without them is what it always was.
              console.error('Failed to read coding-agent status:', error);
            }
          })();
        }
      } catch (error: unknown) {
        console.error('Failed to query providers:', error);
      }
    })();
  }, [
    getProviders,
    initialModel,
    initialProvider,
    initialProviderResolved,
    usePredefinedModels,
    read,
  ]);

  const selectedProvider = activeProviders.find((p) => p.name === provider);
  const canRefresh = selectedProvider && usesCodingAgentCatalog(selectedProvider);
  const hasStaticOptions = !!(provider && !canRefresh && modelOptionsByProvider[provider]);
  const loadModels = useCallback(
    async (refresh = false) => {
      if (!selectedProvider) return;
      modelRequest.current?.abort();
      const request = new AbortController();
      modelRequest.current = request;
      const { signal } = request;
      setLoadingModels(!refresh);
      setRefreshingModels(refresh);
      let pending = false;

      try {
        for await (const [result] of providerModelUpdates(
          [selectedProvider],
          getProviderModels,
          signal,
          refresh
        )) {
          if (signal.aborted) return;
          if (refresh && !result.catalog) {
            setCatalogNoteByProvider((current) => ({
              ...current,
              [selectedProvider.name]: switchModelCopy.refreshFailed,
            }));
            return;
          }
          const modelList = result.error
            ? selectedProvider.metadata.known_models?.map(({ name }) => name) || []
            : result.models || [];

          if (result.error) {
            console.error('Provider model fetch errors:', [result.error]);
          }

          let llamaCatalog = new Map<string, LlamaCppModel>();
          let llamaSystem: LlamaCppSystemInfo | null = null;
          if (selectedProvider.name === 'llamacpp') {
            try {
              const status = await llamacppStatus({ throwOnError: true });
              llamaCatalog = new Map(
                (status.data?.catalog || []).map((entry) => [entry.name, entry])
              );
              llamaSystem = status.data?.system ?? null;
            } catch (error) {
              console.error('Failed to query Llama Server catalog:', error);
            }
          }

          if (signal.aborted) return;
          const agentName = selectedProvider.metadata.display_name || selectedProvider.name;
          const options: ModelOption[] = modelList.map((m, index) =>
            selectedProvider.name === 'llamacpp'
              ? llamaModelOption(m, llamaCatalog, llamaSystem, selectedProvider)
              : isDecisionProvider(selectedProvider.name)
                ? {
                    value: m,
                    label: m,
                    provider: selectedProvider.name,
                    providerType: selectedProvider.provider_type,
                    detail: switchModelCopy.decisionModel,
                  }
                : chatModelOption(
                    m,
                    selectedProvider,
                    catalogRowDetail(result.catalog, m, index, agentName)
                  )
          );
          const catalogNote = result.catalog
            ? codingAgentCatalogNote(agentName, result.catalog, modelDisplayName)
            : null;
          setCatalogNoteByProvider((current) => ({
            ...current,
            [selectedProvider.name]: catalogNote,
          }));

          if (selectedProvider.metadata.allows_unlisted_models) {
            options.push({
              value: 'custom',
              label: 'Enter a model not listed…',
              provider: selectedProvider.name,
              providerType: selectedProvider.provider_type,
            });
          }

          setModelOptionsByProvider((current) => ({
            ...current,
            [selectedProvider.name]: options,
          }));
          setLoadingModels(false);
          pending = !!result.catalog?.refreshing;
          setRefreshingModels(pending);
        }
        if (pending && !signal.aborted) {
          setCatalogNoteByProvider((current) => ({
            ...current,
            [selectedProvider.name]: switchModelCopy.refreshFailed,
          }));
        }
      } catch (error) {
        if (!signal.aborted) console.error('Failed to query provider models:', error);
      } finally {
        if (!signal.aborted) {
          setLoadingModels(false);
          setRefreshingModels(false);
        }
      }
    },
    [selectedProvider, getProviderModels]
  );

  useEffect(() => {
    if (usePredefinedModels || !selectedProvider || hasStaticOptions) {
      setLoadingModels(false);
      setRefreshingModels(false);
      return;
    }
    void loadModels();
    return () => modelRequest.current?.abort();
  }, [loadModels, selectedProvider, hasStaticOptions, usePredefinedModels]);

  // Memoize so passing the same selection through to react-select doesn't
  // create a new array reference on every render — fresh references make
  // react-select treat its options list as "changed" and re-render the
  // ClearIndicator (the X button), which the user sees as a flicker while
  // interacting with the model dropdown.
  const filteredModelOptions = useMemo(() => {
    if (!provider) return [];

    const providerOptions = modelOptionsByProvider[provider] ?? [];
    const providerGroups = providerOptions.length > 0 ? [{ options: providerOptions }] : [];
    const trimmedInput = modelInputValue.trim();
    if (!trimmedInput) return providerGroups;

    const loweredInput = trimmedInput.toLowerCase();
    const matchingOptions = providerGroups
      .map((group) => ({
        options: group.options.filter(
          (option) =>
            modelOptionSearchText(option).includes(loweredInput) && option.value !== 'custom'
        ),
      }))
      .filter((group) => group.options.length > 0);

    if (matchingOptions.length > 0) return matchingOptions;

    const allowsCustomModel = providerGroups.some((group) =>
      group.options.some((option) => option.value === 'custom')
    );
    if (!allowsCustomModel) return [];

    return [
      {
        options: [
          {
            value: trimmedInput,
            label: `Use: "${trimmedInput}"`,
            provider,
          },
        ],
      },
    ];
  }, [provider, modelOptionsByProvider, modelInputValue]);

  // Same reason — a stable value object keeps the ClearIndicator stable.
  const modelSelectValue = useMemo(() => {
    if (!model) return null;

    const selectedOption = provider
      ? modelOptionsByProvider[provider]?.find((option) => option.value === model)
      : null;
    if (selectedOption) return selectedOption;
    return { value: model, label: modelDisplayName(model), provider: provider || '' };
  }, [model, modelOptionsByProvider, provider]);
  const providerSelectValue = useMemo(
    () => providerOptions.find((option) => option.value === provider) || null,
    [providerOptions, provider]
  );
  // The same rows, decision models under their own heading (`groupProviderOptions`).
  const providerMenuOptions = useMemo(
    () => groupProviderOptions(providerOptions),
    [providerOptions]
  );

  useEffect(() => {
    // Don't auto-select if user explicitly cleared the model
    if (
      !provider ||
      loadingModels ||
      refreshingModels ||
      model ||
      isCustomModel ||
      userClearedModel
    )
      return;

    const providerModels = modelOptionsByProvider[provider] ?? [];

    if (providerModels.length > 0) {
      const firstModel = findFirstAvailableModel(providerModels);
      if (firstModel) {
        setModel(firstModel);
      }
    }
  }, [
    provider,
    modelOptionsByProvider,
    loadingModels,
    refreshingModels,
    model,
    isCustomModel,
    userClearedModel,
  ]);

  // Handle model selection change
  const handleModelChange = (newValue: unknown) => {
    const selectedOption = newValue as { value: string; label: string; provider: string } | null;
    if (selectedOption?.value === 'custom') {
      setIsCustomModel(true);
      setModel('');
      setProvider(selectedOption.provider);
      setUserClearedModel(false);
      setModelInputValue('');
    } else if (selectedOption === null) {
      // User cleared the selection
      setIsCustomModel(false);
      setModel('');
      setUserClearedModel(true);
      setModelInputValue('');
    } else {
      setIsCustomModel(false);
      setModel(selectedOption?.value || '');
      setProvider(selectedOption?.provider || '');
      setUserClearedModel(false);
      setModelInputValue('');
    }
  };

  const handleInputChange = (inputValue: string, actionMeta?: { action?: string }): string => {
    if (!provider) return inputValue;

    if (!actionMeta || actionMeta.action === 'input-change') {
      setModelInputValue(inputValue);
    } else if (actionMeta.action === 'menu-close') {
      setModelInputValue('');
    }

    return inputValue;
  };

  return (
    <ModalShell
      data-setting-id="elsewhere.default_model"
      open
      onOpenChange={handleClose}
      size="md"
      // A form: Escape and the × leave, a click on the scrim does not (it would drop a half-made
      // choice), and the models menus below are portalled out of the dialog's clip.
      purpose="form"
      scrollBody
      title={titleOverride || switchModelCopy.title}
      subtitle={
        hostManaged
          ? HOST_MANAGED_MODEL_TITLE
          : chatScope
            ? SWITCH_SCOPE_THIS_CHAT
            : SWITCH_SCOPE_NEW_CHATS
      }
      footer={
        <>
          <a
            href={QUICKSTART_GUIDE_URL}
            target="_blank"
            rel="noopener noreferrer"
            className="mr-auto inline-flex items-center gap-1 text-secondary text-text-muted hover:text-text-default"
          >
            <ExternalLink size={14} />
            {switchModelCopy.quickStart}
          </a>
          <Button variant="secondary" onClick={handleClose} type="button">
            {switchModelCopy.cancel}
          </Button>
          <Button
            onClick={handleSubmit}
            disabled={
              !validation.isValid ||
              hostManaged ||
              crewFixed ||
              switching ||
              providerInputValue.trim().length > 0
            }
            // A barred selection's refusal, beside the field, is this
            // button's reason for being disabled — so it is also its
            // description, not merely a sentence that happens to be nearby.
            // The provider's (F6) and the model's, when both are in force.
            aria-describedby={confirmDescribedBy}
          >
            {switching ? switchModelCopy.switching : switchModelCopy.select}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4 py-3">
        {/*
          Above the controls, not below them: the reason a picker is inert has
          to be readable before the user tries it, which is the whole of SD-1's
          consequence clause. Renders nothing on the desktop.
        */}
        <HostManagedModelNote />

        {crewFixed && (
          <Note tone="neutral" role="status" id={crewFixedId} testId="switch-model-crew-fixed">
            {CREW_MODEL_FIXED_TEXT}
          </Note>
        )}

        {usePredefinedModels ? (
          <div className="br-model-field">
            <span id={predefinedLabelId} className="text-label text-text-default">
              {switchModelCopy.model}
            </span>
            <div
              role="radiogroup"
              aria-labelledby={predefinedLabelId}
              className="br-model-radio-list"
            >
              {predefinedModels.map((model) => {
                // The predefined branch swaps both selects for this flat list, so it bypasses
                // `isDisabled` on them entirely: the same hole `validation` documents for the
                // tier pre-flight, and it has to be closed here for the same reason.
                const choiceId = model.id ?? `${model.provider}/${model.name}`;
                const radioId = `${fieldIdPrefix}-predefined-${choiceId}`;
                const recommended = model.alias?.toLowerCase().includes('recommended');
                // The name every surface shows (T1 F2), with the id it stands for under it, as
                // the provider's model list draws its rows (`chatModelOption`).
                const shownName = model.alias || modelDisplayName(model.name);
                return (
                  <CustomRadio
                    key={choiceId}
                    id={radioId}
                    name={`${fieldIdPrefix}-predefined`}
                    value={model.name}
                    checked={selectedPredefinedModel === model}
                    disabled={hostManaged || crewFixed}
                    onChange={() => setSelectedPredefinedModel(model)}
                    label={
                      <>
                        {shownName}
                        {recommended ? (
                          <span className="ml-2 text-chip text-text-muted">
                            {switchModelCopy.recommended}
                          </span>
                        ) : null}
                      </>
                    }
                    secondaryLabel={
                      shownName !== model.name || model.subtext ? (
                        <>
                          {shownName !== model.name && (
                            <span
                              data-testid="predefined-model-id"
                              className="block font-mono text-code [overflow-wrap:anywhere]"
                            >
                              {model.name}
                            </span>
                          )}
                          {model.subtext && <span className="line-clamp-2">{model.subtext}</span>}
                        </>
                      ) : null
                    }
                    rightContent={model.provider ? model.provider : null}
                  />
                );
              })}
            </div>

            {modelMessageNode}
            {browserPublicDefaultHidesPrivate && (
              <p
                data-testid="switch-model-browser-hides-private"
                className="text-supporting text-text-muted [overflow-wrap:anywhere]"
              >
                {BROWSER_PUBLIC_DEFAULT_HIDES_PRIVATE}
              </p>
            )}
            {becomesPrivate && <BecomesPrivateLine tip={becomesPrivateTip} />}
          </div>
        ) : (
          /* Manual Provider/Model Selection */
          <>
            <div className="br-model-field">
              <label htmlFor={providerInputId} className="text-label text-text-default">
                {switchModelCopy.provider}
              </label>
              <Select
                inputId={providerInputId}
                options={providerMenuOptions}
                value={providerSelectValue}
                inputValue={providerInputValue}
                onInputChange={(inputValue: string, actionMeta?: { action?: string }) => {
                  if (!actionMeta || actionMeta.action === 'input-change') {
                    setProviderInputValue(inputValue);
                  } else if (actionMeta.action === 'menu-close') {
                    setProviderInputValue('');
                  }
                  return inputValue;
                }}
                onChange={(newValue: unknown) => {
                  const option = newValue as { value: string; label: string } | null;
                  setProviderInputValue('');
                  if (option?.value === 'configure_providers') {
                    // W2-PRV-5: the catalog is a detour, not a destination.
                    // It carries where it was opened from (and, from a chat,
                    // that chat and its tier), so a provider set up there
                    // comes back here and its model is chosen for this chat.
                    // It used to land on Settings' Models tab with no way back,
                    // and set the model every new chat starts on.
                    setView(
                      'ConfigureProviders',
                      configureProvidersReturn(
                        sessionId,
                        chatTier,
                        chatScope && onChooseForUnsentChat ? unsentChatTabId : undefined
                      )
                    );
                    onClose(); // Close the current modal
                  } else {
                    // Do not auto-select a previous visit's first row before the new read starts.
                    if (option?.value !== provider) setLoadingModels(!!option);
                    setProvider(option?.value || null);
                    setModel('');
                    setIsCustomModel(false);
                    setUserClearedModel(false);
                    setModelInputValue('');
                  }
                }}
                placeholder={switchModelCopy.providerPlaceholder}
                isClearable
                isDisabled={hostManaged || crewFixed}
                menuPlacement="auto"
                menuPortalTarget={menuPortalTarget}
                // The private-chat pre-flight's shape, one level up: the row is
                // react-select's own `aria-disabled` option, with the reason in
                // its detail line — see `unavailableReasonFor`.
                formatOptionLabel={(rawOption: unknown, meta) =>
                  renderProviderOptionLabel(
                    rawOption,
                    meta,
                    unavailableReasonFor((rawOption as ProviderOption).value)
                  )
                }
                isOptionDisabled={(rawOption: unknown) =>
                  unavailableReasonFor((rawOption as ProviderOption).value) !== null
                }
              />
              {/* Shown before any attempt when the dialog opened ON an
                    unavailable provider: the reason the button below is inert
                    has to be readable before the user tries it. */}
              {providerMessage && (
                <div
                  id={providerMessageId}
                  data-testid="switch-model-provider-error"
                  className="text-supporting text-text-danger"
                >
                  {providerMessage}
                </div>
              )}
              {/*
                  Issue #56, DR-26. Whose agreements cover the models under this
                  provider, stated before the user picks one. Nothing renders for
                  a public provider — it has no affiliation — so this row appears
                  exactly when there is something to say. The sentence beside
                  the badge is the one its InfoTip would say, so the badge
                  draws none here (`describedOnScreen`): say it once.
                */}
              {selectedDecisionPlace && (
                <p
                  data-testid="switch-model-decision-place"
                  className="text-supporting text-text-muted [overflow-wrap:anywhere]"
                >
                  {`${switchModelCopy.decisionRunsOn(selectedDecisionPlace)}.`}
                </p>
              )}
              {selectedAffiliationWords && (
                <div data-testid="switch-model-affiliation" className="flex items-start gap-2">
                  <AffiliationBadge
                    affiliation={selectedAffiliation}
                    describedOnScreen
                    className="mt-0.5"
                  />
                  {/* One line at rest; the rest of the disclosure is the InfoTip beside it
                      (owner rule, Phase C ruling F-13). */}
                  <p className="min-w-0 flex-1 text-supporting text-text-muted [overflow-wrap:anywhere]">
                    {selectedAffiliationWords.title}{' '}
                    <InfoTip
                      label={selectedAffiliationWords.label}
                      help={selectedAffiliationWords.detail}
                    />
                  </p>
                </div>
              )}
              {browserPublicDefaultHidesPrivate && (
                <p
                  data-testid="switch-model-browser-hides-private"
                  className="text-supporting text-text-muted [overflow-wrap:anywhere]"
                >
                  {BROWSER_PUBLIC_DEFAULT_HIDES_PRIVATE}
                </p>
              )}
              {becomesPrivate && <BecomesPrivateLine tip={becomesPrivateTip} />}
            </div>

            {provider && (
              <>
                {!isCustomModel ? (
                  <div className="br-model-field">
                    <div className={canRefresh ? 'br-model-form-head' : undefined}>
                      <label htmlFor={modelInputId} className="text-label text-text-default">
                        {switchModelCopy.model}
                      </label>
                      {canRefresh && !hostManaged && !crewFixed && (
                        <Tooltip>
                          <TooltipTrigger asChild>
                            <Button
                              type="button"
                              variant="ghost"
                              size="sm"
                              className="ml-auto"
                              aria-label={switchModelCopy.refreshModels}
                              aria-busy={refreshingModels}
                              disabled={loadingModels || refreshingModels || switching}
                              onClick={() => void loadModels(true)}
                            >
                              {refreshingModels ? <Spinner /> : <RefreshCw />}
                            </Button>
                          </TooltipTrigger>
                          <TooltipContent>{switchModelCopy.refreshModels}</TooltipContent>
                        </Tooltip>
                      )}
                    </div>
                    <Select
                      inputId={modelInputId}
                      options={loadingModels ? [] : filteredModelOptions}
                      onChange={handleModelChange}
                      onInputChange={handleInputChange}
                      inputValue={modelInputValue}
                      value={modelSelectValue}
                      formatOptionLabel={(rawOption: unknown, meta) =>
                        renderModelOptionLabel(
                          rawOption,
                          meta,
                          blockedReasonFor((rawOption as ModelOption).provider)
                        )
                      }
                      isOptionDisabled={(rawOption: unknown) =>
                        blockedReasonFor((rawOption as ModelOption).provider) !== null
                      }
                      placeholder={
                        loadingModels
                          ? switchModelCopy.loadingModels
                          : switchModelCopy.modelPlaceholder
                      }
                      isClearable
                      menuPlacement="auto"
                      menuPortalTarget={menuPortalTarget}
                      isDisabled={
                        loadingModels ||
                        hostManaged ||
                        crewFixed ||
                        validation.providerBlocked !== null
                      }
                    />

                    {modelMessageNode}
                    {!loadingModels && catalogNoteByProvider[provider] && (
                      <p
                        data-testid="switch-model-catalog-note"
                        className="mt-1 text-supporting text-text-muted [overflow-wrap:anywhere]"
                      >
                        {catalogNoteByProvider[provider]}
                      </p>
                    )}
                  </div>
                ) : (
                  <div className="br-model-field">
                    <div className="br-model-form-head">
                      <label htmlFor={customModelInputId} className="text-label text-text-default">
                        {switchModelCopy.customModelName}
                      </label>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className="ml-auto"
                        onClick={() => setIsCustomModel(false)}
                      >
                        {switchModelCopy.backToList}
                      </Button>
                    </div>
                    <Input
                      machine
                      id={customModelInputId}
                      placeholder={switchModelCopy.customPlaceholder}
                      onChange={(event) => setModel(event.target.value)}
                      value={model}
                      disabled={hostManaged || crewFixed}
                    />
                    {modelMessageNode}
                  </div>
                )}
                {/* Local decision models, with none installed on this computer: the
                    install is offered beside the list, never started for the person.
                    `quiet` says nothing while one is installed or none can be. */}
                {INSTALLABLE_DECISION_PROVIDERS.includes(provider) && !isCustomModel && (
                  <DecisionModelInstall
                    quiet
                    reason={chatTier === 'private' ? 'private' : null}
                    // Read the local decision models again, with the one just installed.
                    onInstalled={() =>
                      setModelOptionsByProvider(
                        ({
                          [OLLAMA_DECISION_PROVIDER]: _ollama,
                          [LLAMACPP_DECISION_PROVIDER]: _llamaServer,
                          ...rest
                        }) => rest
                      )
                    }
                  />
                )}
              </>
            )}
          </>
        )}

        {/*
          P4's opt-in, directly above the confirm it modifies. Unticked by
          default: a switch made in a chat is a statement about that chat, and a
          public model chosen for one scratch chat must not become what every
          new chat — in every window — silently starts on.

          ⚠ The `label` WRAPS the box, as `SessionListView`'s does. `Checkbox`
          draws a square beside an `sr-only` input, so with a sibling label
          (`htmlFor`) only the text toggled it and clicking the square itself did
          nothing — found in the running app, which is where it showed. The InfoTip
          is the label's SIBLING, never inside it: a click on its glyph would toggle the box.
        */}
        {chatScope && !hostManaged && !crewFixed && (
          <div className="br-model-check-row" data-testid="switch-model-also-new-chats">
            <label className="flex cursor-pointer items-center gap-2">
              <Checkbox
                id="switch-model-also-new-chats"
                checked={alsoForNewChats}
                onChange={(event) => setAlsoForNewChats(event.target.checked)}
                disabled={switching}
              />
              <span className="text-label text-text-default">{ALSO_FOR_NEW_CHATS_LABEL}</span>
            </label>
            <InfoTip label={ALSO_FOR_NEW_CHATS_LABEL} help={ALSO_FOR_NEW_CHATS_HINT} />
          </div>
        )}

        {/*
          SD-18. The chat's half of the choice, drawn and unavailable, with its
          reason as the one line under it: a person who opened this from a chat
          sees that the chat stays as it is before they pick, never a refusal
          after. The default for new chats is what the confirm changes.
        */}
        {browserKeepsChatModel && (
          <div data-testid="switch-model-browser-chat-scope" className="flex flex-col gap-1">
            <div className="br-model-check-row">
              <label className="flex items-center gap-2">
                <Checkbox
                  id="switch-model-use-for-this-chat"
                  checked={false}
                  disabled
                  aria-describedby={browserKeepsChatModelId}
                  onChange={() => undefined}
                />
                <span className="text-label text-text-muted">{USE_FOR_THIS_CHAT_LABEL}</span>
              </label>
            </div>
            <p id={browserKeepsChatModelId} className="text-supporting text-text-muted">
              {BROWSER_KEEPS_CHAT_MODEL}
            </p>
          </div>
        )}

        {submitError && (
          <Note tone="danger" role="alert" testId="switch-model-submit-error">
            {submitError}
          </Note>
        )}
      </div>
    </ModalShell>
  );
};
