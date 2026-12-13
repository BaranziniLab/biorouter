import { useState, useEffect, useMemo, useRef } from 'react';
import { Input } from '../../ui/input';
import { Button } from '../../ui/button';
import { SettingRow, SettingSection } from '../../ui/setting-row';
import { Spinner } from '../../ui/spinner';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import { useConfig } from '../../ConfigContext';
import { useModelAndProvider } from '../../ModelAndProviderContext';
import { cn } from '../../../utils';
import { Save } from '../../icons/app-icons';
import { toastSuccess, toastError } from '../../../toasts';
import { providerPrefixes } from '../../../utils/configUtils';
import { isHostManagedConfigKey } from '../../../utils/surface';
import { useProvidersAreHostManaged } from '../../../utils/providerSetupAccess';
import { HostManagedModelNote, type HostManagedTopic } from '../../privacy/HostManagedModelNote';
import { isDestinationConfigKey } from '../destinationConfigKeys';
import { ModalShell } from '../../ModalShell';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { settingIdForConfigKey } from '../../../settings/registry.generated';
import { configCopy } from './copy';
import { configFieldLabel } from './configLabels';
import { machineStringProps } from './machineString';
import './config.css';
import type { ProviderDetails } from '../../../api';
import type { ConfigData, ConfigValue } from '../../../types/config';
import {
  PRIVACY_TIERS_KEY,
  PRIVACY_TIERS_RECORD_KEY,
  privacyTiersEnabledFromConfig,
  privacyTiersRecordFromConfig,
  type PrivacyTiersOrigin,
} from '../privacy/privacyTiers';
import { MIXING_POLICY_KEY } from '../../../utils/crossAffiliation';

/**
 * W2-PRV-8 — the keys this free-text editor must not offer.
 *
 * The master switch needs its typed confirmation and the mixing policy its
 * operating-system confirmation, so a Save here could only ever be refused;
 * and the record is a report the daemon composes on every read, which it shows
 * as an object: this editor rendered it as `[object Object]` with a Save that
 * wrote a line nothing reads. All three are shown read-only instead, with the
 * way to the switch's real control (the mixing policy has none yet).
 */
export const PRIVACY_CONFIG_KEYS: readonly string[] = [
  PRIVACY_TIERS_KEY,
  PRIVACY_TIERS_RECORD_KEY,
  MIXING_POLICY_KEY,
];

/** Where the privacy switch lives, as every surface names it. */
export const PRIVACY_SETTINGS_PATH = 'Settings > App > Privacy';

/**
 * How the cross-institution mixing policy is changed today: it is not, from the app. Privacy
 * holds only the tiers switch, so the summary no longer sends a person there for it (preview 1,
 * S2-3). A control for it is the owner's question.
 */
export const MIXING_HAS_NO_CONTROL = 'Cross-institution mixing has no control in the app yet.';

const ORIGIN_WORDS: Record<PrivacyTiersOrigin, string> = {
  settings: PRIVACY_SETTINGS_PATH,
  migration: 'An older configuration file',
  unrecorded: 'Outside the app',
  default: 'Never changed',
};

/** The daemon's refusal sentence, when a failed write carried one. */
function refusalText(error: unknown): string | null {
  const text = error instanceof Error ? error.message : typeof error === 'string' ? error : null;
  return text && text.trim() ? text.trim() : null;
}

/**
 * The order of the editor's rows: by the label a person reads, ignoring case, then by key.
 *
 * The file's own key order is not a stable thing to show: it follows whatever wrote the file last,
 * so the same eight rows came back in a different order after an unrelated setting (the approval
 * mode) was saved. A name a person looks for should stay where it was.
 */
function compareConfigKeys(a: string, b: string): number {
  const byLabel = configFieldLabel(a).localeCompare(configFieldLabel(b), 'en', {
    sensitivity: 'base',
    numeric: true,
  });
  return byLabel !== 0 ? byLabel : a < b ? -1 : a > b ? 1 : 0;
}

