import React, {
  createContext,
  useContext,
  useState,
  useEffect,
  useMemo,
  useCallback,
  useRef,
} from 'react';
import { toastError, toastSuccess } from '../toasts';
import Model, {
  getProviderMetadata,
  modelSupportedInputMimeTypes,
  modelSupportsVision,
} from './settings/models/modelInterface';
import {
  ProviderMetadata,
  setConfigProvider,
  updateAgentProvider,
  llamacppStatus,
  llamacppWarmup,
  type LlamaCppModel,
  type LlamaCppStatusResponse,
  type PrivacyBarrierBody,
} from '../api';
import { useConfig } from './ConfigContext';
import {
  forgetHostConfiguredProvider,
  isUserActionRefusal,
  userActionHeaders,
} from '../utils/userAction';
import { isBrowserSurface } from '../utils/surface';
import { showCrossAffiliationNotice } from '../utils/crossAffiliationNotice';
import {
  getModelDisplayName,
  getProviderDisplayName,
} from './settings/models/predefinedModelsUtils';
import { ModalShell } from './ModalShell';
import { Button } from './ui/button';
import { Disclosure } from './ui/disclosure';
import { InfoTip } from './ui/info-tip';
import { Note } from './ui/note';
import { Spinner } from './ui/spinner';
import { notifySessionToolsChanged } from '../utils/sessionToolEvents';
import {
  announceAppModelSelection,
  announceSessionBinding,
  subscribeAppModelSelectionChanges,
} from '../utils/sessionBindingSync';
import {
  acceleratorMemoryExplanation,
  acceleratorMemoryLabel,
  detectedMemoryText,
  fitVerdict,
  fitWarning,
  llamaMemoryWarning,
  windowsVramNote,
} from './settings/models/localModelMemory';
import { localModelsCopy } from './settings/models/copy';
import { llamaCopy, splitMemoryWarning } from './onboarding/copy';
import { homeFolder, tildePath } from '../utils/folderPath';
import { modelDisplayName, rememberProviderNames } from './bottom_menu/modelLabel';

// titles
export const UNKNOWN_PROVIDER_TITLE = 'Provider name lookup';

// errors
export const UNKNOWN_PROVIDER_MSG = 'Unknown provider in config. Check your config.yaml.';

// success
const CHANGE_MODEL_TOAST_TITLE = 'Model changed';

/**
 * What the success toast says a switch changed.
 *
 * It used to say "Switched models — using X from Y" whatever had moved, which
 * was how a switch made in one chat could quietly become the model every new
 * chat started on. A switch now lands in one of three places (see
 * `ChangeModelOptions`), and the toast names the one it landed in.
 *
 * `source` is the provider as a person reads it ("Codex", never the key
 * `codex`); `null` names the model alone.
 */
export function switchedModelMessage(
  label: string,
  source: string | null,
  scope: { chat: boolean; newChats: boolean }
): string {
  const using = source ? `${label} from ${source}` : label;
  if (scope.chat && scope.newChats) {
    return `This chat, and new chats in every window, now use ${using}.`;
  }
  if (scope.chat) {
    return `This chat now uses ${using}. Other chats, and new ones, are unchanged.`;
  }
  return `New chats in every window now start on ${using}. Existing chats keep their own model.`;
}

/**
 * Issue #56 DR-16. The one refusal in this feature addressed to the USER rather
 * than to the model, and one the user should ordinarily never see: the model
 * picker carries the proof, so this appears only on a backend the app did not
 * start and which was therefore handed no user-action key (open question 23).
 *
 * It names that cause instead of accusing the person at the keyboard of being a
 * model, and it says what still works — because most of the app does.
 */
export const NO_USER_PROOF_TOAST_TITLE = "Can't switch this chat to a private model";
export const NO_USER_PROOF_TOAST_MSG =
  'This chat is connected to a backend started outside the Biorouter app, which has no way to ' +
  'confirm a request came from you. Chats already on a private model keep working, and ' +
  'switching to a public model still works. To use a private model, open this chat in the ' +
  'Biorouter app.';

/**
 * Whether `currentModel`/`currentProvider` mean anything yet.
 *
 * Both start out `null`, and until the config has been read that `null` says
 * "not known", not "nothing configured". Consumers that draw a conclusion from
 * a null pair — telling the user no model is configured, sending them to
 * Settings, disabling an action — must wait for `ready`, or they will say it
 * about a perfectly valid configuration that is simply still loading.
 */
export type ModelConfigStatus = 'loading' | 'ready';

/**
 * The app-wide selection — `BIOROUTER_PROVIDER` / `BIOROUTER_MODEL` — as the
 * daemon holds it. This is exactly what `/agent/start` binds a new chat to
 * (`configured_new_session_provider`), and nothing else about it is implied: an
 * existing chat runs on its own session row. `null` is "not set".
 */
export interface AppModelSelection {
  provider: string | null;
  model: string | null;
}

/**
 * Where a model switch lands.
 *
 * ⚠ **A switch made from inside a chat changes THAT CHAT, and nothing else,
 * unless the user says otherwise.** Until 2026-09-11 it also rewrote the
 * app-wide default, silently: provider QA F bound Claude Code in one chat for
 * one check, and the next chat it opened came up public. That is the coupling
 * `docs/security/privacy-tiers.md` §14.3 P4 asked to be undone — "pick Versa
 * once in a scratch chat privatises not one session but every session created
 * afterwards", and the mirror image makes every new chat public. The coupling is
 * now the explicit opt-in below, offered in the dialog where the choice is made.
 *
 * A switch with no chat (Home's composer, Settings → Models, onboarding) has
 * only one thing it can change — the model new chats start on — so it always
 * does, and its dialog says so. A chat not yet sent is a chat: its pick is held
 * and applied to it when it starts (`settings/models/pendingChatModel.ts`,
 * W2-PRV-6), so it no longer takes this path.
 */
export interface ChangeModelOptions {
  /** Also make this the model every new chat starts on, in every window. */
  alsoForNewChats?: boolean;
  /**
   * Where a refusal the person cannot retry their way past is shown. Given, the
   * caller shows the sentence in place (the Switch models dialog, which the
   * person is looking at) and no toast is raised; omitted, it is a toast.
   *
   * Only a refusal whose sentence IS the answer comes here: today a Crew chat's
   * fixed model (`crew_model_fixed`, W2-PRV-15). Every other failure keeps its
   * toast, so "switch failed" never goes unreported.
   */
  onRefusal?: (sentence: string) => void;
  /**
   * No success toast. For a switch the person did not make at that moment: an
   * unsent chat's held model, applied when its first message starts it
   * (W2-PRV-6), where the chip already names the model.
   */
  quiet?: boolean;
}

