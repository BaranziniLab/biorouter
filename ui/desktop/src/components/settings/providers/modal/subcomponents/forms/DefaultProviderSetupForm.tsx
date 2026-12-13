import React, { useEffect, useMemo, useRef, useState, useCallback } from 'react';
import { Input } from '../../../../../ui/input';
import { SecretInput } from '../../../../../ui/secret-input';
import { useConfig } from '../../../../../ConfigContext';
import { ProviderDetails, ConfigKey } from '../../../../../../api';
import { Field } from '../../../../../ui/field';
import { configLabels } from '../../../../../../utils/configUtils';
import { useProvidersAreHostManaged } from '../../../../../../utils/providerSetupAccess';
import { HostManagedModelNote } from '../../../../../privacy/HostManagedModelNote';
import { sentenceCase } from '../../../../config/configLabels';
import { machineStringProps } from '../../../../config/machineString';
import { providerSetupCopy } from '../../../copy';
import { useHandFocusOnReady } from '../../../../models/dialogFocus';
import { SavedProviderSecret } from './SavedProviderSecret';
import { SECRET_MASK } from '../../../../../../utils/providerSecret';
import { ProviderLine } from '../../../../../models/ProviderLine';
import { addressLine, namesAHost } from '../../../../../models/addressLine';
import {
  ProviderSetupFields,
  fieldDefault,
  fieldPlaceholder,
  isHostOwnedProviderField,
} from './ProviderSetupFields';

type ValidationErrors = Record<string, string>;

type ConfigValue = string | { maskedValue: string };
export interface ConfigInput {
  serverValue?: ConfigValue;
  value?: string;
}

interface DefaultProviderSetupFormProps {
  configValues: Record<string, ConfigInput>;
  setConfigValues: React.Dispatch<React.SetStateAction<Record<string, ConfigInput>>>;
  provider: ProviderDetails;
  validationErrors: ValidationErrors;
  disabled?: boolean;
  onSecretDraftCancel?: (key: string) => void;
}

/**
 * The value a field starts with when nothing is saved for it: the default the daemon serves with
 * the key (`providers/setup_fields.rs`, the one list of setup fields), or `null` when the field
 * starts empty. The form fills fields with it, and the Configure dialog reads it to know, before
 * the saved values arrive, whether Save can act (FR-R3-3).
 *
 * ⚠ A default is a VALUE, not a hint: the form fills the field with it and the submit handler
 * saves it if the person leaves it alone. A value that names one person's resource is a
 * placeholder instead, served beside the key and never saved. The renderer keeps no table of
 * either: the daemon's list is the one source.
 */
export function providerKeyDefault(
  _providerName: string,
  parameter: { name: string; default?: string | null }
): string | null {
  return fieldDefault(parameter);
}

/** The note every host-owned field points its `aria-describedby` at. */
const HOST_OWNED_NOTE_ID = 'provider-config-host-owned-note';

const envToPrettyName = (envVar: string) => {
  const wordReplacements: { [w: string]: string } = {
    Api: 'API',
    Aws: 'AWS',
    Gcp: 'GCP',
    Id: 'ID',
    Url: 'URL',
  };

  return envVar
    .toLowerCase()
    .split('_')
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .map((word) => wordReplacements[word] || word)
    .join(' ')
    .trim();
};

/**
 * A config key's name in words, for its label, its placeholder and its
 * "is required" error: the curated label in `configUtils` when there is one
 * ("Llama Server external host"), else the key's role, else the key itself
 * without the provider's prefix. The modal's required error used to print the
 * raw env var ("VERSA_BEDROCK_ACCESS_KEY_ID is required") and the placeholder
 * fallback was the env var with spaces (W2-PRV-13).
 *
 * Sentence case, like every other label in the app (V4-R3-2): the curated labels
 * are Title Case ("Anthropic API Key"), so the name goes through the one
 * `sentenceCase` the Configuration editor uses, which keeps acronyms and product
 * names ("Anthropic API key", "Azure OpenAI deployment name"). That is also what
 * makes the required error read "Anthropic API key is required", beside the custom
 * provider form's "API key is required".
 */
export function providerFieldName(providerName: string, parameterName: string): string {
  return sentenceCase(titleCaseFieldName(providerName, parameterName));
}