/** A value this editor can show and save as text: a string, number or boolean. */
function isEditableValue(value: ConfigValue | undefined): boolean {
  return value === undefined || value === null || typeof value !== 'object';
}
export default function ConfigSettings() {
  const { config, upsert, refreshConfig, getProviders } = useConfig();
  const { currentProvider: liveProvider, refreshCurrentModelAndProvider } = useModelAndProvider();
  const typedConfig = config as ConfigData;
  const [configValues, setConfigValues] = useState<ConfigData>({});
  const [modifiedKeys, setModifiedKeys] = useState<Set<string>>(new Set());
  const [saving, setSaving] = useState<string | null>(null);
  const [isModalOpen, setIsModalOpen] = useState(false);
  // The editor opens from state, with no Dialog.Trigger, so Radix would leave focus on <body> when
  // it closes. The Edit button takes it back.
  const editButtonRef = useRef<HTMLButtonElement>(null);
  // The keys this editor has seen, in no particular order: the rows are sorted by label when they
  // are drawn. The set only grows while the editor is mounted, so a key a write briefly drops from
  // the cached config does not make its row vanish and come back.
  const [knownKeys, setKnownKeys] = useState<string[]>([]);

  useEffect(() => {
    setConfigValues(typedConfig);
    setModifiedKeys(new Set());

    const currentKeys = Object.keys(typedConfig);
    setKnownKeys((previous) => {
      const added = currentKeys.filter((key) => !previous.includes(key));
      return added.length > 0 ? [...previous, ...added] : previous;
    });
  }, [typedConfig]);

  const handleChange = (key: string, value: string) => {
    setConfigValues((prev: ConfigData) => ({
      ...prev,
      [key]: value,
    }));

    setModifiedKeys((prev) => {
      const newSet = new Set(prev);
      if (value !== String(typedConfig[key] || '')) {
        newSet.add(key);
      } else {
        newSet.delete(key);
      }
      return newSet;
    });
  };

  /**
   * SD-1, key by key.
   *
   * ⚠ **Not a blanket disable.** This editor renders every non-secret config
   * key, and a browser-served daemon refuses two kinds of them: the capability
   * keys `is_capability_key` names (the model), and the keys that decide where
   * a provider sends its requests and key (W2-PRV-2, round 4:
   * `destinationConfigKeys.ts`, pinned to the daemon's list by a Rust test).
   * Greying out the whole page would be wrong about the great majority of it,
   * so the question is asked per row. See `utils/surface.ts` for the first
   * list and the drift risk it carries. A browser the daemon admits to provider
   * setup (SD-18) edits every row, as the desktop does.
   */
  const hostManaged = useProvidersAreHostManaged();
  const hostTopic = (key: string): HostManagedTopic | null => {
    if (!hostManaged) return null;
    if (isHostManagedConfigKey(key)) return 'model';
    if (isDestinationConfigKey(key)) return 'destination';
    return null;
  };
  const isFixedByHost = (key: string) => hostTopic(key) !== null;

  const handleSave = async (key: string) => {
    if (isFixedByHost(key)) return;
    setSaving(key);
    try {
      await upsert(key, configValues[key], false);
      toastSuccess({
        title: configCopy.savedTitle,
        msg: configCopy.saved(configFieldLabel(key)),
      });

      // Remove this key from modified keys since it's now saved
      setModifiedKeys((prev) => {
        const newSet = new Set(prev);
        newSet.delete(key);
        return newSet;
      });
    } catch (error) {
      console.error('Failed to save config:', error);
      // W2-PRV-8: the daemon's sentence is the answer, so it is the toast's
      // body. It used to sit only behind "Copy error".
      const reason = refusalText(error);
      toastError({
        title: configCopy.saveFailedTitle,
        msg: reason
          ? configCopy.notSaved(configFieldLabel(key), reason)
          : configCopy.saveFailed(configFieldLabel(key)),
        traceback: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setSaving(null);
    }
  };

  const handleReset = () => {
    setConfigValues(typedConfig);
    setModifiedKeys(new Set());
    toastSuccess({
      title: configCopy.resetTitle,
      msg: configCopy.reset,
    });
  };

  const handleModalClose = (open: boolean) => {
    if (!open && modifiedKeys.size > 0) {
      // Reset any unsaved changes when closing the modal
      setConfigValues(typedConfig);
      setModifiedKeys(new Set());
    }
    setIsModalOpen(open);
  };

  // #50 — the ACTIVE provider, not the one this page happened to boot with.
  // ConfigContext's `config` is refetched only when a write goes through that
  // context, and switching model/provider writes straight to the API via
  // `setConfigProvider` — so the cached copy keeps naming the provider that was
  // configured at startup (the reported "current settings for ollama" while
  // versa_azure was active). ModelAndProviderContext tracks the live one; the
  // cached config value is only the fallback for the first paint, before the
  // live value has loaded.
  const currentProvider = liveProvider || typedConfig.BIOROUTER_PROVIDER || '';

  // The row names the provider the way the Models tab does ("Versa API Azure"), not by the id the
  // config file keeps (`versa_azure`, which is still the Provider field in the editor). `null` is
  // "not looked up yet": the row shows no value for that instant rather than flashing the id.
  const [providerList, setProviderList] = useState<ProviderDetails[] | null>(null);
  // Read once, when the section mounts. `getProviders` changes identity whenever the cached list
  // does, and a lookup that re-ran on that would ask again for an answer it already has.
  const getProvidersRef = useRef(getProviders);
  getProvidersRef.current = getProviders;
  useEffect(() => {
    let live = true;
    void Promise.resolve(getProvidersRef.current(false))
      .then((list) => live && setProviderList(list))
      .catch(() => live && setProviderList([]));
    return () => {
      live = false;
    };
  }, []);
  const providerName =
    providerList === null
      ? undefined
      : providerList.find((provider) => provider.name === currentProvider)?.metadata.display_name ||
        currentProvider ||
        undefined;

  // Opening Settings re-reads the provider from the backing config, so the
  // label is also correct after a change made outside this renderer session.
  //
  // The editable rows below come from the cached config, which no model switch
  // invalidates (#52), so re-read that too — otherwise this page shows the live
  // provider in its heading and the pre-switch BIOROUTER_PROVIDER/BIOROUTER_MODEL
  // in the fields the user is about to edit.
  //
  // `refreshConfig` rejects when the read fails — that is what stops a failed
  // read from erasing the cache — so this must handle it rather than discard
  // the promise. There is nothing for this page to do about it: the snapshot it
  // renders is the one already in hand, which the failed read deliberately left
  // alone. Dropping the rejection on the floor instead would make opening
  // Settings against an unhealthy daemon an unhandled rejection.
  useEffect(() => {
    refreshCurrentModelAndProvider();
    refreshConfig().catch((error) => {
      console.error('Failed to re-read the cached config when opening Settings:', error);
    });
  }, [refreshConfig, refreshCurrentModelAndProvider]);

  const configEntries: [string, ConfigValue][] = useMemo(() => {
    const currentProviderPrefixes = providerPrefixes[currentProvider] || [];
    const allProviderPrefixes = Object.values(providerPrefixes).flat();

    return knownKeys
      .filter((key) => {
        // skip secrets and internal/hidden keys
        if (
          key === 'extensions' ||
          key === 'dictation_dictionary_activation_version' ||
          key === 'BIOROUTER_TELEMETRY_ENABLED' ||
          key === 'tunnel_auto_start' ||
          key.includes('_KEY') ||
          key.includes('_TOKEN')
        ) {
          return false;
        }
        // Shown read-only above the list (W2-PRV-8).
        if (PRIVACY_CONFIG_KEYS.includes(key)) {
          return false;
        }

        // Only show provider-specific entries for the current provider
        const providerSpecific = allProviderPrefixes.some((prefix: string) =>
          key.startsWith(prefix)
        );
        if (providerSpecific) {
          return currentProviderPrefixes.some((prefix: string) => key.startsWith(prefix));
        }

        return true;
      })
      .map((key): [string, ConfigValue] => [key, configValues[key]])
      .sort(([a], [b]) => compareConfigKeys(a, b));
  }, [knownKeys, configValues, currentProvider]);

  return (
    <SettingSection id={SETTINGS_SECTION_IDS.configuration} title={configCopy.section}>
      <SettingRow
        data-setting-id="elsewhere.configuration_editor"
        label={configCopy.row}
        help={configCopy.help}
        value={providerName}
        controlId="configuration-edit"
        data-testid="config-settings-row"
      >
        <Button
          ref={editButtonRef}
          type="button"
          variant="secondary"
          size="sm"
          aria-label={configCopy.editName}
          onClick={() => setIsModalOpen(true)}
        >
          {configCopy.edit}
        </Button>
      </SettingRow>

      <ModalShell
        data-setting-id="elsewhere.configuration_editor"
        open={isModalOpen}
        onOpenChange={handleModalClose}
        size="lg"
        scrollBody
        // A form: Escape and the × leave, a stray click on the backdrop does not (it would throw
        // away edits that are typed but not yet saved).
        purpose="form"
        title={configCopy.dialogTitle}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          editButtonRef.current?.focus();
        }}
        // Footer roles: the dismiss is `secondary` and the quiet action is `ghost`.
        // ⚠ Do NOT touch either `onClick` — `setIsModalOpen(false)` deliberately differs from
        // `handleModalClose` in whether unsaved edits are discarded.
        footer={
          <>
            {modifiedKeys.size > 0 && (
              <Button onClick={handleReset} variant="ghost">
                {configCopy.resetChanges}
              </Button>
            )}
            <Button onClick={() => setIsModalOpen(false)} variant="secondary">
              {configCopy.done}
            </Button>
          </>
        }
      >
        {/* The shell's header and footer own the body's top and bottom gutters only when the body
            is bare text; this body starts with a list and ends with a field, so it pads itself. */}
        <div className="br-config-body">
          <PrivacyConfigSummary
            config={typedConfig}
            onOpen={() => {
              setIsModalOpen(false);
              document
                .querySelector('[data-privacy-panel]')
                ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
            }}
          />
          <div className="space-y-4">
            {configEntries.length === 0 ? (
              <p className="text-body text-text-muted">{configCopy.empty}</p>
            ) : (
              configEntries.map(([key, _value]) => {
                const topic = hostTopic(key);
                const fixedByHost = topic !== null;
                const fieldId = `config-field-${key}`;
                const uiName = configFieldLabel(key);
                // ⚠ Exactly one button per row, and the row is this `div.grid`: two browser-surface
                // tests find a row with `closest('.grid')` and take its only button. No InfoTip here.
                return (
                  <div
                    key={key}
                    className="br-config-row grid items-center gap-3"
                    data-setting-id={settingIdForConfigKey(key)}
                  >
                    {/* The key itself is the label's tooltip, in the mono face: it is the name a
                      person looks for in the file. It was a native `title`, which opens on no
                      keyboard and looks like the OS. */}
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <label
                          htmlFor={fieldId}
                          className="min-w-0 break-words text-label text-text-default"
                        >
                          {uiName}
                        </label>
                      </TooltipTrigger>
                      <TooltipContent>
                        <span className="font-mono text-code">{key}</span>
                      </TooltipContent>
                    </Tooltip>
                    <div className="min-w-0">
                      {/* A structured value is a report, not a setting this
                        field can round-trip: `String()` of it read
                        `[object Object]` (W2-PRV-8). */}
                      {!isEditableValue(configValues[key]) ? (
                        <code
                          data-testid={`config-readonly-${key}`}
                          className="block whitespace-pre-wrap break-all rounded-element border border-transparent bg-background-fill px-2 py-1.5 font-mono text-code text-text-muted"
                        >
                          {JSON.stringify(configValues[key], null, 2)}
                        </code>
                      ) : (
                        <Input
                          id={fieldId}
                          value={String(configValues[key] || '')}
                          onChange={(e) => handleChange(key, e.target.value)}
                          disabled={fixedByHost}
                          // Every value here is a machine string (`versa_azure`, `auto`, a model id,
                          // an endpoint), so the browser does not spellcheck it (V4-R7-5).
                          {...machineStringProps}
                          // ⚠ Only the modified-key marker survives, and it is a FILL. An edit
                          // that is not saved yet washes the field in the info tone; it used to
                          // draw a blue 1px outline (`border-border-info`), which is a line on a
                          // page that has none (R-27) and, being a utility, beat the field's
                          // layered focus edge, so a modified field looked the same focused or
                          // not (checklist 10, measured). The Save button beside it turns from
                          // dimmed to active as well, so the cue is not colour alone.
                          // The overrides deleted earlier each fought the primitive:
                          // `border-border-subtle` replaced the input's own edge with the divider
                          // hairline, `hover:border-border-subtle` pinned hover to the resting
                          // colour, and `transition-colors` REPLACED the input's transition list,
                          // dropping `box-shadow` from it. The placeholder went too: the label
                          // names the field.
                          className={cn(modifiedKeys.has(key) && 'bg-wash-info')}
                        />
                      )}
                      {/* The `topic &&` guard is load-bearing and stays: it
                        carries the per-key half (`isHostManagedConfigKey`
                        or `isDestinationConfigKey`), which the note itself
                        cannot know. What went is the hand-copied paragraph
                        inside it — a seventh implementation of the one
                        sentence `hostManagedModelCopy.ts` exists to keep
                        in one place. It is also why the Save button below
                        has no `title`: this note, visible, is the reason. */}
                      {topic && (
                        <HostManagedModelNote
                          short
                          topic={topic}
                          testId={`host-managed-config-${key}`}
                          className="mt-1"
                        />
                      )}
                    </div>
                    {/* Icon-only at both states, so it takes the 32×32 round
                      rung and an `aria-label` rather than a `min-w-[60px]`
                      box sized to hold a word it only sometimes shows. */}
                    <Button
                      onClick={() => handleSave(key)}
                      disabled={
                        fixedByHost ||
                        !isEditableValue(configValues[key]) ||
                        !modifiedKeys.has(key) ||
                        saving === key
                      }
                      variant="ghost"
                      shape="round"
                      aria-label={configCopy.saveLabel(uiName)}
                    >
                      {saving === key ? <Spinner /> : <Save />}
                    </Button>
                  </div>
                );
              })
            )}
          </div>
        </div>
      </ModalShell>
    </SettingSection>
  );
}

