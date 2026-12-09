import { useEffect, useRef, useState } from 'react';
import { ModalShell } from '../../../ModalShell';
import DefaultProviderSetupForm, {
  ConfigInput,
  isHostOwnedProviderField,
  providerFieldName,
  providerKeyDefault,
} from './subcomponents/forms/DefaultProviderSetupForm';
import { hostManagedDestinationRequired } from '../../../privacy/hostManagedModelCopy';
import ProviderSetupActions from './subcomponents/ProviderSetupActions';
import { SecureStorageNotice } from './subcomponents/SecureStorageNotice';
import {
  providerConfigSubmitHandler,
  type SubmitOptions,
} from './subcomponents/handlers/DefaultSubmitHandler';
import { UnreachableProviderError } from './subcomponents/handlers/unreachable';
import { useConfig } from '../../../ConfigContext';
import { useModelAndProvider } from '../../../ModelAndProviderContext';
import { ProviderDetails, removeCustomProvider } from '../../../../api';
import { Button } from '../../../ui/button';
import { InfoTip } from '../../../ui/info-tip';
import { catalogCopy, providerSetupCopy } from '../copy';
import { restOnDialog } from '../../models/dialogFocus';
import CodingAgentSetupRecovery from './CodingAgentSetupRecovery';
import {
  CODING_AGENT_ORDER,
  fetchCodingAgentStatus,
  type CodingAgentAvailability,
  type CodingAgentKind,
} from '../../../onboarding/codingAgentStatus';

interface ProviderConfigurationModalProps {
  provider: ProviderDetails;
  onClose: () => void;
  onConfigured?: (provider: ProviderDetails) => void;
  onAddProfile?: () => void;
}