function titleCaseFieldName(providerName: string, parameterName: string): string {
  if (configLabels[parameterName]) return configLabels[parameterName];
  const name = parameterName.toLowerCase();
  if (name.includes('api_key')) return 'API Key';
  if (name.includes('api_url') || name.includes('host')) return 'API Host';
  if (name.includes('models')) return 'Models';

  let parameter_name = parameterName.toUpperCase();
  if (parameter_name.startsWith(providerName.toUpperCase().replace('-', '_'))) {
    parameter_name = parameter_name.slice(providerName.length + 1);
  }
  return envToPrettyName(parameter_name);
}

export { isHostOwnedProviderField };

export default function DefaultProviderSetupForm({
  configValues,
  setConfigValues,
  provider,
  validationErrors = {},
  disabled = false,
  onSecretDraftCancel,
}: DefaultProviderSetupFormProps) {
  const parameters = useMemo(
    () => provider.metadata.config_keys || [],
    [provider.metadata.config_keys]
  );
  const [isLoading, setIsLoading] = useState(true);
  const [optionalExpanded, setOptionalExpanded] = useState(false);
  const { read } = useConfig();
  // Re-render when the daemon's SD-18 answer arrives: `isHostOwnedProviderField` reads it.
  useProvidersAreHostManaged();

  const loadGenerationRef = useRef(0);
  const loadConfigValues = useCallback(
    async (generation: number) => {
      setIsLoading(true);
      try {
        const values: { [k: string]: ConfigInput } = {};

        for (const parameter of parameters) {
          const configKey = `${parameter.name}`;
          const configValue = (await read(configKey, parameter.secret || false)) as ConfigValue;
          if (generation !== loadGenerationRef.current) return;

          if (configValue) {
            values[parameter.name] = { serverValue: configValue };
          } else {
            const defaultValue = providerKeyDefault(provider.name, parameter);
            if (defaultValue !== null) {
              values[parameter.name] = { value: defaultValue };
            }
          }
        }

        if (generation !== loadGenerationRef.current) return;
        setConfigValues((prev) => {
          const merged = { ...prev };
          for (const [key, loaded] of Object.entries(values)) {
            merged[key] = {
              ...loaded,
              ...(prev[key]?.value !== undefined ? { value: prev[key].value } : {}),
            };
          }
          return merged;
        });
      } finally {
        if (generation === loadGenerationRef.current) setIsLoading(false);
      }
    },
    [parameters, provider.name, read, setConfigValues]
  );

  // Loaded once per mount; a load that finishes after unmount writes nothing. The dialog remounts
  // the form for another provider (its `key`), so this never has to follow a dependency, and a
  // `read` whose identity changes must not restart the load, and throw its progress away, on every
  // render.
  useEffect(() => {
    const generation = ++loadGenerationRef.current;
    void loadConfigValues(generation);
    return () => {
      loadGenerationRef.current += 1;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // The fields exist only once the saved values are in, and the dialog around them is already open
  // by then, so Radix could not put focus on one: the Configure dialog rests it on its box and
  // this hands it to the first enabled field (see `models/dialogFocus.ts`).
  const fieldsRef = useHandFocusOnReady<HTMLDivElement>(
    !isLoading,
    'input:not([disabled]):not([type="hidden"])'
  );

  const getPlaceholder = (parameter: ConfigKey): string => {
    if (parameter.secret) {
      const serverValue = configValues[parameter.name]?.serverValue;
      if (typeof serverValue === 'object' && 'maskedValue' in serverValue) {
        return SECRET_MASK;
      }
    }

    const hint = fieldPlaceholder(parameter);
    if (hint) {
      return hint;
    }

    const defaultValue = providerKeyDefault(provider.name, parameter);
    if (defaultValue !== null) {
      return defaultValue;
    }

    const name = parameter.name.toLowerCase();
    if (name.includes('api_key')) return 'Your API key';
    if (name.includes('api_url') || name.includes('host')) return 'https://api.example.com';
    if (name.includes('models')) return 'model-a, model-b';

    return getFieldName(parameter);
  };

  /** The field's name in words — the label's text, and what a reveal toggle is called. */
  const getFieldName = (parameter: ConfigKey): string =>
    providerFieldName(provider.name, parameter.name);

  if (isLoading) {
    return (
      <div className="py-4 text-center text-secondary text-text-muted">
        {providerSetupCopy.loadingValues}
      </div>
    );
  }

  function getRenderValue(parameter: ConfigKey): string | undefined {
    if (parameter.secret) {
      return configValues[parameter.name]?.value ?? '';
    }

    const entry = configValues[parameter.name];
    return entry?.value || (entry?.serverValue as string) || '';
  }

  // The field that names where the key goes (the first host or endpoint the provider declares),
  // and whether the provider sends a key at all. Under that field, `ProviderLine` shows the
  // address the key goes to, and a warning line while it is not the provider's own (models page
  // design PR 2: every action that sends a saved key shows where it goes).
  const addressParameter = parameters.find((parameter) => namesAHost(parameter.name));
  const sendsKey = parameters.some((parameter) => parameter.secret);
  const addressLineFor = (parameter: ConfigKey) =>
    addressLine({
      value: getRenderValue(parameter),
      declaredDefault: providerKeyDefault(provider.name, parameter),
      sendsKey,
    });

  const renderParametersList = (parameters: ConfigKey[]) => {
    return parameters.map((parameter) => {
      const fieldId = `provider-config-${parameter.name}`;
      const hostOwned = isHostOwnedProviderField(parameter);
      const fieldProps = {
        value: getRenderValue(parameter),
        onChange: (e: React.ChangeEvent<HTMLInputElement>) => {
          setConfigValues((prev) => {
            const newValue = { ...(prev[parameter.name] || {}), value: e.target.value };
            return {
              ...prev,
              [parameter.name]: newValue,
            };
          });
        },
        placeholder: getPlaceholder(parameter),
        required: parameter.required,
        disabled: hostOwned || disabled,
        'aria-describedby': hostOwned ? HOST_OWNED_NOTE_ID : undefined,
        // Every parameter is a machine string (a command, an endpoint, a region, a profile name),
        // so none of them is spellchecked: Configure Claude Code opened with `claude` underlined
        // (V4-R7-5).
        ...machineStringProps,
      };

      const field = (
        // The config key a field writes is machine text, so it sits behind the label's InfoTip
        // rather than beside every label (principle 10); a field names itself in words.
        <Field
          key={parameter.name}
          id={fieldId}
          label={getFieldName(parameter)}
          info={`Saved as ${parameter.name}.`}
          error={validationErrors[parameter.name]}
        >
          {parameter.secret &&
          !parameter.oauth_flow &&
          configValues[parameter.name]?.serverValue ? (
            <SavedProviderSecret
              provider={provider.name}
              secretKey={parameter.name}
              label={getFieldName(parameter)}
              value={configValues[parameter.name]?.value ?? ''}
              onChange={(value) =>
                setConfigValues((prev) => ({
                  ...prev,
                  [parameter.name]: { ...prev[parameter.name], value },
                }))
              }
              disabled={hostOwned || disabled}
              onCancelEdit={() => onSecretDraftCancel?.(parameter.name)}
              onRemoved={() =>
                setConfigValues((prev) => ({ ...prev, [parameter.name]: { value: '' } }))
              }
            />
          ) : parameter.secret ? (
            <SecretInput {...fieldProps} revealLabel={getFieldName(parameter)} />
          ) : (
            <Input {...fieldProps} type="text" />
          )}
        </Field>
      );
      // `Field` hands its one child the id and descriptions, so the line is the field's sibling.
      return parameter === addressParameter ? (
        <div key={parameter.name} className="flex flex-col gap-1.5">
          {field}
          <ProviderLine {...addressLineFor(parameter)} testId="provider-address-line" />
        </div>
      ) : (
        field
      );
    });
  };

  const hasHostOwnedField = parameters.some(isHostOwnedProviderField);

  return (
    <div ref={fieldsRef} className="flex flex-col gap-4 py-1">
      {hasHostOwnedField && (
        <div id={HOST_OWNED_NOTE_ID}>
          <HostManagedModelNote topic="destination" testId="host-managed-destination-note" />
        </div>
      )}
      <ProviderSetupFields
        keys={parameters}
        renderField={(parameter) => renderParametersList([parameter])}
        fieldName={getFieldName}
        advancedOpen={optionalExpanded}
        onAdvancedOpenChange={setOptionalExpanded}
        empty={
          <div className="py-2 text-center text-secondary text-text-muted">
            {providerSetupCopy.noParameters}
          </div>
        }
      />
    </div>
  );
}