/**
 * W2-PRV-8 — the privacy settings this editor used to show as free text, as
 * what they are: the switch's state and its record, read-only, and the mixing
 * policy, with where the switch is changed and the fact that the policy has no
 * control yet.
 */
function PrivacyConfigSummary({ config, onOpen }: { config: ConfigData; onOpen: () => void }) {
  const hasAny = PRIVACY_CONFIG_KEYS.some((key) => config[key] !== undefined);
  if (!hasAny) return null;
  const enabled = privacyTiersEnabledFromConfig(config[PRIVACY_TIERS_KEY]);
  const record = privacyTiersRecordFromConfig(config[PRIVACY_TIERS_RECORD_KEY]);
  const mixing = config[MIXING_POLICY_KEY];
  const showsMixing = typeof mixing === 'string' && mixing !== '';
  const rows: [string, string][] = [
    ['Privacy tiers', enabled ? 'On' : 'Off'],
    ...(record
      ? ([
          ['Recorded as', record.enabled ? 'On' : 'Off'],
          ['Last changed', record.lastChange?.at || 'No change recorded'],
          ['Changed in', ORIGIN_WORDS[record.origin]],
        ] as [string, string][])
      : []),
    ...(showsMixing ? ([['Cross-institution mixing', mixing]] as [string, string][]) : []),
  ];
  return (
    <div data-testid="config-privacy-summary" className="br-config-summary">
      {/* Plain rows on the editor's own label column, so a value starts exactly where the inputs
          below it do. It was a bordered box inside the dialog (a box in a box). */}
      <dl className="br-config-summary-list">
        {rows.map(([label, value]) => (
          <div key={label} className="contents">
            <dt className="text-label text-text-default">{label}</dt>
            <dd className="min-w-0 text-secondary text-text-muted [overflow-wrap:anywhere]">
              {value}
            </dd>
          </div>
        ))}
      </dl>
      <p className="mt-2 text-supporting text-text-muted">
        Privacy tiers are changed in {PRIVACY_SETTINGS_PATH}, which asks you to confirm.{' '}
        <button
          type="button"
          onClick={onOpen}
          className="rounded-inner text-text-default underline underline-offset-2"
        >
          Go to Privacy
        </button>
        {showsMixing ? <> {MIXING_HAS_NO_CONTROL}</> : null}
      </p>
    </div>
  );
}