/**
 * A Crew chat keeps the model its access was granted on, and the daemon refuses
 * any other with 409 `crew_model_fixed` and this sentence
 * (`biorouter::crew::refusal::MODEL_FIXED_TEXT`, pinned to it by
 * `SwitchModelModal.crew.test.tsx`). It is also what Switch models says up front
 * for such a chat, so the refusal is rarely reached.
 */
export const CREW_MODEL_FIXED_TEXT =
  "This chat's model is fixed by its Crew access. Start a new chat to use another model.";
export const CREW_MODEL_FIXED_TOAST_TITLE = "This chat's model can't change";

/**
 * W2-PRV-15. The daemon's `crew_model_fixed` refusal, as its sentence, or `null`.
 * The generated client throws the parsed `{code, error}` body under
 * `throwOnError`, as it does for the privacy barrier.
 */
export const crewModelFixedRefusalOf = (error: unknown): string | null => {
  if (!error || typeof error !== 'object') return null;
  const body = error as { code?: unknown; error?: unknown };
  if (body.code !== 'crew_model_fixed') return null;
  return typeof body.error === 'string' && body.error.trim() ? body.error : CREW_MODEL_FIXED_TEXT;
};

interface ModelAndProviderContextType {
  currentModel: string | null;
  currentProvider: string | null;
  modelConfigStatus: ModelConfigStatus;
  currentModelSupportsVision: boolean;
  currentModelSupportedInputMimeTypes: string[] | null;
  changeModel: (
    sessionId: string | null,
    model: Model,
    options?: ChangeModelOptions
  ) => Promise<boolean>;
  getCurrentModelAndProvider: () => Promise<{ model: string; provider: string }>;
  getFallbackModelAndProvider: () => Promise<{ model: string; provider: string }>;
  getCurrentModelAndProviderForDisplay: () => Promise<{ model: string; provider: string }>;
  getCurrentModelDisplayName: () => Promise<string>;
  getCurrentProviderDisplayName: () => Promise<string>; // Gets provider display name from subtext
  /**
   * W2-5. The name Llama Server's catalog gives a local model, the one the model
   * picker lists it under ("Qwen3.8 27B" for `qwen3.8-27b`), or `null` when the
   * model is not a Llama Server catalog model, the catalog has not been read yet,
   * or the catalog's name is the id itself. Synchronous: it answers from what
   * {@link loadLocalModelNames} last read.
   */
  localModelDisplayName: (
    provider: string | null | undefined,
    model: string | null | undefined
  ) => string | null;
  /**
   * Read Llama Server's catalog names once, for a surface about to name a local
   * model the app-wide selection does not (a chat bound to one). The selection's
   * own local model, and every warm-up, read it already.
   */
  loadLocalModelNames: () => Promise<void>;
  refreshCurrentModelAndProvider: () => Promise<void>;
  /**
   * F3. Re-read the app-wide selection from the daemon and state it, now.
   *
   * Resolves with what was read, or `null` when the daemon could not answer —
   * in which case nothing on screen changed, because a failed read is not
   * evidence that nothing is configured. A pure read: unlike the mount-time
   * {@link refreshCurrentModelAndProvider}, it never seeds the bundled default,
   * so neither a window gaining focus nor another window's announcement can
   * write config.
   */
  syncAppModelSelection: () => Promise<AppModelSelection | null>;
}

interface ModelAndProviderProviderProps {
  children: React.ReactNode;
}

type LlamaWarmupDialogState = {
  model: Model;
  entry?: LlamaCppModel;
  status: LlamaCppStatusResponse;
  isWarming: boolean;
  detail?: string;
  resolve: (ok: boolean) => void;
};

const LOCAL_PROVIDER = 'llamacpp';
const WARMUP_POLL_INTERVAL_MS = 1500;

/** Llama Server's catalog, as `name` → `display_name`. */
type LocalModelNames = ReadonlyMap<string, string>;

const localModelNamesOf = (catalog: readonly LlamaCppModel[] | undefined): LocalModelNames =>
  new Map(
    (catalog ?? [])
      .filter((entry) => entry.name && entry.display_name)
      .map((entry) => [entry.name, entry.display_name])
  );

/**
 * W2-5. The local copy is already on this computer, so the warm-up only loads
 * the model: the dialog then neither talks about a download nor lists the
 * fallback and Ollama store details that only matter for one.
 */
const isDownloaded = (model: LlamaCppModel | undefined) => model?.download_status === 'downloaded';

/** The warm-up dialog's one line under its title (owner, 2026-11-13: one line up front). */
export const warmupDialogSubtitle = (modelName: string): string =>
  `${modelName} runs on this computer.`;

/**
 * Why first use is slow, the title's InfoTip. A download is named only while one may still happen
 * (W2-5): a model already on this computer only loads.
 */
export const warmupFirstUseHelp = (downloaded: boolean): string =>
  downloaded
    ? 'First use can take a while because the model may need to load and produce a test response.'
    : 'First use can take a while because the model may need to load, download, and produce a test response.';

const formatContext = (tokens: number | undefined) =>
  typeof tokens === 'number' && tokens > 0 ? tokens.toLocaleString() : 'unknown';

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * Issue #56 Gate A. The 409 body, if this is one.
 *
 * Under `throwOnError: true` the generated @hey-api client throws the PARSED
 * RESPONSE BODY rather than an `Error` (see `api/client/client.gen.ts`), so the
 * typed barrier arrives here verbatim. Anything else — a network failure, a 500
 * — falls through to the generic error toast.
 */
const privacyBarrierOf = (error: unknown): PrivacyBarrierBody | null =>
  error && typeof error === 'object' && (error as { code?: unknown }).code === 'privacy_barrier'
    ? (error as PrivacyBarrierBody)
    : null;

/**
 * The Gate A refusal card (design §14.4): what happened, which two tiers
 * collided, why the boundary exists, and the shortest way forward.
 *
 * It names the tier and the models only. Never the chat's title or working
 * directory — a refusal must not carry conversation content.
 */