export default function ProviderConfigurationModal({
  provider,
  onClose,
  onConfigured,
  onAddProfile,
}: ProviderConfigurationModalProps) {
  const [validationErrors, setValidationErrors] = useState<Record<string, string>>({});
  const { upsert, remove, read, getProviders } = useConfig();
  const { getCurrentModelAndProvider } = useModelAndProvider();
  const [configValues, setConfigValues] = useState<Record<string, ConfigInput>>({});
  const [showDeleteConfirmation, setShowDeleteConfirmation] = useState(false);
  const [isActiveProvider, setIsActiveProvider] = useState(false);
  /**
   * The keys the environment still supplies after Remove (W1-35), or `null`. Remove clears what
   * Biorouter saved, but a key in the environment Biorouter was started in keeps the provider
   * configured, and Biorouter cannot change that environment; the row stayed "Configured" and
   * nothing said why.
   */
  const [setFromEnvironment, setSetFromEnvironment] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  /**
   * The live check could not reach the address (`UnreachableProviderError`): nothing was saved,
   * and the error dialog offers **Save anyway** and **Try again** in place of its usual advice.
   * `null` for every other error.
   */
  const [unreachable, setUnreachable] = useState<{ errorClass: string | null } | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const submissionGenerationRef = useRef(0);
  const [checkAttempt, setCheckAttempt] = useState(0);
  const [checkedAgents, setCheckedAgents] = useState<CodingAgentAvailability[] | undefined>();
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      submissionGenerationRef.current += 1;
    };
  }, []);
  // The same dialog handed a different provider starts clean: a draft key, a pending check or an
  // error belongs to the provider it was made for, and a late check result must not land on this one.
  const shownProviderRef = useRef(provider.name);
  useEffect(() => {
    if (shownProviderRef.current === provider.name) return;
    shownProviderRef.current = provider.name;
    submissionGenerationRef.current += 1;
    submittingRef.current = false;
    setIsSubmitting(false);
    setValidationErrors({});
    setConfigValues({});
    setError(null);
    setUnreachable(null);
    setCheckedAgents(undefined);
    setShowDeleteConfirmation(false);
    setSetFromEnvironment(null);
  }, [provider.name]);

  const codingAgentKind = CODING_AGENT_ORDER.includes(provider.name as CodingAgentKind)
    ? (provider.name as CodingAgentKind)
    : null;

  const requiredParameters = provider.metadata.config_keys.filter(
    (param) => param.required === true
  );

  const isConfigured = provider.is_configured;
  /**
   * Whether every required field holds a value, which is when Save becomes the coral primary
   * (vision FR-R3-3): until then it is secondary, the rule "Detect provider" and Versa's "Connect"
   * already follow on the same page, so a dialog that opens on an empty key no longer offers a coral
   * button that can only answer with "is required". It stays clickable, so a click still says
   * which field is missing (and a browser still hears the host-managed refusal).
   *
   * Before the saved values arrive, a key counts as present when the provider is configured or the
   * field starts with a default, which is what the load then fills in: Save is drawn in its final
   * colour from the first frame instead of fading to coral as an async value lands (principle 9).
   * Amazon Bedrock needs no key: its profile and region start on defaults, so its Save is coral at
   * once, as is a provider with no required field.
   */
  const requiredReady = requiredParameters.every((parameter) => {
    const entry = configValues[parameter.name];
    if (entry) return Boolean(entry.value || entry.serverValue);
    return isConfigured || providerKeyDefault(provider.name, parameter) !== null;
  });
  // Something is SAVED for this provider even when it cannot run — a coding
  // agent whose command key names a CLI that is not installed is served
  // `is_configured: false` with a reason. Removing that saved key is still the
  // user's to do; keying "Remove" on `is_configured` alone would strand it.
  const hasSavedSetup = isConfigured || Boolean(provider.unavailable_reason);
  const headerText = setFromEnvironment
    ? providerSetupCopy.stillSetUp(provider.metadata.display_name)
    : showDeleteConfirmation
      ? providerSetupCopy.deleteTitle(provider.metadata.display_name)
      : providerSetupCopy.configure(provider.metadata.display_name);

  // A line under the title only for the delete states: they are consequences, said at the moment
  // of decision (principle 2), so they stay visible. A provider with a key field needs no line
  // ("Add your API keys…" restated the field).
  // The environment line is neutral: nothing failed, and nothing here can change it.
  const descriptionText = setFromEnvironment ? (
    <span data-testid="provider-still-set-from-environment">
      {providerSetupCopy.setFromEnvironment(setFromEnvironment)}
    </span>
  ) : showDeleteConfirmation ? (
    isActiveProvider ? (
      providerSetupCopy.inUse
    ) : (
      providerSetupCopy.deleteConsequence
    )
  ) : undefined;
  // Why a form has no key field is an explanation, so it is the title's InfoTip, not a line under
  // it: Configure Amazon Bedrock was the one dialog on the first-run path with a subtitle (vision
  // FR-R3-2). Llama Server and Ollama declare no secret and were once asked for "API key(s)"
  // (W2-PRV-13); a coding agent's form is a command path, not a key.
  const titleHelp =
    showDeleteConfirmation || setFromEnvironment
      ? undefined
      : codingAgentKind
        ? providerSetupCopy.agentIntro(provider.metadata.display_name)
        : provider.metadata.config_keys.some((key) => key.secret)
          ? undefined
          : providerSetupCopy.noKey(provider.metadata.display_name);

  const handleSubmitForm = async (e?: React.SyntheticEvent, options: SubmitOptions = {}) => {
    e?.preventDefault();
    if (submittingRef.current) return;

    setValidationErrors({});

    const parameters = provider.metadata.config_keys || [];
    const errors: Record<string, string> = {};

    parameters.forEach((parameter) => {
      if (
        parameter.required &&
        !configValues[parameter.name]?.value &&
        !configValues[parameter.name]?.serverValue
      ) {
        const name = providerFieldName(provider.name, parameter.name);
        // A browser cannot fill this one in (W2-PRV-2, round 4), so "is
        // required" would ask for something the field does not allow.
        errors[parameter.name] = isHostOwnedProviderField(parameter)
          ? hostManagedDestinationRequired(name)
          : `${name} is required`;
      }
    });

    if (Object.keys(errors).length > 0) {
      setValidationErrors(errors);
      return;
    }

    const toSubmit = Object.fromEntries(
      Object.entries(configValues)
        .map(([key, entry]) => {
          const parameter = parameters.find((item) => item.name === key);
          const value =
            entry.value ||
            (!parameter?.secret && typeof entry.serverValue === 'string' ? entry.serverValue : '');
          return [key, value];
        })
        .filter(([, value]) => !!value)
    );

    submittingRef.current = true;
    const generation = ++submissionGenerationRef.current;
    const isCurrent = () => mountedRef.current && generation === submissionGenerationRef.current;
    setIsSubmitting(true);
    try {
      // An ordinary save calls the handler as it always has; only Save anyway passes its option.
      await (options.saveAnyway
        ? providerConfigSubmitHandler(upsert, provider, toSubmit, isCurrent, options)
        : providerConfigSubmitHandler(upsert, provider, toSubmit, isCurrent));
      if (!isCurrent()) return;
      setUnreachable(null);
      // The provider check can succeed by listing static models without ever
      // authenticating the CLI. Model selection requires a separate live probe.
      if (codingAgentKind) {
        const status = await fetchCodingAgentStatus({ refresh: true });
        if (!isCurrent()) return;
        const agent = status.agents.find((item) => item.kind === codingAgentKind);
        if (!agent?.path || agent.auth.state !== 'signed_in_subscription') {
          setCheckedAgents(status.agents);
          setError(providerSetupCopy.completeCliSetup);
          setCheckAttempt((attempt) => attempt + 1);
          return;
        }
      }
      if (onConfigured) {
        onConfigured(provider);
      } else {
        onClose();
      }
    } catch (error) {
      if (!isCurrent()) return;
      setCheckedAgents(undefined);
      if (error instanceof UnreachableProviderError) {
        setUnreachable({ errorClass: error.errorClass });
        setError(providerSetupCopy.unreachable(provider.metadata.display_name));
      } else {
        setUnreachable(null);
        setError(`${error}`);
      }
      setCheckAttempt((attempt) => attempt + 1);
    } finally {
      if (isCurrent()) {
        submittingRef.current = false;
        setIsSubmitting(false);
      }
    }
  };

  const handleCancel = () => {
    submissionGenerationRef.current += 1;
    submittingRef.current = false;
    setIsSubmitting(false);
    onClose();
  };

  const handleDelete = async () => {
    try {
      const providerModel = await getCurrentModelAndProvider();
      if (provider.name === providerModel.provider) {
        setIsActiveProvider(true);
        setShowDeleteConfirmation(true);
        return;
      }
    } catch (error) {
      console.error('Failed to check current provider:', error);
    }

    setIsActiveProvider(false);
    setShowDeleteConfirmation(true);
  };

  const handleConfirmDelete = async () => {
    if (isActiveProvider) {
      return;
    }

    const isCustomProvider = provider.provider_type === 'Custom';

    if (isCustomProvider) {
      await removeCustomProvider({
        path: { id: provider.name },
      });
    } else {
      const params = provider.metadata.config_keys;
      for (const param of params) {
        await remove(param.name, param.secret);
      }
      const supplied = await keysStillSupplied();
      if (supplied.length > 0) {
        setShowDeleteConfirmation(false);
        setSetFromEnvironment(supplied);
        return;
      }
    }

    onClose();
  };

  /**
   * After Remove, the keys that still read when the daemon still calls the provider configured.
   * Biorouter's own copy is gone by then, so a key that still reads is the environment's. The
   * secret keys are named first, since one of them is what a person exported; a provider kept set
   * up by a plain setting alone names its required ones. Asked, never assumed: a check that fails
   * names nothing and the dialog closes as before.
   */
  const keysStillSupplied = async (): Promise<string[]> => {
    try {
      const refreshed = await getProviders(true);
      if (!refreshed.find((row) => row.name === provider.name)?.is_configured) return [];
      const stillRead = async (keys: typeof provider.metadata.config_keys) => {
        const named: string[] = [];
        for (const key of keys) {
          const value = await read(key.name, key.secret);
          if (value !== null && value !== undefined && value !== '') named.push(key.name);
        }
        return named;
      };
      const keys = provider.metadata.config_keys;
      const secret = await stillRead(keys.filter((key) => key.secret));
      return secret.length > 0 ? secret : await stillRead(keys.filter((key) => key.required));
    } catch {
      return [];
    }
  };

  // The delete states say what they are in the title's ink (a status colour, never a glyph).
  const titleInk = showDeleteConfirmation
    ? isActiveProvider
      ? 'text-text-warning'
      : 'text-text-danger'
    : undefined;

  return (
    <>
      <ModalShell
        data-setting-id="elsewhere.providers"
        open={!!error}
        onOpenChange={(open) => !open && !submittingRef.current && setError(null)}
        size="md"
        purpose={isSubmitting ? 'required' : 'info'}
        scrollBody
        title={
          unreachable
            ? providerSetupCopy.unreachableTitle(provider.metadata.display_name)
            : codingAgentKind
              ? providerSetupCopy.setUp(provider.metadata.display_name)
              : providerSetupCopy.needsAttention
        }
        titleInfo={
          codingAgentKind ? (
            // Named for the agent, as the form dialog's InfoTip is ("About Claude Code").
            <InfoTip
              label={provider.metadata.display_name}
              help={providerSetupCopy.agentRecoveryHelp(
                provider.metadata.display_name,
                codingAgentKind === 'claude_code' ? 'Anthropic' : 'OpenAI'
              )}
              data-testid="provider-recovery-title-info"
            />
          ) : undefined
        }
        subtitle={
          unreachable
            ? undefined
            : codingAgentKind
              ? providerSetupCopy.agentCheckFailed
              : providerSetupCopy.checkFailed
        }
        footer={
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="secondary"
              onClick={() => !submittingRef.current && setError(null)}
              disabled={isSubmitting}
            >
              {codingAgentKind ? providerSetupCopy.editCommandPath : providerSetupCopy.goBack}
            </Button>
            {unreachable && (
              <>
                <Button
                  variant="secondary"
                  onClick={() => void handleSubmitForm()}
                  disabled={isSubmitting}
                  data-testid="provider-unreachable-try-again"
                >
                  {isSubmitting ? providerSetupCopy.checking : providerSetupCopy.tryAgainAction}
                </Button>
                <Button
                  onClick={() => void handleSubmitForm(undefined, { saveAnyway: true })}
                  disabled={isSubmitting}
                  data-testid="provider-unreachable-save-anyway"
                >
                  {providerSetupCopy.saveAnyway}
                </Button>
              </>
            )}
            {!unreachable && provider.name === 'ollama' && (
              <Button
                variant="secondary"
                onClick={() => void handleSubmitForm()}
                disabled={isSubmitting}
              >
                {isSubmitting ? providerSetupCopy.checking : 'Check again'}
              </Button>
            )}
          </div>
        }
      >
        <div className="py-3">
          {unreachable ? (
            <div data-testid="provider-unreachable">
              <p className="whitespace-pre-wrap break-words text-body">{error}</p>
              <p className="mt-3 text-secondary text-text-muted">
                {providerSetupCopy.unreachableClass(unreachable.errorClass ?? 'network')}
              </p>
            </div>
          ) : codingAgentKind && error ? (
            <CodingAgentSetupRecovery
              key={checkAttempt}
              kind={codingAgentKind}
              onRetry={() => void handleSubmitForm()}
              isRetrying={isSubmitting}
              initialAgents={checkedAgents}
            />
          ) : (
            <>
              <p className="whitespace-pre-wrap break-words text-body">{error}</p>
              {/* The error stays as it came; Ollama's host advice is the InfoTip beside the
                  next step (owner, 2026-11-13: one line up front, the detail on hover). */}
              <p className="mt-3 text-secondary text-text-muted">
                {providerSetupCopy.tryAgain}
                {provider.name === 'ollama' && (
                  <>
                    {' '}
                    <InfoTip
                      label={providerSetupCopy.ollamaHostLabel}
                      help={providerSetupCopy.ollamaHostHelp}
                    />
                  </>
                )}
              </p>
            </>
          )}
        </div>
      </ModalShell>
      <ModalShell
        data-setting-id="elsewhere.providers"
        open={!error}
        onOpenChange={(open) => !open && handleCancel()}
        onOpenAutoFocus={restOnDialog}
        size="md"
        purpose="form"
        scrollBody
        title={headerText}
        titleClassName={titleInk}
        titleInfo={
          titleHelp ? (
            // Named for the provider ("About Amazon Bedrock"), not the title: "About Configure
            // Amazon Bedrock" read the dialog's verb as part of the name (vision FR-R4-5).
            <InfoTip
              label={provider.metadata.display_name}
              help={titleHelp}
              data-testid="provider-config-title-info"
            />
          ) : undefined
        }
        subtitle={descriptionText}
        footer={
          setFromEnvironment ? (
            <div className="flex w-full justify-end">
              <Button variant="secondary" onClick={onClose}>
                {providerSetupCopy.ok}
              </Button>
            </div>
          ) : (
            <ProviderSetupActions
              requiredParameters={requiredParameters}
              onCancel={handleCancel}
              onSubmit={handleSubmitForm}
              onDelete={handleDelete}
              showDeleteConfirmation={showDeleteConfirmation}
              onConfirmDelete={handleConfirmDelete}
              onCancelDelete={() => {
                setIsActiveProvider(false);
                setShowDeleteConfirmation(false);
              }}
              canDelete={hasSavedSetup && !isActiveProvider}
              providerName={provider.metadata.display_name}
              isActiveProvider={isActiveProvider}
              isSubmitting={isSubmitting}
              ready={requiredReady}
            />
          )
        }
      >
        {!showDeleteConfirmation && !setFromEnvironment && (
          <div className="flex flex-col gap-3 py-3">
            <DefaultProviderSetupForm
              key={provider.name}
              configValues={configValues}
              setConfigValues={setConfigValues}
              provider={provider}
              validationErrors={validationErrors}
              disabled={isSubmitting}
              onSecretDraftCancel={(key) =>
                setValidationErrors((current) => {
                  const { [key]: _discarded, ...rest } = current;
                  return rest;
                })
              }
            />
            {provider.metadata.config_keys.some((parameter) => parameter.secret) && (
              <SecureStorageNotice />
            )}
            {onAddProfile && (
              <div>
                <Button variant="secondary" disabled={isSubmitting} onClick={onAddProfile}>
                  {catalogCopy.addAnotherAccount(provider.metadata.display_name)}
                </Button>
              </div>
            )}
          </div>
        )}
      </ModalShell>
    </>
  );
}