const privacyBarrierMessage = (barrier: PrivacyBarrierBody) => {
  // The refusal's reason first, then the way forward that stays private, then the rest. A toast
  // clamps its message to three lines (and shows the whole on hover and in Copy error), so the order
  // decides what is read at a glance: the reason line and the private models, not the explanation
  // and the make-public route, which a person reaches by hovering (owner, 2026-11-13).
  const lines = ['This chat is private, so it can only run on a private model.'];
  if (barrier.available_private_providers.length > 0) {
    lines.push(`Available private models: ${barrier.available_private_providers.join(', ')}.`);
  }
  lines.push(
    "Biorouter will not send this chat's contents to a model hosted outside your institution.",
    'To use a public model here, make this chat public first (History → this chat → Make public). That permanently exposes its contents and cannot be undone.'
  );
  return lines.join('\n');
};

const modelDownloadLabel = (model: LlamaCppModel | undefined) => {
  switch (model?.download_status) {
    case 'downloaded':
      return model.download_source === 'ollama' ? 'Downloaded in Ollama' : 'Downloaded';
    case 'partial':
      return 'Partial download';
    default:
      return 'Needs download';
  }
};

const fallbackDownloadLabel = (model: LlamaCppModel | undefined) => {
  switch (model?.fallback_download_status) {
    case 'downloaded':
      return 'Fallback ready';
    case 'partial':
      return 'Fallback partial';
    case 'not_downloaded':
      return model?.ollama_name ? 'Fallback may download' : 'Not cached';
    default:
      return 'unknown';
  }
};

/**
 * One row of the warm-up dialog's detail list, in one of three kinds (design.md D-42), as first
 * run's Advanced list and Settings' info dialog set them:
 * - `id`: a value read character by character (the Ollama tag), in mono at the code role;
 * - `path`: a folder or file shown as where the model lives, in the sans face, from `~`;
 * - prose (the default): a size, a state, a sentence.
 */
const WarmupDetailRow = ({
  label,
  children,
  kind = 'prose',
}: {
  label: string;
  children: React.ReactNode;
  kind?: 'prose' | 'id' | 'path';
}) => (
  <div className="grid grid-cols-[minmax(7.5rem,auto)_minmax(0,1fr)] items-start gap-x-3 gap-y-1">
    <span className="text-text-muted">{label}</span>
    <span
      className={[
        'min-w-0 text-right text-text-default',
        kind === 'id'
          ? 'font-mono text-code [overflow-wrap:anywhere]'
          : kind === 'path'
            ? '[overflow-wrap:anywhere]'
            : '',
      ]
        .filter(Boolean)
        .join(' ')}
    >
      {children}
    </span>
  </div>
);

/** A folder or file written for a person to read: `~` for the home folder, the absolute path kept. */
const PlacePath = ({ path }: { path: string }) => (
  <span dir="ltr" data-path={path}>
    {tildePath(path, homeFolder())}
  </span>
);

/** The warm-up dialog's first-use reason, its title's InfoTip (`warmupFirstUseHelp`). */
export const WARMUP_FIRST_USE_LABEL = 'first use';
/** The custom-spec warning, said in two layers: the fact, then the advice behind Details. */
const CUSTOM_SPEC_WARNING = 'Custom Hugging Face specs are not memory-rated here.';
const CUSTOM_SPEC_ADVICE =
  'Start with a small quantization or lower LLAMACPP_CONTEXT_SIZE on laptop hardware.';

const ModelAndProviderContext = createContext<ModelAndProviderContextType | undefined>(undefined);

export const ModelAndProviderProvider: React.FC<ModelAndProviderProviderProps> = ({ children }) => {
  const [currentModel, setCurrentModel] = useState<string | null>(null);
  const [currentProvider, setCurrentProvider] = useState<string | null>(null);
  const [modelConfigStatus, setModelConfigStatus] = useState<ModelConfigStatus>('loading');
  const [currentModelSupportsVision, setCurrentModelSupportsVision] = useState<boolean>(false);
  const [currentModelSupportedInputMimeTypes, setCurrentModelSupportedInputMimeTypes] = useState<
    string[] | null
  >(null);
  const [llamaWarmupDialog, setLlamaWarmupDialog] = useState<LlamaWarmupDialogState | null>(null);
  const { read, getProviders, refreshConfig, providersList } = useConfig();

  // W1-04. The model lists (the cost card, Usage, Home's usage card) name a provider by its
  // catalog name, from the list the config read; this hands that list to them as it changes.
  useEffect(() => {
    if (providersList) rememberProviderNames(providersList);
  }, [providersList]);

  /**
   * W2-5. Llama Server's catalog names, so the model chip says "Qwen3.8 27B"
   * where the model picker listed it, not `qwen3.8-27b`. `null` is "not read
   * yet". The catalog is fixed for a daemon's life, so it is read once and then
   * refreshed by every status read the warm-up makes anyway; a failed read
   * leaves it unread, and the next caller asks again.
   */
  const [localModelNames, setLocalModelNames] = useState<LocalModelNames | null>(null);
  const localModelNamesRef = useRef<LocalModelNames | null>(null);
  const localModelNamesLoad = useRef<Promise<LocalModelNames | null> | null>(null);

  const rememberLocalModelNames = useCallback(
    (catalog: readonly LlamaCppModel[] | undefined): LocalModelNames => {
      const names = localModelNamesOf(catalog);
      localModelNamesRef.current = names;
      setLocalModelNames(names);
      return names;
    },
    []
  );

  const readLocalModelNames = useCallback(async (): Promise<LocalModelNames | null> => {
    if (localModelNamesRef.current) return localModelNamesRef.current;
    // One read in flight, however many surfaces ask at mount.
    if (!localModelNamesLoad.current) {
      const load = (async () => {
        try {
          const status = await llamacppStatus({ throwOnError: true });
          return rememberLocalModelNames(status.data.catalog);
        } catch (error) {
          console.warn('Failed to read the Llama Server catalog names:', error);
          return null;
        }
      })();
      localModelNamesLoad.current = load;
      void load.finally(() => {
        if (localModelNamesLoad.current === load) localModelNamesLoad.current = null;
      });
    }
    return localModelNamesLoad.current;
  }, [rememberLocalModelNames]);

  const loadLocalModelNames = useCallback(async () => {
    await readLocalModelNames();
  }, [readLocalModelNames]);

  const localModelDisplayName = useCallback(
    (provider: string | null | undefined, model: string | null | undefined): string | null => {
      if (provider !== LOCAL_PROVIDER || !model) return null;
      const name = localModelNames?.get(model);
      return name && name !== model ? name : null;
    },
    [localModelNames]
  );

  /**
   * F3 — the order in which statements of the app-wide selection may land.
   *
   * Three things now set `currentModel`/`currentProvider`: the mount read, a
   * re-read (another window's announcement, this window regaining focus), and
   * this window's own switch. Reads are async and overlap, so each takes a
   * ticket when it is ISSUED and publishes only if no statement issued after it
   * has already been published — a read that left before a switch landed cannot
   * come back afterwards and restore the model the user switched away from.
   *
   * ⚠ Compared against what was last APPLIED, never against what was last
   * issued: a newer read that FAILS publishes nothing, and must not thereby
   * condemn an older one that succeeded (`docs/desktop-ui/renderer-testing-traps.md`,
   * "Newest issued is the wrong rule").
   */
  const selectionIssued = useRef(0);
  const selectionApplied = useRef(0);

  const takeSelectionTicket = useCallback(() => ++selectionIssued.current, []);

  const publishSelection = useCallback(
    (ticket: number, model: string | null, provider: string | null): boolean => {
      if (ticket < selectionApplied.current) return false;
      selectionApplied.current = ticket;
      setCurrentModel(model);
      setCurrentProvider(provider);
      return true;
    },
    []
  );

  /**
   * Invalidate ConfigContext's cached snapshot after a write that bypassed it.
   *
   * `setConfigProvider` writes BIOROUTER_PROVIDER/BIOROUTER_MODEL straight to
   * the API, so nothing else tells that cache its copy is out of date and every
   * consumer reading those keys keeps seeing the pre-switch pair (issue #52).
   *
   * A failed refresh must not fail the switch it follows: the write already
   * landed, and reporting the model change as failed because a *cache* could
   * not be re-read would be a lie in the more alarming direction.
   */
  const refreshCachedConfig = useCallback(async () => {
    try {
      await refreshConfig();
    } catch (error) {
      console.error('Failed to refresh the cached config after a provider write:', error);
    }
  }, [refreshConfig]);

  const resolveWarmupDialog = useCallback(
    (ok: boolean) => {
      llamaWarmupDialog?.resolve(ok);
      setLlamaWarmupDialog(null);
    },
    [llamaWarmupDialog]
  );

  const prepareLlamaModel = useCallback(
    async (model: Model): Promise<boolean> => {
      const status = await llamacppStatus({ throwOnError: true });
      rememberLocalModelNames(status.data.catalog);
      const sidecar = status.data.sidecar;
      if (sidecar.state === 'ready' && sidecar.model === model.name && sidecar.warmed) {
        return true;
      }

      return new Promise<boolean>((resolve) => {
        setLlamaWarmupDialog({
          model,
          entry: status.data.catalog.find((entry) => entry.name === model.name),
          status: status.data,
          isWarming: false,
          detail: sidecar.detail || undefined,
          resolve,
        });
      });
    },
    [rememberLocalModelNames]
  );

  const handleWarmupConfirm = useCallback(async () => {
    const dialog = llamaWarmupDialog;
    if (!dialog || dialog.isWarming) return;

    setLlamaWarmupDialog((current) =>
      current
        ? {
            ...current,
            isWarming: true,
            detail: 'Starting Llama Server and waiting for a test response…',
          }
        : current
    );

    let poll: number | null = window.setInterval(async () => {
      try {
        const res = await llamacppStatus({ throwOnError: true });
        setLlamaWarmupDialog((current) =>
          current?.resolve === dialog.resolve
            ? {
                ...current,
                status: res.data,
                detail:
                  res.data.sidecar.detail ||
                  (res.data.sidecar.state === 'ready'
                    ? 'Running a warm-up prompt…'
                    : 'Loading model…'),
              }
            : current
        );
      } catch {
        // Keep the primary warm-up request in charge of the final result.
      }
    }, WARMUP_POLL_INTERVAL_MS);

    try {
      const res = await llamacppWarmup({
        body: { model: dialog.model.name },
        throwOnError: true,
      });
      if (!res.data.output.trim()) {
        throw new Error('Llama Server returned an empty warm-up response');
      }
      if (poll !== null) {
        window.clearInterval(poll);
        poll = null;
      }
      dialog.resolve(true);
      setLlamaWarmupDialog(null);
    } catch (error) {
      if (poll !== null) {
        window.clearInterval(poll);
      }
      toastError({
        title: 'Llama Server warm-up failed',
        msg: errorMessage(error),
        traceback: errorMessage(error),
        scope: 'screen',
      });
      dialog.resolve(false);
      setLlamaWarmupDialog(null);
    }
  }, [llamaWarmupDialog]);

  const changeModel = useCallback(
    async (sessionId: string | null, model: Model, options?: ChangeModelOptions) => {
      const modelName = model.name;
      const providerName = model.provider;
      // SD-18: in a browser served by `biorouter serve`, an open chat keeps the
      // model it started on. The daemon refuses `/agent/update_provider` there,
      // because the page states the host default as `X-Caller-Provider` and a
      // chat moved to another tier would leave its reach. So a browser never
      // binds a chat from here: the switch moves the default for new chats,
      // which is the one thing Switch models offers there, and the toast says so.
      const bindsChat = !!sessionId && !isBrowserSurface();
      // See `ChangeModelOptions`: from a chat, the app-wide default moves only
      // when the user asked for it; with no chat, it is the only thing to move.
      const setsNewChatDefault = !bindsChat || options?.alsoForNewChats === true;
      let phase = 'agent';
      // W2-5. The name the warm-up dialog and the chip use. Asked when needed: the
      // catalog is read by the warm-up below, before any toast names the model.
      const modelLabel = () =>
        model.alias ??
        (providerName === LOCAL_PROVIDER
          ? localModelNamesRef.current?.get(modelName)
          : undefined) ??
        modelDisplayName(modelName);
      // W1-04. The provider as a person reads it: what the picker wrote under the
      // model (the catalog's name, or a deployment's own words for a predefined
      // model), else the catalog's `display_name`. Never the key: a toast that
      // said "from codex" or "versa_bedrock/..." named the provider in words no
      // other surface uses. With neither, the toast names the model alone.
      const providerLabel = async (): Promise<string | null> => {
        const subtext = model.subtext?.trim();
        if (subtext) return subtext;
        try {
          const metadata = await getProviderMetadata(providerName, getProviders);
          return metadata.display_name?.trim() || null;
        } catch {
          return null;
        }
      };

      try {
        if (providerName === LOCAL_PROVIDER) {
          const warmed = await prepareLlamaModel(model);
          if (!warmed) {
            return false;
          }
        }

        // Issue #56 DR-26. The bind's own answer, kept so the warning it carries
        // can be shown once the switch has actually succeeded — `undefined` when
        // this call was skipped because there is no chat to bind.
        //
        // ⚠ Typed `unknown`, matching what `showCrossAffiliationNotice` takes.
        // The generated client declares this route's 200 as `unknown` (the
        // OpenAPI `body = String` this handler now carries has not been
        // regenerated into `src/api/` yet), and a narrower annotation here would
        // have to be revised the moment it is — while the runtime check inside
        // the presenter is what actually decides.
        let boundNotice: unknown;
        if (sessionId && bindsChat) {
          const bound = await updateAgentProvider({
            body: {
              session_id: sessionId,
              provider: providerName,
              model: modelName,
              context_limit: model.context_limit,
              request_params: model.request_params,
            },
            // Issue #56 DR-16: THIS is the model picker, so this request is the
            // user's act. Without the header the daemon cannot tell it from a
            // model curling the same route and refuses every switch to a
            // private model.
            headers: await userActionHeaders(),
            // Issue #56: without this the generated @hey-api client returns
            // {error} instead of throwing, so a 409 privacy refusal is
            // discarded, setConfigProvider rewrites the global default to the
            // refused provider, and a green toast claims the switch worked.
            throwOnError: true,
          });
          boundNotice = bound.data;
          notifySessionToolsChanged(sessionId);
          // Round 3 / N1. The row this chat runs on has just been rewritten, and
          // the renderer's copy of it is a cache nothing else refreshes — so the
          // composer, which now states the chat's own binding whenever it
          // differs from the app-wide selection, would keep naming the model the
          // user just switched away from.
          //
          // ⚠ **Here, not below.** When this switch moves the new-chat default
          // as well, this lands BEFORE `setConfigProvider` and before the
          // selection is published, so in the only render where the two can
          // disagree the ROW holds the new binding and the selection still
          // holds the old one. Announcing after the selection moved would invert
          // that window and flash the old model. (A switch that moves only this
          // chat never moves the selection, and the row alone is the change.)
          //
          // ⚠ And only after `updateAgentProvider` RESOLVED: a refusal (Gate A's
          // 409 for a public model on a private chat) throws past this line, and
          // the row it did not write must not be reported as written.
          announceSessionBinding({
            sessionId,
            provider: providerName,
            model: modelName,
            contextLimit: model.context_limit,
          });
        }

        if (setsNewChatDefault) {
          phase = 'config';
          await setConfigProvider({
            body: {
              provider: providerName,
              model: modelName,
            },
            headers: await userActionHeaders(),
            throwOnError: true,
          });
          // SD-18: a browser's `X-Caller-Provider` names the host default, which
          // just moved; the next request reads it again. Only a browser caches it.
          if (isBrowserSurface()) forgetHostConfiguredProvider();

          // A statement like any read, and ticketed like one: a read that left
          // before this write landed is older than what is now on screen, and
          // must not be allowed to come back and restore the previous model.
          publishSelection(takeSelectionTicket(), modelName, providerName);
          setModelConfigStatus('ready');
          await refreshCachedConfig();
          // F3. Every other window — and each one's next new chat — follows.
          // After the write, never before: a receiver re-reads the daemon.
          announceAppModelSelection();
        }

        if (!options?.quiet) {
          toastSuccess({
            title: CHANGE_MODEL_TOAST_TITLE,
            msg: switchedModelMessage(modelLabel(), await providerLabel(), {
              chat: bindsChat,
              newChats: setsNewChatDefault,
            }),
          });
        }
        // Issue #56 DR-26 at the BIND surface. Binding a model covered by one
        // institution's agreements into a chat holding another institution's
        // connectors is a mismatch the daemon has detected since Task 48 and only
        // ever logged — so the user got the success toast above and no statement
        // at all until the first tool call was refused. The body is the daemon's
        // own words, naming both institutions, and it is empty for every bind
        // that crosses no boundary, which is nearly all of them.
        //
        // ⚠ **After the success toast and after the `return`-less path, not in
        // place of them.** DR-26 warns; it does not refuse. The switch happened,
        // it is reported as having happened, and this adds what the success toast
        // cannot say. A refused switch never reaches here — it throws into the
        // `catch` below, where the Gate A card explains a boundary that BLOCKED.
        showCrossAffiliationNotice(boundNotice);
        return true;
      } catch (error) {
        console.error(`Failed to change model at ${phase} step -- ${modelName} ${providerName}`);
        // W2-PRV-15. A Crew chat's model is fixed by its grant. The refusal is
        // a sentence to show, not a failure to retry: it used to arrive as a
        // 500 titled "<provider>/<model> failed", and the dialog then added
        // "...then try again", which can never work.
        const crewFixed = crewModelFixedRefusalOf(error);
        if (crewFixed) {
          if (options?.onRefusal) {
            options.onRefusal(crewFixed);
          } else {
            toastError({ title: CREW_MODEL_FIXED_TOAST_TITLE, msg: crewFixed, scope: 'screen' });
          }
          return false;
        }
        // A privacy refusal is not a failure to report — it is a boundary to
        // explain. Rendered as the Gate A card rather than as a stack trace.
        const barrier = privacyBarrierOf(error);
        if (barrier) {
          toastError({
            title: `Can't switch this chat to ${modelLabel()}`,
            msg: privacyBarrierMessage(barrier),
            traceback: privacyBarrierMessage(barrier),
            scope: 'screen',
          });
          return false;
        }
        // Issue #56 DR-16. The daemon refused because the request carried no
        // proof it came from the user — which on this path means the backend was
        // started outside the app and has no user-action key at all, since the
        // picker always sends the header. The refusal body is model-facing
        // prose; falling through to the generic arm below would report a policy
        // refusal as a provider failure with a raw error string, which is the
        // failure mode the Gate A comment above exists to prevent.
        if (isUserActionRefusal(error)) {
          toastError({
            title: NO_USER_PROOF_TOAST_TITLE,
            msg: NO_USER_PROOF_TOAST_MSG,
            traceback: errorMessage(error),
            scope: 'screen',
          });
          return false;
        }
        // A switch's failure is about the screen it was made on (W2-PRV-16):
        // it goes when the person leaves, instead of lingering over another
        // screen's controls.
        const provider = await providerLabel();
        toastError({
          title: provider
            ? `Switch to ${modelLabel()} (${provider}) failed`
            : `Switch to ${modelLabel()} failed`,
          msg: `${error}`,
          traceback: error instanceof Error ? error.message : String(error),
          scope: 'screen',
        });
        return false;
      }
    },
    [prepareLlamaModel, refreshCachedConfig, publishSelection, takeSelectionTicket, getProviders]
  );

  const getFallbackModelAndProvider = useCallback(async () => {
    const provider = window.appConfig.get('BIOROUTER_DEFAULT_PROVIDER') as string;
    const model = window.appConfig.get('BIOROUTER_DEFAULT_MODEL') as string;
    if (provider && model) {
      try {
        await setConfigProvider({
          body: {
            provider: provider,
            model: model,
          },
          // Issue #56 DR-16: `/config/set_provider` writes BIOROUTER_PROVIDER
          // by construction and so is guarded unconditionally. This is the
          // app's own first-run seeding of the bundled default — still a
          // renderer act, and without the header it would 409 on every launch
          // that has no provider configured yet.
          headers: await userActionHeaders(),
          throwOnError: true,
        });
        if (isBrowserSurface()) forgetHostConfiguredProvider();
        // Same API-mediated write, same stale cache (#52).
        await refreshCachedConfig();
        // F3. A seeded default is a new-chat default like any other; a window
        // that mounted before it was written would otherwise go on naming none.
        announceAppModelSelection();
      } catch (error) {
        console.error('[getFallbackModelAndProvider] Failed to write to config', error);
      }
    }
    return { model: model, provider: provider };
  }, [refreshCachedConfig]);

  const getCurrentModelAndProvider = useCallback(async () => {
    let model: string;
    let provider: string;

    // read from config
    try {
      model = (await read('BIOROUTER_MODEL', false)) as string;
      provider = (await read('BIOROUTER_PROVIDER', false)) as string;
    } catch {
      console.error(`Failed to read BIOROUTER_MODEL or BIOROUTER_PROVIDER from config`);
      throw new Error('Failed to read BIOROUTER_MODEL or BIOROUTER_PROVIDER from config');
    }
    if (!model || !provider) {
      console.log('[getCurrentModelAndProvider] Checking app environment as fallback');
      return getFallbackModelAndProvider();
    }
    return { model: model, provider: provider };
  }, [read, getFallbackModelAndProvider]);

  const getCurrentModelAndProviderForDisplay = useCallback(async () => {
    const modelProvider = await getCurrentModelAndProvider();
    const model = modelProvider.model;
    const providerName = modelProvider.provider;

    // lookup display name
    let metadata: ProviderMetadata;

    try {
      metadata = await getProviderMetadata(String(providerName), getProviders);
    } catch {
      return { model: model, provider: providerName };
    }
    const providerDisplayName = metadata.display_name;

    return { model: model, provider: providerDisplayName };
  }, [getCurrentModelAndProvider, getProviders]);

  const getCurrentModelDisplayName = useCallback(async () => {
    try {
      const currentModelName = (await read('BIOROUTER_MODEL', false)) as string;
      // ⚠ `?? 'Select Model'`, and the return type was a lie without it. This is
      // declared `Promise<string>`, but `getModelDisplayName` answers `null` for
      // a model it does not recognise — including the empty one an install with
      // no provider has — and `ModelsBottomBar` stores the result and then reads
      // `.length` off it. The whole renderer crashed to the error boundary with
      // "Cannot read properties of null (reading 'length')". It was unreachable
      // only because onboarding could not be skipped; the moment a user could
      // enter the app unconfigured, it was the first thing they saw.
      const shown = getModelDisplayName(currentModelName) ?? 'Select Model';
      // W2-5. A predefined alias still wins. Otherwise a Llama Server model goes
      // by its catalog name, the one the model picker lists it under: this said
      // `qwen3.8-27b` beside a picker row reading "Qwen3.8 27B".
      if (currentModelName && shown === currentModelName) {
        const provider = await read('BIOROUTER_PROVIDER', false);
        if (provider === LOCAL_PROVIDER) {
          const local = (await readLocalModelNames())?.get(currentModelName);
          if (local) return local;
        }
      }
      return shown;
    } catch {
      return 'Select Model';
    }
  }, [read, readLocalModelNames]);

  const getCurrentProviderDisplayName = useCallback(async () => {
    try {
      if (currentProvider?.includes('@')) {
        return (await getCurrentModelAndProviderForDisplay()).provider;
      }
      const currentModelName = (await read('BIOROUTER_MODEL', false)) as string;
      const providerDisplayName = getProviderDisplayName(currentModelName);
      if (providerDisplayName) {
        return providerDisplayName;
      }
      // Fall back to regular provider display name lookup
      const { provider } = await getCurrentModelAndProviderForDisplay();
      return provider;
    } catch {
      return '';
    }
  }, [currentProvider, read, getCurrentModelAndProviderForDisplay]);

  const refreshCurrentModelAndProvider = useCallback(async () => {
    const ticket = takeSelectionTicket();
    try {
      const { model, provider } = await getCurrentModelAndProvider();
      publishSelection(ticket, model, provider);
    } catch (_error) {
      console.error('Failed to refresh current model and provider:', _error);
    } finally {
      // Ready even when the read failed: a failed read is an answer ("we could
      // not find a configured model"), and leaving the status at `loading`
      // would park every consumer on a spinner that never resolves.
      setModelConfigStatus('ready');
    }
  }, [getCurrentModelAndProvider, publishSelection, takeSelectionTicket]);

  const syncAppModelSelection = useCallback(async (): Promise<AppModelSelection | null> => {
    const ticket = takeSelectionTicket();
    let fresh: AppModelSelection;
    try {
      const [model, provider] = await Promise.all([
        read('BIOROUTER_MODEL', false),
        read('BIOROUTER_PROVIDER', false),
      ]);
      // `/config/read` answers an unset key with `null`, and a failed read —
      // a 500, an unreachable daemon — resolves with no body at all, which the
      // generated client hands back as `undefined`. Only the first is a fact.
      if (model === undefined || provider === undefined) return null;
      fresh = {
        model: typeof model === 'string' && model ? model : null,
        provider: typeof provider === 'string' && provider ? provider : null,
      };
    } catch (error) {
      console.error('Failed to re-read the app-wide model selection:', error);
      return null;
    }
    publishSelection(ticket, fresh.model, fresh.provider);
    return fresh;
  }, [read, publishSelection, takeSelectionTicket]);

  /**
   * F3 — follow the app-wide selection for the life of this window.
   *
   * Two ears, one action (a pure re-read):
   *
   * - **Another window, or this one's `ConfigContext`, wrote it.** Every
   *   renderer write of `BIOROUTER_PROVIDER`/`BIOROUTER_MODEL` announces on
   *   `sessionBindingSync`'s channel, which reaches every window of the app.
   * - **Something outside the renderer wrote it** — `biorouter configure` in a
   *   terminal (the app's own included), a hand-edited `config.yaml`. Nothing
   *   announces those; the daemon's config cache is keyed on the file's stamp,
   *   so `/agent/start` binds them at once. The window is re-read when it
   *   regains focus or becomes visible, which is when a user who made the
   *   change elsewhere comes back to act on it. The send path checks once more
   *   (`useConfirmNewChatModel`), because a terminal docked INSIDE the window
   *   never takes the window's focus away.
   *
   * ⚠ Mount-once, with the handler read through a ref at call time — the
   * subscription must not be torn down and re-made because a callback's
   * identity moved (the same rule `ConfigContext`'s catalogue subscription
   * records, for the same reason: the subscription belongs to the mount).
   */
  const syncAppModelSelectionRef = useRef(syncAppModelSelection);
  useEffect(() => {
    syncAppModelSelectionRef.current = syncAppModelSelection;
  }, [syncAppModelSelection]);

  useEffect(() => {
    const resync = () => {
      void syncAppModelSelectionRef.current();
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') resync();
    };
    const unsubscribe = subscribeAppModelSelectionChanges(resync);
    window.addEventListener('focus', resync);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      unsubscribe();
      window.removeEventListener('focus', resync);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, []);

  // Derive vision support whenever the active model/provider changes
  useEffect(() => {
    let cancelled = false;
    if (!currentModel || !currentProvider) {
      setCurrentModelSupportsVision(false);
      setCurrentModelSupportedInputMimeTypes(null);
      return;
    }
    (async () => {
      try {
        const metadata = await getProviderMetadata(currentProvider, getProviders);
        if (!cancelled) {
          setCurrentModelSupportsVision(modelSupportsVision(metadata, currentModel));
          setCurrentModelSupportedInputMimeTypes(
            modelSupportedInputMimeTypes(metadata, currentModel)
          );
        }
      } catch {
        if (!cancelled) {
          setCurrentModelSupportsVision(false);
          setCurrentModelSupportedInputMimeTypes(null);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [currentModel, currentProvider, getProviders]);

  // Load initial model and provider on mount
  useEffect(() => {
    refreshCurrentModelAndProvider();
  }, [refreshCurrentModelAndProvider]);

  // W2-5. A Llama Server selection is named by the catalog, so read it as soon
  // as the selection is one. Nothing is read for any other provider.
  useEffect(() => {
    if (currentProvider === LOCAL_PROVIDER) void readLocalModelNames();
  }, [currentProvider, readLocalModelNames]);

  /**
   * The warning note, in two layers (owner, 2026-11-13): `lead` is the one sentence a person needs
   * at the decision, and `details` what they may want after it, folded under the note. A memory
   * warning leads with its consequence (the figures and what may happen) and folds what the memory
   * figure means on this machine, as first run's confirmation and Settings' do; the Windows note
   * leads only when it is the one warning there is.
   */
  const llamaWarning = useMemo((): { lead: string; details: string[] } | null => {
    if (!llamaWarmupDialog) return null;

    let lead: string | null = null;
    const details: string[] = [];
    const entry = llamaWarmupDialog.entry;
    const system = llamaWarmupDialog.status.system;

    if (entry) {
      // The daemon's verdict, in words. A "use Gemma 4 on 16 GB machines"
      // line used to follow here for every model over 16 GiB; the catalog
      // has no laptop-sized model any more, so it pointed at nothing.
      const warning = llamaMemoryWarning(entry, system);
      if (warning) {
        const { consequence, meaning } = splitMemoryWarning(
          warning,
          acceleratorMemoryExplanation(system.accelerator_memory_kind)
        );
        lead = consequence;
        if (meaning) details.push(meaning);
      }
    } else {
      lead = CUSTOM_SPEC_WARNING;
      details.push(CUSTOM_SPEC_ADVICE);
    }

    const windowsNote = windowsVramNote(system);
    if (windowsNote) {
      if (lead === null) lead = windowsNote;
      else details.push(windowsNote);
    }

    return lead === null ? null : { lead, details };
  }, [llamaWarmupDialog]);

  // The one warning word the detail's summary carries, only when the model does not fit here:
  // "Large for this Mac", "Below the 32 GB minimum" or "CPU only, slow", first run's words.
  const warmupFitWord = llamaWarmupDialog?.entry
    ? fitWarning(llamaWarmupDialog.entry, llamaWarmupDialog.status.system)
    : null;

  const contextValue = useMemo(
    () => ({
      currentModel,
      currentProvider,
      modelConfigStatus,
      currentModelSupportsVision,
      currentModelSupportedInputMimeTypes,
      changeModel,
      getCurrentModelAndProvider,
      getFallbackModelAndProvider,
      getCurrentModelAndProviderForDisplay,
      getCurrentModelDisplayName,
      getCurrentProviderDisplayName,
      localModelDisplayName,
      loadLocalModelNames,
      refreshCurrentModelAndProvider,
      syncAppModelSelection,
    }),
    [
      currentModel,
      currentProvider,
      modelConfigStatus,
      currentModelSupportsVision,
      currentModelSupportedInputMimeTypes,
      changeModel,
      getCurrentModelAndProvider,
      getFallbackModelAndProvider,
      getCurrentModelAndProviderForDisplay,
      getCurrentModelDisplayName,
      getCurrentProviderDisplayName,
      localModelDisplayName,
      loadLocalModelNames,
      refreshCurrentModelAndProvider,
      syncAppModelSelection,
    ]
  );

  return (
    <>
      <ModelAndProviderContext.Provider value={contextValue}>
        {children}
      </ModelAndProviderContext.Provider>

      <ModalShell
        open={!!llamaWarmupDialog}
        onOpenChange={(open) => {
          if (!open && !llamaWarmupDialog?.isWarming) {
            resolveWarmupDialog(false);
          }
        }}
        // Warming is work in flight: no ×, no Escape and no backdrop. The guard above already
        // ignored a close while warming; this also stops offering the × that did nothing.
        purpose={llamaWarmupDialog?.isWarming ? 'required' : 'info'}
        size="md"
        // `scrollBody`, not just a taller dialog. This sheet's detail block grows with the model
        // (blob path, suitability message, fallback state), and with no height ceiling the
        // dialog once sat taller than the window, putting its own "Warm up" and "Keep previous"
        // buttons off-screen, where they are unreachable rather than merely ugly. The shell caps
        // its height against the window, scrolls THIS body between the header and footer rules
        // and keeps the footer pinned. Guarded by ModelAndProviderContext.warmupDialog.test.tsx.
        scrollBody
        title="Warm up local model"
        // One line under the title; why first use is slow is the title's InfoTip (owner,
        // 2026-11-13: one line up front, the detail on hover).
        titleInfo={
          <InfoTip
            label={WARMUP_FIRST_USE_LABEL}
            help={warmupFirstUseHelp(isDownloaded(llamaWarmupDialog?.entry))}
          />
        }
        subtitle={
          llamaWarmupDialog
            ? warmupDialogSubtitle(
                llamaWarmupDialog.entry?.display_name ?? llamaWarmupDialog.model.name
              )
            : undefined
        }
        bodyClassName="flex flex-col gap-3 py-3"
        footer={
          <>
            <Button
              type="button"
              variant="secondary"
              onClick={() => resolveWarmupDialog(false)}
              disabled={llamaWarmupDialog?.isWarming}
            >
              Keep previous model
            </Button>
            <Button
              type="button"
              onClick={handleWarmupConfirm}
              disabled={!llamaWarmupDialog || llamaWarmupDialog.isWarming}
            >
              {llamaWarmupDialog?.isWarming ? 'Warming up…' : 'Warm up model'}
            </Button>
          </>
        }
      >
        {llamaWarmupDialog && (
          <>
            {llamaWarning && (
              <Note
                tone="warning"
                details={
                  llamaWarning.details.length > 0 ? (
                    <div className="space-y-2">
                      {llamaWarning.details.map((detail) => (
                        <p key={detail}>{detail}</p>
                      ))}
                    </div>
                  ) : undefined
                }
              >
                {llamaWarning.lead}
              </Note>
            )}

            {/* The ids, paths and figures, folded behind the first-run panel's word with its
                summary (size · fit), so the two buttons sit on the first screen (owner,
                2026-11-13). The fit word is the one a Settings row and first run say. */}
            <Disclosure
              label={llamaCopy.advanced}
              summary={
                llamaWarmupDialog.entry ? (
                  <span data-testid="warmup-summary">
                    {llamaWarmupDialog.entry.download_size}
                    {warmupFitWord ? (
                      <>
                        {' · '}
                        <span className="text-text-warning">{warmupFitWord}</span>
                      </>
                    ) : null}
                  </span>
                ) : undefined
              }
            >
              <div className="biorouter-modal-panel min-w-0 rounded-element p-3">
                <div className="grid min-w-0 gap-1.5 text-supporting">
                  {/* W2-5. "Model size", not "Download": beside "Local copy: Downloaded"
                      the old label read as a download about to happen. */}
                  <WarmupDetailRow label="Model size">
                    {llamaWarmupDialog.entry?.download_size ?? 'custom'}
                  </WarmupDetailRow>
                  <WarmupDetailRow label="Local copy">
                    {modelDownloadLabel(llamaWarmupDialog.entry)}
                  </WarmupDetailRow>
                  {/* Where a download would come from and land. Once the copy is on this
                      computer none of it applies, and Settings' local model list keeps it. */}
                  {!isDownloaded(llamaWarmupDialog.entry) && (
                    <>
                      <WarmupDetailRow label="Llama Server fallback">
                        {fallbackDownloadLabel(llamaWarmupDialog.entry)}
                      </WarmupDetailRow>
                      <WarmupDetailRow
                        label="Ollama model"
                        kind={llamaWarmupDialog.entry?.ollama_name ? 'id' : 'prose'}
                      >
                        {llamaWarmupDialog.entry?.ollama_name ?? 'custom'}
                      </WarmupDetailRow>
                      {/* Where the model lives: a place, in sans and from `~` (D-42). */}
                      <WarmupDetailRow label="Model store" kind="path">
                        <PlacePath path={llamaWarmupDialog.status.system.model_cache_dir} />
                      </WarmupDetailRow>
                      {llamaWarmupDialog.entry?.model_path && (
                        <WarmupDetailRow label="Model blob" kind="path">
                          <PlacePath path={llamaWarmupDialog.entry.model_path} />
                        </WarmupDetailRow>
                      )}
                    </>
                  )}
                  <WarmupDetailRow label="Default context">
                    {formatContext(llamaWarmupDialog.status.system.default_context_size)} tokens
                  </WarmupDetailRow>
                  <WarmupDetailRow label="Detected GPU memory">
                    {typeof llamaWarmupDialog.status.system.accelerator_memory_gib === 'number'
                      ? detectedMemoryText(llamaWarmupDialog.status.system)
                      : acceleratorMemoryLabel(
                          llamaWarmupDialog.status.system.accelerator_memory_kind
                        )}
                  </WarmupDetailRow>
                  <WarmupDetailRow label="Recommended GPU memory">
                    {llamaWarmupDialog.entry
                      ? localModelsCopy.gigabytes(
                          llamaWarmupDialog.entry.recommended_gpu_memory_gib
                        )
                      : 'unknown'}
                  </WarmupDetailRow>
                  {/* The daemon's verdict in the words Settings' info dialog uses (`fitVerdict`);
                      the numbers are the memory rows above, the kind in plain words. */}
                  {llamaWarmupDialog.entry && (
                    <WarmupDetailRow label="Recommendation">
                      {fitVerdict(llamaWarmupDialog.entry, llamaWarmupDialog.status.system)}
                    </WarmupDetailRow>
                  )}
                </div>
              </div>
            </Disclosure>

            {llamaWarmupDialog.isWarming && (
              <div className="biorouter-modal-panel flex items-start gap-2 rounded-element p-3 text-supporting text-text-muted">
                <span className="mt-px shrink-0">
                  <Spinner size={14} />
                </span>
                <div className="min-w-0">
                  <p className="text-text-default">Waiting for the model to generate…</p>
                  {/* A status sentence from the daemon, not code: the sans face. */}
                  {llamaWarmupDialog.detail && (
                    <p className="mt-1 truncate">{llamaWarmupDialog.detail}</p>
                  )}
                </div>
              </div>
            )}
          </>
        )}
      </ModalShell>
    </>
  );
};

/**
 * {@link useModelAndProvider} for a surface that can also render outside the
 * provider (a settings panel mounted alone in a test or a harness): `undefined`
 * there instead of a throw.
 */
export const useOptionalModelAndProvider = () => useContext(ModelAndProviderContext);

export const useModelAndProvider = () => {
  const context = useContext(ModelAndProviderContext);
  if (context === undefined) {
    throw new Error('useModelAndProvider must be used within a ModelAndProviderProvider');
  }
  return context;
};
